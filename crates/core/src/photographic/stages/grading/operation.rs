use super::{Grade, TONAL_WIDTH, encoded_grey};
use crate::{
    Error,
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    color::{AP1_TO_XYZ, Balance, ap1_to_cones, oklab},
    geometry::SourceRegion,
    grade::GradingSnapshot,
    processing::FilmBaseline,
};
use crate::{
    photographic::camera::SourceGeometry,
    photographic::parameters::{CameraMatrix, ProcessingParameters},
};
use bytemuck::Zeroable;
use glam::{DVec2, Vec2, Vec3};

// Host layouts for grading/bindings.wgsl; shader layout tests check the member offsets.
#[repr(C, align(16))]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct AdjustmentLayerParameters {
    mask_origin: Vec2,
    mask_x_axis: Vec2,
    mask_y_axis: Vec2,
    mask_radii: Vec2,
    wb_log_cone_offsets: Vec3,
    log_exposure_gain: f32,
    mask_feather: f32,
    strength: f32,
    contrast: f32,
    encoded_pivot: f32,
    preserve: f32,
    saturation: f32,
    vibrance: f32,
    shadows_ev: f32,
    highlights_ev: f32,
    mask_kind: u32,
    invert_mask: u32,
    has_wb: u32,
}

#[repr(C, align(16))]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct AdjustmentLayerContext {
    ap1_to_bradford: CameraMatrix,
    bradford_to_ap1: CameraMatrix,
    ap1_to_oklab_lms: CameraMatrix,
    oklab_lms_to_ap1: CameraMatrix,
    oklab_lightness: Vec3,
    inverse_tonal_width: f32,
    ap1_luminance: Vec3,
    encoded_middle_grey: f32,
    source_origin: [u32; 2],
    source_extent: [u32; 2],
    layer_count: u32,
    _padding: [u32; 3],
}

/// Prepared Baseline/layer controls and image operations, independent of source interpretation.
#[derive(Clone)]
pub struct Grading {
    pub(super) parameters: ProcessingParameters,
    pub(super) baseline: FilmBaseline,
    pub(super) snapshot: GradingSnapshot,
    pub(super) layers: std::sync::Arc<[u8]>,
    pub(super) context: AdjustmentLayerContext,
    pub(super) area: SourceRegion,
    pub(super) spatial: bool,
    pub(super) coverage: u32,
    pub(super) coordinates: Option<SourceGeometry>,
    pub(super) active_layers: bool,
}

impl Grading {
    pub fn new(
        limits: &wgpu::Limits,
        baseline: FilmBaseline,
        snapshot: GradingSnapshot,
        area: SourceRegion,
    ) -> Result<Self, Error> {
        let parameters = ProcessingParameters::photographic(baseline)?;
        let area = area.validate()?;
        let available = limits
            .max_buffer_size
            .min(limits.max_storage_buffer_binding_size);
        let capacity = available / std::mem::size_of::<AdjustmentLayerParameters>() as u64;
        let mut packed = Vec::new();
        for layer in snapshot.active_adjustments() {
            if let Some(parameters) = AdjustmentLayerParameters::new(layer, area)? {
                if packed.len() as u64 >= capacity {
                    return Err(Error::Gpu(
                        "adjustment layers exceed GPU buffer limits".into(),
                    ));
                }
                packed.push(parameters);
            }
        }

        let active = u32::try_from(packed.len())
            .map_err(|_| Error::Gpu("too many adjustment layers".into()))?;
        let spatial = packed.iter().any(|parameters| parameters.mask_kind != 0);
        if packed.is_empty() {
            packed.push(AdjustmentLayerParameters::zeroed());
        }
        if spatial {
            SourceGeometry::new([area.x, area.y, area.width, area.height], [1, 1])?;
        }
        let layers = bytemuck::cast_slice(&packed).into();
        let context = context_parameters(active, area)?;
        Ok(Self {
            parameters,
            baseline,
            snapshot,
            layers,
            context,
            area,
            spatial,
            coverage: 0,
            coordinates: None,
            active_layers: active != 0,
        })
    }

    /// Evaluate the same effective layer weights used by photographic grading, even for an
    /// identity-valued layer omitted from the active grade traversal.
    #[cfg(all(
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub fn weight_image(
        input: crate::evaluation::Value,
        mut layer: AdjustmentLayer,
    ) -> Result<crate::evaluation::Value, Error> {
        use crate::evaluation::{Function, pointwise};

        layer.validate()?;
        if !layer.enabled {
            layer.strength = 0.;
        }

        let parameters = AdjustmentLayerParameters::new(
            layer,
            crate::geometry::source_region(input.domain().finite()?)?,
        )?
        .unwrap_or_else(AdjustmentLayerParameters::zeroed);
        let code = format!("{}\n{}", Self::shader(), include_str!("layer_weight.wgsl"));

        Ok(pointwise(
            input,
            Function::new(code, "evaluation_layer_weight")
                .with_storage(6, bytemuck::bytes_of(&parameters)),
        ))
    }

    #[cfg(test)]
    pub(crate) fn context_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.context)
    }

    pub fn snapshot(&self) -> &GradingSnapshot {
        &self.snapshot
    }

    #[cfg(all(feature = "render", feature = "raw", feature = "project"))]
    pub fn byte_len_for(snapshot: &GradingSnapshot) -> u64 {
        let active = snapshot.active_adjustments().count().max(1);
        (active * std::mem::size_of::<AdjustmentLayerParameters>()
            + std::mem::size_of::<AdjustmentLayerContext>()) as u64
    }

    pub fn byte_len(&self) -> u64 {
        self.layers.len() as u64 + std::mem::size_of::<AdjustmentLayerContext>() as u64
    }

    pub(crate) fn area(&self) -> SourceRegion {
        self.area
    }

    #[cfg(test)]
    pub(crate) fn film_baseline(&self) -> FilmBaseline {
        self.baseline
    }

    pub(crate) fn require_extent(&self, area: SourceRegion) -> Result<(), Error> {
        if self.spatial && self.area != area {
            return Err(Error::Gpu(
                "photographic grade and input coordinate extents differ".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn require_geometry(&self, geometry: Option<SourceGeometry>) -> Result<(), Error> {
        if self.spatial {
            let geometry = geometry.ok_or_else(|| {
                Error::Gpu("adjustment layer grade requires original-source geometry".into())
            })?;
            for region in geometry.regions() {
                if region.x < self.area.x
                    || region.y < self.area.y
                    || region.x >= self.area.x + self.area.width
                    || region.y >= self.area.y + self.area.height
                {
                    return Err(Error::Gpu(
                        "adjustment layer grade and source geometry regions differ".into(),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn fits_shader(bound: f64) -> bool {
    bound <= f32::MAX as f64 / 4.
}

impl AdjustmentLayerParameters {
    fn new(adjustment: AdjustmentLayer, area: SourceRegion) -> Result<Option<Self>, Error> {
        let (kind, origin, x_axis, y_axis, radii, feather) = match adjustment.mask {
            AdjustmentLayerCoverage::Global {} => {
                (0, DVec2::ZERO, DVec2::ZERO, DVec2::ZERO, [1., 1.], 0.)
            }
            AdjustmentLayerCoverage::Linear { start, end } => {
                let origin = DVec2::from_array(start.0);
                let delta = DVec2::from_array(end.0) - origin;
                let length = delta.x.hypot(delta.y);
                (1, origin, delta / length, DVec2::ZERO, [length, 1.], 0.)
            }
            AdjustmentLayerCoverage::Radial {
                center,
                radii,
                angle,
                feather,
            } => {
                let (sin, cos) = angle.sin_cos();
                (
                    2,
                    DVec2::from_array(center.0),
                    DVec2::new(cos, sin),
                    DVec2::new(-sin, cos),
                    radii,
                    feather,
                )
            }
        };
        // Bound coordinate subtraction and each projection product, not just coverage.
        let coordinates = DVec2::new(
            f64::from(area.x + area.width),
            f64::from(area.y + area.height),
        );
        let delta = coordinates + origin.abs();
        let mask_radii = DVec2::from_array(radii).as_vec2();
        let fits_axes = [x_axis, y_axis]
            .into_iter()
            .zip(radii)
            .all(|(axis, radius)| {
                let projection = delta.dot(axis.abs());
                fits_shader(projection) && fits_shader(projection / radius)
            });
        if !mask_radii.to_array().into_iter().all(f32::is_normal)
            || !fits_shader(delta.max_element())
            || (kind == 1 && !fits_shader((delta / radii[0]).max_element()))
            || !fits_axes
        {
            // Omit an unrepresentable mask before inversion could turn it into a global grade.
            return Ok(None);
        }

        let settings = adjustment.grade;
        let grade = Grade::new(settings)?;
        Ok(Some(Self {
            mask_origin: origin.as_vec2(),
            mask_x_axis: x_axis.as_vec2(),
            mask_y_axis: y_axis.as_vec2(),
            mask_radii,
            wb_log_cone_offsets: settings.wb.offsets()?.as_vec3(),
            log_exposure_gain: (settings.exposure * std::f64::consts::LN_2) as f32,
            mask_feather: feather as f32,
            strength: adjustment.strength as f32,
            contrast: settings.tone.contrast as f32,
            encoded_pivot: grade.qp as f32,
            preserve: settings.tone.preserve_colour as f32,
            saturation: settings.saturation.amount as f32,
            vibrance: settings.saturation.vibrance as f32,
            shadows_ev: settings.tone.shadows as f32,
            highlights_ev: settings.tone.highlights as f32,
            mask_kind: kind,
            invert_mask: u32::from(adjustment.invert),
            has_wb: u32::from(settings.wb != Balance::default()),
        }))
    }
}

fn context_parameters(
    layer_count: u32,
    area: SourceRegion,
) -> Result<AdjustmentLayerContext, Error> {
    let cones = ap1_to_cones();
    Ok(AdjustmentLayerContext {
        ap1_to_bradford: CameraMatrix::new(cones)?,
        bradford_to_ap1: CameraMatrix::new(cones.inverse())?,
        ap1_to_oklab_lms: CameraMatrix::new(*oklab::AP1_TO_LMS)?,
        oklab_lms_to_ap1: CameraMatrix::new(*oklab::LMS_TO_AP1)?,
        oklab_lightness: oklab::LIGHTNESS.as_vec3(),
        inverse_tonal_width: 1. / TONAL_WIDTH as f32,
        ap1_luminance: AP1_TO_XYZ.row(1).as_vec3(),
        encoded_middle_grey: encoded_grey() as f32,
        source_origin: [area.x, area.y],
        source_extent: [area.width, area.height],
        layer_count,
        _padding: [0; 3],
    })
}

#[cfg(test)]
mod layout_tests {
    use super::*;
    use std::mem::{offset_of, size_of};

    #[test]
    fn only_packed_layers_use_device_capacity() {
        let limits = wgpu::Limits {
            max_storage_buffer_binding_size: size_of::<AdjustmentLayerParameters>() as u64,
            ..Default::default()
        };
        let area = [0, 0, 8, 8].into();
        let global = AdjustmentLayer::global(crate::grade::GradeSettings {
            exposure: 1.,
            ..Default::default()
        });
        let tiny = AdjustmentLayer {
            mask: AdjustmentLayerCoverage::Radial {
                center: crate::geometry::SourcePoint([3., 3.]),
                radii: [f64::MIN_POSITIVE, 1.],
                angle: 0.,
                feather: 0.5,
            },
            invert: true,
            ..global
        };
        let pack = |layers| {
            Grading::new(
                &limits,
                FilmBaseline::default(),
                GradingSnapshot::new(layers).unwrap(),
                area,
            )
        };
        let both = GradingSnapshot::new(vec![global])
            .unwrap()
            .with_project_grade(global.grade)
            .unwrap();
        assert_eq!(
            Grading::byte_len_for(&both),
            size_of::<AdjustmentLayerContext>() as u64 + 2 * limits.max_storage_buffer_binding_size
        );
        assert!(
            matches!(Grading::new(&limits, FilmBaseline::default(), both, area), Err(Error::Gpu(message)) if message.contains("GPU buffer limits"))
        );

        let grading = pack(vec![global, tiny, tiny]).unwrap();
        assert_eq!(grading.context.layer_count, 1);
        assert!(!grading.spatial);
        let grading = pack(vec![tiny]).unwrap();
        assert!(!grading.active_layers);
        assert!(
            matches!(pack(vec![global, global]), Err(Error::Gpu(message))
            if message.contains("GPU buffer limits"))
        );
    }

    #[test]
    fn global_grade_does_not_need_shader_coordinates() {
        let area = SourceRegion::from([1 << 24, 0, 8, 8]);
        let global = AdjustmentLayer::global(crate::grade::GradeSettings {
            exposure: 1.,
            ..Default::default()
        });
        let spatial = AdjustmentLayer {
            mask: AdjustmentLayerCoverage::Linear {
                start: crate::geometry::SourcePoint([f64::from(area.x), 0.]),
                end: crate::geometry::SourcePoint([f64::from(area.x) + 8., 0.]),
            },
            ..global
        };
        let pack = |layer| {
            Grading::new(
                &wgpu::Limits::default(),
                FilmBaseline::default(),
                GradingSnapshot::new(vec![layer]).unwrap(),
                area,
            )
        };

        assert!(pack(global).is_ok());
        assert!(matches!(pack(spatial), Err(Error::Gpu(message))
            if message.contains("GPU coordinate domain")));
    }

    #[test]
    fn grading_members_match_host_offsets() {
        let module = naga::front::wgsl::parse_str(&Grading::shader()).unwrap();

        macro_rules! check_members {
            ($host:ty, $($field:ident),+ $(,)?) => {{
                let name = stringify!($host);
                let (_, shader) = module.types.iter().find(|(_, ty)| ty.name.as_deref() == Some(name))
                    .expect("matching shader record");
                let naga::TypeInner::Struct { members, span } = &shader.inner else {
                    panic!("{name} must be a shader struct");
                };
                let expected = [$( (stringify!($field), offset_of!($host, $field)) ),+];
                assert_eq!(members.len(), expected.len(), "{name}");
                assert_eq!(*span as usize, size_of::<$host>(), "{name}");
                for (member, (field, offset)) in members.iter().zip(expected) {
                    assert_eq!(member.name.as_deref(), Some(field), "{name}");
                    assert_eq!(member.offset as usize, offset, "{name}.{field}");
                }
            }};
        }

        check_members!(
            AdjustmentLayerParameters,
            mask_origin,
            mask_x_axis,
            mask_y_axis,
            mask_radii,
            wb_log_cone_offsets,
            log_exposure_gain,
            mask_feather,
            strength,
            contrast,
            encoded_pivot,
            preserve,
            saturation,
            vibrance,
            shadows_ev,
            highlights_ev,
            mask_kind,
            invert_mask,
            has_wb,
        );
        check_members!(
            AdjustmentLayerContext,
            ap1_to_bradford,
            bradford_to_ap1,
            ap1_to_oklab_lms,
            oklab_lms_to_ap1,
            oklab_lightness,
            inverse_tonal_width,
            ap1_luminance,
            encoded_middle_grey,
            source_origin,
            source_extent,
            layer_count,
        );
    }
}
