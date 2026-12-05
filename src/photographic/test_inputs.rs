//! Authored mathematical inputs for tests that supply their own camera raster.

use crate::acquisition::camera::ProcessingSource;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::stages::grading::Grading;
use crate::photographic::stages::interpretation::InputTransform;
use crate::{
    Error,
    adjustment_layers::AdjustmentLayerSnapshot,
    geometry::SourceRegion,
    processing::{InputInterpretation, RollSettings},
};
use glam::{DMat3, DVec3};
use std::sync::Arc;

/// Mathematical controls shared by fixtures, separate from application recipe capture.
#[derive(Clone)]
pub struct AuthoredPhotograph {
    processing: Processing,
    luts: crate::looks::LutChain,
    definition: Arc<crate::photographic::graph::authoring::Assembly>,
    pub(crate) repairs: Vec<crate::dust_repair::Repair>,
    pub(crate) replacements: Vec<crate::photographic::stages::healing::fixtures::Replacement>,
    pub(crate) field: Option<Arc<super::stages::flat_field::GpuFlatField>>,
}

#[derive(Clone)]
enum Processing {
    Parameters(Arc<ProcessingParameters>),
    Photograph {
        source: Arc<InputTransform>,
        grading: Arc<Grading>,
        area: SourceRegion,
    },
}

impl Processing {
    fn same_content(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Parameters(a), Self::Parameters(b)) => {
                bytemuck::bytes_of(a.as_ref()) == bytemuck::bytes_of(b.as_ref())
            }
            (
                Self::Photograph {
                    source: a,
                    grading: ag,
                    area: aa,
                },
                Self::Photograph {
                    source: b,
                    grading: bg,
                    area: ba,
                },
            ) => {
                a == b
                    && ag.roll_settings() == bg.roll_settings()
                    && ag.snapshot() == bg.snapshot()
                    && aa == ba
            }
            _ => false,
        }
    }
}

impl From<ProcessingParameters> for AuthoredPhotograph {
    fn from(parameters: ProcessingParameters) -> Self {
        Self::capture(Processing::Parameters(Arc::new(parameters)))
    }
}

impl From<Arc<AuthoredPhotograph>> for AuthoredPhotograph {
    fn from(input: Arc<AuthoredPhotograph>) -> Self {
        input.as_ref().clone()
    }
}

impl AuthoredPhotograph {
    fn capture(processing: Processing) -> Self {
        Self {
            processing,
            luts: Default::default(),
            definition: Default::default(),
            repairs: Default::default(),
            replacements: Vec::new(),
            field: None,
        }
    }

    pub fn new(
        limits: &wgpu::Limits,
        input: impl Into<InputInterpretation>,
        roll: RollSettings,
        layers: AdjustmentLayerSnapshot,
        matrix: DMat3,
        area: SourceRegion,
    ) -> Result<Self, Error> {
        Self::compose(
            limits,
            InputTransform::new(input, matrix)?,
            Arc::new(Grading::new(limits, roll, layers, area)?),
            area,
        )
    }

    pub fn compose(
        limits: &wgpu::Limits,
        input: InputTransform,
        grading: Arc<Grading>,
        area: SourceRegion,
    ) -> Result<Self, Error> {
        grading.require_extent(area)?;
        Self::validate_limits(
            limits,
            input.input(),
            grading.roll_settings(),
            grading.snapshot(),
            input.matrix(),
            area,
        )?;
        Ok(Self::capture(Processing::Photograph {
            source: Arc::new(input),
            grading,
            area,
        }))
    }

    pub fn validate_limits(
        limits: &wgpu::Limits,
        input: impl Into<InputInterpretation>,
        roll: RollSettings,
        layers: &AdjustmentLayerSnapshot,
        matrix: DMat3,
        area: SourceRegion,
    ) -> Result<(), Error> {
        crate::photographic::graph::admission::prepare(limits, input, roll, layers, matrix, area)
            .map(|_| ())
    }

    pub(crate) fn validate_controls(&self, limits: &wgpu::Limits) -> Result<(), Error> {
        if let Processing::Photograph {
            source,
            grading,
            area,
        } = &self.processing
        {
            crate::photographic::graph::admission::prepare(
                limits,
                source.input(),
                grading.roll_settings(),
                grading.snapshot(),
                source.matrix(),
                *area,
            )?;
        }
        Ok(())
    }

    pub fn input_transform(&self) -> &InputTransform {
        match &self.processing {
            Processing::Photograph { source, .. } => source,
            _ => panic!("source inspection has no photographic input program"),
        }
    }

    pub fn snapshot(&self) -> &AdjustmentLayerSnapshot {
        self.grade()
            .expect("source inspection has no grade")
            .snapshot()
    }

    pub fn byte_len(&self) -> u64 {
        self.grade().map_or(0, |grade| grade.byte_len())
    }
}

impl AuthoredPhotograph {
    /// Capture all photographic components and source interpretation from one recipe.
    #[cfg(all(
        feature = "project",
        feature = "render",
        any(
            feature = "raw",
            all(
                feature = "gpu",
                feature = "raw",
                feature = "project",
                feature = "render"
            )
        ),
        any(
            all(
                feature = "gpu",
                feature = "raw",
                feature = "project",
                feature = "render"
            ),
            test
        )
    ))]
    pub(crate) fn from_recipe(
        limits: &wgpu::Limits,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<Self, Error> {
        let input = recipe.neutral.input;
        let matrix = input.positive_matrix(
            DMat3::from_cols_array_2d(&recipe.neutral.source_development.resolved()?.camera_to_ap1),
            recipe
                .neutral
                .reference
                .as_ref()
                .map(|reference| reference.ev()),
        )?;
        let mut authored = Self::new(
            limits,
            input,
            recipe.roll,
            recipe.grade.clone(),
            matrix,
            recipe
                .neutral
                .source_development
                .resolved()?
                .layout
                .active_area
                .into(),
        )?
        .with_luts(recipe.luts.clone())
        .with_definition({
            let mut definition = crate::photographic::graph::authoring::Assembly::default();
            definition.resolve_source_scale(recipe)?;
            definition
        });
        authored.repairs = recipe.repairs.clone();
        Ok(authored)
    }

    pub fn with_flat_field(
        mut self,
        field: Option<Arc<super::stages::flat_field::GpuFlatField>>,
    ) -> Self {
        self.field = field;
        self
    }

    /// Rendering is downstream of photographic processing; source inspection bypasses both LUTs.
    pub fn with_luts(mut self, luts: impl Into<crate::looks::LutChain>) -> Self {
        self.luts = if self.is_positive() {
            luts.into()
        } else {
            Default::default()
        };
        self
    }

    pub fn luts(&self) -> &crate::looks::LutChain {
        &self.luts
    }

    pub(crate) fn with_definition(
        mut self,
        pipeline: crate::photographic::graph::authoring::Assembly,
    ) -> Self {
        self.definition = Arc::new(if self.is_positive() {
            pipeline
        } else {
            Default::default()
        });
        self
    }

    pub(crate) fn definition(&self) -> crate::photographic::graph::authoring::Assembly {
        self.definition.as_ref().clone()
    }
}

impl AuthoredPhotograph {
    pub(crate) fn require_source(&self, source: &ProcessingSource) -> Result<(), Error> {
        if let Processing::Parameters(parameters) = &self.processing
            && parameters.graded()
        {
            return Err(Error::InvalidParameter(
                "photographic input requires captured interpretation and grading",
            ));
        }
        if let Processing::Photograph { grading, area, .. } = &self.processing {
            grading.require_geometry(source.geometry())?;
            if let Some(geometry) = source.geometry().filter(|geometry| geometry.is_pair()) {
                for region in geometry.regions() {
                    if region.x < area.x
                        || region.y < area.y
                        || region.x >= area.x + area.width
                        || region.y >= area.y + area.height
                    {
                        return Err(Error::Gpu(
                            "composed input and source geometry regions differ".into(),
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

impl AuthoredPhotograph {
    pub(crate) fn is_positive(&self) -> bool {
        match &self.processing {
            Processing::Parameters(parameters) => parameters.graded(),
            Processing::Photograph { .. } => true,
        }
    }

    pub(crate) fn parameters(&self) -> ProcessingParameters {
        match &self.processing {
            Processing::Parameters(parameters) => **parameters,
            Processing::Photograph {
                source, grading, ..
            } => ProcessingParameters::interpret(
                source.input(),
                grading.roll_settings(),
                source.matrix(),
            )
            .expect("captured photographic constants were admitted"),
        }
    }

    pub(crate) fn grade(&self) -> Option<&Grading> {
        match &self.processing {
            Processing::Photograph { grading, .. } => Some(grading),
            _ => None,
        }
    }

    pub(crate) fn source_transform(&self) -> Option<&InputTransform> {
        match &self.processing {
            Processing::Photograph { source, .. } => Some(source),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn grade_shared(&self) -> Option<&Arc<Grading>> {
        match &self.processing {
            Processing::Photograph { grading, .. } => Some(grading),
            _ => None,
        }
    }
}

impl AuthoredPhotograph {
    pub(crate) fn look_id(&self) -> Option<crate::looks::LookId> {
        self.luts.id()
    }

    /// Look changes rerender, but may reuse an immutable graded AP1 prefix.
    pub(crate) fn same_photographic(&self, other: &Self) -> bool {
        if self.repairs != other.repairs
            || !crate::photographic::stages::healing::fixtures::same(
                &self.replacements,
                &other.replacements,
            )
            || self.field.as_ref().map(|field| field.field())
                != other.field.as_ref().map(|field| field.field())
        {
            return false;
        }
        self.processing.same_content(&other.processing)
            && self.definition.same_authored(&other.definition)
    }
}

impl PartialEq for AuthoredPhotograph {
    fn eq(&self, other: &Self) -> bool {
        self.look_id() == other.look_id() && self.same_photographic(other)
    }
}

impl std::fmt::Debug for AuthoredPhotograph {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthoredPhotograph")
            .field(
                "inspection",
                &matches!(self.processing, Processing::Parameters(_)),
            )
            .field("look", &self.look_id())
            .field("definition", &self.definition)
            .field(
                "snapshot",
                &match &self.processing {
                    Processing::Photograph { grading, .. } => Some(grading.snapshot()),
                    _ => None,
                },
            )
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        grain::{GrainPreset, GrainSettings},
        photographic::{graph::authoring::Assembly, stages::halation::HalationSettings},
    };

    #[test]
    fn authored_photographs_can_be_shared_with_a_worker() {
        fn send_sync<T: Send + Sync>() {}
        send_sync::<AuthoredPhotograph>();
    }

    #[cfg(all(
        feature = "project",
        feature = "render",
        any(
            feature = "raw",
            all(
                feature = "gpu",
                feature = "raw",
                feature = "project",
                feature = "render"
            )
        )
    ))]
    #[test]
    fn one_recipe_captures_interpretation_roll_layers_crop_seed_and_look() {
        use crate::project::{Project, Source, SourceId};
        let mut project = Project {
            input: crate::processing::InputSettings::Digital {},
            ..Default::default()
        };
        let id = project
            .add_source(Source {
                capture_time: None,
                starting_ev: None,

                id: SourceId(0),
                path: "authored.dng".into(),
                white_balance: Some(crate::project::RecordedWhiteBalance {
                    mode: crate::project::DevelopmentWhiteBalance::Unity,
                    gains: [1.; 4],
                }),

                orientation: Default::default(),
                crop: Some(crate::crop::Crop {
                    center: [312., 212.],
                    size: [300, 200],
                    angle: 0.19,
                }),
                repairs: Default::default(),
                adjustment_layers: Some(crate::project::AdjustmentLayers::with_global(
                    crate::adjustment_layers::AdjustmentLayerSettings {
                        exposure: 0.2,
                        saturation: 0.8,
                        ..Default::default()
                    },
                )),
            })
            .unwrap();
        project.roll.exposure = 0.35;
        project.rendering.grain = crate::photographic::stages::grain::GrainSettings {
            enabled: true,
            size: 0.04,
            image_sigma: 0.04,
            ..Default::default()
        };
        project.rendering.lut = Some(Arc::new(
            crate::looks::LookAsset::new(
                "Captured".into(),
                Arc::new(crate::looks::Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4; 3]; 8]).unwrap()),
            )
            .unwrap(),
        ));
        let source = project.source(id).unwrap();
        let development = crate::source::Development::synthetic(
            source,
            [12, 12, 600, 400],
            DMat3::from_diagonal(DVec3::new(0.9, 1.1, 1.2)).to_cols_array_2d(),
        );
        let mut recipe = project
            .image_recipe_with_source(source, development.clone().into(), None)
            .unwrap();
        recipe.neutral.reference = Some(crate::exposure_reference::ReferenceExposure::Matched(
            crate::exposure_reference::StartingExposure {
                ev: 1.,
                samples: 8,
                spread: 0.,
            },
        ));
        let captured = AuthoredPhotograph::from_recipe(&wgpu::Limits::default(), &recipe).unwrap();
        assert_eq!(
            captured.input_transform().matrix(),
            DMat3::from_diagonal(DVec3::new(1.8, 2.2, 2.4))
        );
        assert_ne!(recipe.roll, RollSettings::default());
        assert!(recipe.grade.layers().iter().any(|layer| layer.is_active()));
        assert_eq!(captured.input_transform().input(), recipe.neutral.input);
        assert_eq!(captured.grade().unwrap().roll_settings(), recipe.roll);
        assert_eq!(captured.snapshot(), &recipe.grade);
        let pipeline = captured.definition();
        let film = pipeline.grain.unwrap();
        assert!((film.image_mtf_sigma - 0.08).abs() < 1e-12);
        assert!((film.grain_size - 0.11).abs() < 1e-12);
        assert_eq!(pipeline.seed, id.0);
        assert_eq!(captured.luts().id(), recipe.luts.id());
        let override_view = captured.clone().with_definition(Default::default());
        assert!(override_view.definition().is_empty());
        assert_eq!(
            film,
            recipe
                .grain
                .parameters(recipe.composition.crop().size)
                .unwrap()
                .unwrap()
        );
        assert_ne!(override_view.clone(), captured.clone());
        project.rendering.grain.enabled = false;
        project.rendering.lut = None;
        project.source_mut(id).unwrap().crop = None;
        assert!(captured.definition().same_authored(&pipeline));
        assert!(
            AuthoredPhotograph::from_recipe(
                &wgpu::Limits::default(),
                &project
                    .image_recipe_with_source(project.source(id).unwrap(), development.into(), None)
                    .unwrap(),
            )
            .unwrap()
            .definition()
            .is_empty()
        );
    }

    #[test]
    fn source_inspection_cannot_adopt_grain() {
        let source = AuthoredPhotograph::from(ProcessingParameters::source());
        let pipeline =
            Assembly::film(GrainPreset::ThirtyFiveMm.settings(), [3000, 2000], 17).unwrap();
        assert!(!pipeline.is_empty(), "the attempted effect must be active");
        let film = source.clone().with_definition(pipeline);
        assert_eq!(source, film);
        assert!(film.definition().is_empty());
    }

    fn positive_fixture() -> AuthoredPhotograph {
        AuthoredPhotograph::from(
            ProcessingParameters::interpret(
                crate::processing::InputInterpretation::Digital,
                Default::default(),
                glam::DMat3::IDENTITY,
            )
            .unwrap(),
        )
    }

    #[test]
    fn captured_crop_dimensions_change_emulation_identity_but_not_the_clean_plate() {
        let base = positive_fixture();
        let capture = |film, size| {
            base.clone()
                .with_definition(Assembly::film(film, size, 17).unwrap())
        };
        assert_eq!(
            capture(Default::default(), [6000, 4000]),
            capture(Default::default(), [3000, 2000])
        );
        assert_ne!(
            capture(GrainPreset::ThirtyFiveMm.settings(), [6000, 4000]),
            capture(GrainPreset::ThirtyFiveMm.settings(), [3000, 2000])
        );
    }

    #[cfg(all(
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    #[test]
    fn enabled_processing_requires_explicit_crop_context_not_a_source_or_tile_fallback() {
        assert!(Assembly::film(GrainPreset::ThirtyFiveMm.settings(), [0; 2], 17).is_err());
        let pipeline =
            Assembly::film(GrainPreset::ThirtyFiveMm.settings(), [3000, 2000], 17).unwrap();
        let input = positive_fixture().with_definition(pipeline);
        assert!(!input.definition().is_empty());
    }

    #[test]
    fn grain_changes_photographic_content_identity() {
        let base = positive_fixture();
        let settings = GrainSettings {
            enabled: true,
            size: 0.025,
            image_sigma: 0.025,
            amount: 0.040,
            ..Default::default()
        };
        let capture = |seed| {
            base.clone()
                .with_definition(Assembly::film(settings, [3000, 2000], seed).unwrap())
        };
        let film = capture(0);
        assert_ne!(base, film);
        assert!(!base.same_photographic(&film));
        assert!(
            film.definition()
                .grain
                .is_some_and(|grain| grain.amplitude > 0.)
        );
        assert_ne!(film, capture(42));
    }

    fn base() -> AuthoredPhotograph {
        AuthoredPhotograph::from(
            ProcessingParameters::interpret(
                crate::processing::InputSettings::Digital {},
                Default::default(),
                glam::DMat3::IDENTITY,
            )
            .unwrap(),
        )
    }

    fn capture(halo: HalationSettings, frame: [u32; 2]) -> AuthoredPhotograph {
        base().with_definition(Assembly::emulation(Default::default(), halo, frame, 0).unwrap())
    }

    #[test]
    fn active_halation_invalidates_photographic_content_and_tracks_crop_size() {
        let clean = base();
        let settings = HalationSettings {
            enabled: true,
            ..Default::default()
        };
        let halo = capture(settings, [6000, 4000]);
        assert_ne!(clean, halo);
        assert!(!clean.same_photographic(&halo));
        assert!(halo.definition().grain.is_none());
        for changed in [
            capture(settings, [3000, 2000]),
            capture(
                HalationSettings {
                    strength: 0.4,
                    ..settings
                },
                [6000, 4000],
            ),
            capture(
                HalationSettings {
                    size: 0.2,
                    ..settings
                },
                [6000, 4000],
            ),
        ] {
            assert!(!halo.same_photographic(&changed));
        }
    }

    #[test]
    fn disabled_custom_halation_and_zero_strength_do_not_change_content_identity() {
        let clean = base();
        for halo in [
            HalationSettings {
                enabled: false,
                strength: 0.4,
                size: 0.2,
            },
            HalationSettings {
                enabled: true,
                strength: 0.,
                ..Default::default()
            },
        ] {
            assert_eq!(clean, capture(halo, [3000, 2000]));
        }
    }

    #[test]
    fn source_inspection_never_adopts_halation() {
        let source = AuthoredPhotograph::from(ProcessingParameters::source());
        let pipeline = Assembly::emulation(
            Default::default(),
            HalationSettings {
                enabled: true,
                ..Default::default()
            },
            [3000, 2000],
            0,
        )
        .unwrap();
        assert!(!pipeline.is_empty(), "the attempted effect must be active");
        let candidate = source.clone().with_definition(pipeline);
        assert_eq!(source, candidate);
        assert!(candidate.definition().is_empty());
    }
}
