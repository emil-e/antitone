use super::Grade;
use crate::{
    Error,
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    color::{Balance, ap1_to_cones, oklab},
    geometry::SourceRegion,
    grade::{GradeSettings, GradingSnapshot},
    processing::FilmBaseline,
};
use crate::{
    photographic::camera::SourceGeometry,
    photographic::parameters::{CameraMatrix, ProcessingParameters},
};
use glam::{DVec2, Vec2, Vec3};
use std::sync::Arc;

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
    bends: Vec2,
    preserve: f32,
    saturation: f32,
    vibrance: f32,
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
    pub(super) layer_count: u32,
    source_origin: [u32; 2],
    source_extent: [u32; 2],
}

/// One pointwise run. A spatial correction, when present, applies to the first
/// layer only; that layer's exposure and WB are already in the preceding run.
pub(super) struct LayerRun {
    pub layers: Arc<[AdjustmentLayer]>,
    pub parameters: Arc<[u8]>,
}

impl LayerRun {
    fn take(pending: &mut Vec<(AdjustmentLayer, AdjustmentLayerParameters)>) -> Self {
        let (layers, packed): (Vec<_>, Vec<_>) = pending.drain(..).unzip();
        Self {
            layers: layers.into(),
            parameters: bytemuck::cast_slice(&packed).into(),
        }
    }
}

/// Prepared Baseline/layer controls and image operations, independent of source interpretation.
#[derive(Clone)]
pub struct Grading {
    pub(super) parameters: ProcessingParameters,
    pub(super) baseline: FilmBaseline,
    pub(super) snapshot: GradingSnapshot,
    pub(super) runs: Arc<[LayerRun]>,
    pub(super) context: AdjustmentLayerContext,
    pub(super) area: SourceRegion,
    pub(super) spatial: bool,
    pub(super) binding_bytes: u64,
    pub(super) coverage: u32,
    pub(super) coordinates: Option<SourceGeometry>,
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
        let mut runs = Vec::new();
        let mut packed = Vec::new();
        let mut spatial = false;
        let mut active = 0u32;
        for mut layer in snapshot.active_adjustments() {
            let spatial_grade = !layer.grade.dynamic_range.is_neutral();
            let balance = GradeSettings {
                exposure: layer.grade.exposure,
                wb: layer.grade.wb,
                ..Default::default()
            };
            if spatial_grade {
                layer.grade.exposure = 0.;
                layer.grade.wb = Balance::default();
            }
            let Some(parameters) = AdjustmentLayerParameters::new(layer, area)? else {
                continue;
            };
            if u64::from(active) >= capacity {
                return Err(Error::Gpu(
                    "adjustment layers exceed GPU buffer limits".into(),
                ));
            }
            active = active
                .checked_add(1)
                .ok_or_else(|| Error::Gpu("too many adjustment layers".into()))?;
            spatial |= parameters.mask_kind != 0;
            if spatial_grade {
                if !balance.is_identity() {
                    let before = AdjustmentLayer {
                        grade: balance,
                        ..layer
                    };
                    if let Some(parameters) = AdjustmentLayerParameters::new(before, area)? {
                        packed.push((before, parameters));
                    }
                }
                if !packed.is_empty() {
                    runs.push(LayerRun::take(&mut packed));
                }
            }
            packed.push((layer, parameters));
        }
        if !packed.is_empty() {
            runs.push(LayerRun::take(&mut packed));
        }
        if spatial {
            SourceGeometry::new([area.x, area.y, area.width, area.height], [1, 1])?;
        }
        let context = context_parameters(active, area)?;
        Ok(Self {
            parameters,
            baseline,
            snapshot,
            runs: runs.into(),
            context,
            area,
            spatial,
            binding_bytes: available,
            coverage: 0,
            coordinates: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn context_bytes(&self) -> &[u8] {
        bytemuck::bytes_of(&self.context)
    }

    pub fn snapshot(&self) -> &GradingSnapshot {
        &self.snapshot
    }

    pub(crate) fn has_dynamic_range(&self) -> bool {
        self.runs
            .iter()
            .any(|run| !run.layers[0].grade.dynamic_range.is_neutral())
    }

    pub fn byte_len(&self) -> u64 {
        self.runs
            .iter()
            .map(|run| run.parameters.len() as u64)
            .sum::<u64>()
            + std::mem::size_of::<AdjustmentLayerContext>() as u64
    }

    pub(crate) fn area(&self) -> SourceRegion {
        self.area
    }

    #[cfg(test)]
    pub(crate) fn film_baseline(&self) -> FilmBaseline {
        self.baseline
    }

    pub(crate) fn require_extent(&self, area: SourceRegion) -> Result<(), Error> {
        if (self.spatial || self.has_dynamic_range()) && self.area != area {
            return Err(Error::Gpu(
                "photographic grade and input coordinate extents differ".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn require_geometry(&self, geometry: Option<SourceGeometry>) -> Result<(), Error> {
        if self.has_dynamic_range()
            && geometry.is_none_or(|geometry| geometry.is_pair() || geometry.region() != self.area)
        {
            return Err(Error::InvalidParameter(
                "Dynamic Range requires a contiguous photograph",
            ));
        }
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
            contrast: settings.contrast.amount as f32,
            encoded_pivot: grade.qp as f32,
            bends: Vec2::from_array(
                super::contrast::linear_bends(settings.contrast).map(|v| v as f32),
            ),
            preserve: settings.contrast.preserve_colour as f32,
            saturation: settings.saturation.amount as f32,
            vibrance: settings.saturation.vibrance as f32,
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
        layer_count,
        source_origin: [area.x, area.y],
        source_extent: [area.width, area.height],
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

        assert!(
            matches!(Grading::new(&limits, FilmBaseline::default(), both, area), Err(Error::Gpu(message)) if message.contains("GPU buffer limits"))
        );

        let grading = pack(vec![global, tiny, tiny]).unwrap();
        assert_eq!(grading.context.layer_count, 1);
        assert!(!grading.spatial);
        let grading = pack(vec![tiny]).unwrap();
        assert!(grading.runs.is_empty());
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
            bends,
            preserve,
            saturation,
            vibrance,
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
            layer_count,
            source_origin,
            source_extent,
        );
    }
}
