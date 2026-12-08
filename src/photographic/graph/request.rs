//! Select a photograph or its source-view branch; prepared arguments stay in graph operations.

use super::view_source::SourceRequest;
use super::*;
use crate::image_recipe::{
    ImageRecipe,
    quality::{PreviewQuality, Quality},
};
use crate::looks::LutChain;
use crate::photographic::camera::camera_source;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::stages::interpretation::InspectionView;
use crate::photographic::stages::{display_rendering as drt, look::Looks};
#[cfg(test)]
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::scan::DevelopedSource;

static NO_LUTS: LutChain = LutChain {
    lut: None,
    film_and_paper: None,
};

#[derive(Clone, PartialEq)]
pub enum PhotographRequest {
    Recipe(Arc<ImageRecipe>),

    Inspection(InspectionView, Option<Arc<crate::flat_field::FlatField>>),
    #[cfg(test)]
    Fixture(AuthoredPhotograph),
}

impl PhotographRequest {
    pub fn inspection(parameters: ProcessingParameters) -> Result<Self, Error> {
        Ok(Self::Inspection(
            InspectionView::from_parameters(parameters)?,
            None,
        ))
    }

    pub fn with_inspection_correction(
        mut self,
        map: Option<Arc<crate::flat_field::FlatField>>,
    ) -> Self {
        if let Self::Inspection(_, correction) = &mut self {
            *correction = map;
        }
        self
    }

    pub fn correction_map(&self) -> Option<&Arc<crate::flat_field::FlatField>> {
        match self {
            Self::Recipe(recipe) => recipe.neutral.correction.as_ref(),
            Self::Inspection(_, map) => map.as_ref(),
            #[cfg(test)]
            Self::Fixture(input) => input.field.as_ref().map(|field| field.field()),
        }
    }

    pub(crate) fn correction(
        &self,
        cache: &crate::photographic::stages::flat_field::resources::Cache,
    ) -> Result<Option<Arc<GpuFlatField>>, Error> {
        #[cfg(test)]
        if let Self::Fixture(input) = self {
            return Ok(input.field.clone());
        }
        cache.gpu(self.correction_map())
    }

    pub fn recipe(&self) -> Option<&Arc<ImageRecipe>> {
        match self {
            Self::Recipe(recipe) => Some(recipe),
            _ => None,
        }
    }

    pub fn is_inspection(&self) -> bool {
        match self {
            Self::Recipe(_) => false,
            Self::Inspection(_, _) => true,
            #[cfg(test)]
            Self::Fixture(input) => !input.is_positive(),
        }
    }

    pub fn luts(&self) -> &LutChain {
        match self {
            Self::Recipe(recipe) => &recipe.luts,
            Self::Inspection(_, _) => &NO_LUTS,
            #[cfg(test)]
            Self::Fixture(input) => input.luts(),
        }
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render",
        feature = "ocio-reference"
    ))]
    pub(crate) fn look_id(&self) -> Option<crate::looks::LookId> {
        self.luts().id()
    }
}

impl PhotographRequest {
    pub(crate) fn display(
        &self,
        image: Value,
        looks: &Looks,
        target: &drt::Target,
    ) -> Result<Value, Error> {
        display_output(image, self.luts(), looks, target)
    }

    pub(crate) fn original(
        &self,
        device: &wgpu::Device,
        corrections: &crate::photographic::stages::flat_field::resources::Cache,
        developed: &Arc<DevelopedSource>,
        looks: &Looks,
        target: &drt::Target,
    ) -> Result<Value, Error> {
        let photograph = match self {
            Self::Recipe(recipe) => {
                composition::native_originals(device, corrections, developed, recipe)?
            }
            Self::Inspection(view, _) => composition::inspection_original(
                camera_source(developed)?,
                self.correction(corrections)?,
                developed.camera_to_ap1(),
                *view,
            )?,
            #[cfg(test)]
            Self::Fixture(input) => {
                return super::authoring::original_chain(
                    &device.limits(),
                    developed,
                    None,
                    input.field.clone(),
                    input,
                    looks,
                    target,
                );
            }
        };
        self.display(photograph, looks, target)
    }

    pub fn validate(&self, limits: &wgpu::Limits) -> Result<(), Error> {
        match self {
            Self::Recipe(recipe) => {
                let program = self.input_transform()?;
                super::admission::prepare(
                    limits,
                    program.input(),
                    recipe.roll,
                    &recipe.grade,
                    program.matrix(),
                    recipe
                        .neutral
                        .binding
                        .development()
                        .layout
                        .active_area
                        .into(),
                )
                .map(|_| ())
            }
            Self::Inspection(_, _) => Ok(()),
            #[cfg(test)]
            Self::Fixture(input) => input.validate_controls(limits),
        }
    }

    pub(crate) fn input_transform(
        &self,
    ) -> Result<crate::photographic::stages::interpretation::InputTransform, Error> {
        match self {
            Self::Recipe(recipe) => {
                crate::photographic::stages::interpretation::InputTransform::from_recipe(
                    &recipe.neutral,
                )
            }
            Self::Inspection(_, _) => Err(Error::InvalidParameter(
                "a positive requires input interpretation",
            )),
            #[cfg(test)]
            Self::Fixture(input) => {
                input
                    .source_transform()
                    .copied()
                    .ok_or(Error::InvalidParameter(
                        "fixture has no input interpretation",
                    ))
            }
        }
    }

    fn neutral(
        &self,
        source: Value,
        field: Option<Arc<GpuFlatField>>,
        mapping: Mapping,
        matrix: glam::DMat3,
        continuous: bool,
        quality: Quality,
    ) -> Result<Value, Error> {
        let (program, repairs) = match self {
            Self::Recipe(recipe) => {
                composition::require_field(field.as_ref(), recipe)?;
                let repairs = if quality.includes_repairs() {
                    recipe.repairs.as_slice()
                } else {
                    &[]
                };
                (Some(self.input_transform()?), repairs)
            }
            Self::Inspection(_, _) => (None, &[][..]),
            #[cfg(test)]
            Self::Fixture(input) => (input.source_transform().copied(), input.repairs.as_slice()),
        };
        let (matrix, interpretation) = if let Some(program) = program {
            (program.matrix(), Interpretation::Program(program))
        } else {
            (
                matrix,
                Interpretation::Packed(ProcessingParameters::source()),
            )
        };
        #[cfg(test)]
        let replacements = match self {
            Self::Fixture(input) => input.replacements.as_slice(),
            _ => &[],
        };
        validate_camera_range(matrix, field.as_deref(), continuous)?;
        let camera = camera_image(source, field, mapping);
        let unrepaired = composition::interpret_camera(camera, interpretation, matrix)?;
        composition::repair_neutral(
            unrepaired,
            mapping,
            repairs,
            #[cfg(test)]
            replacements,
        )
    }

    pub(crate) fn original_neutral(
        &self,
        source: Value,
        field: Option<Arc<GpuFlatField>>,
        matrix: glam::DMat3,
    ) -> Result<Value, Error> {
        if source.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2]) {
            return Err(Error::InvalidParameter(
                "neutral conversion requires original camera cells",
            ));
        }
        self.neutral(
            source,
            field,
            Mapping::Originals,
            matrix,
            true,
            Quality::Originals,
        )
    }

    pub(crate) fn proxy_prefix(
        &self,
        source: &ProcessingSource,
        field: Option<Arc<GpuFlatField>>,
        frame: crate::frame_raster::FrameRaster,
    ) -> Result<Value, Error> {
        let root = self.proxy_neutral(source, field, frame.composition.area())?;
        reconstruct_view_input(root, frame)
    }

    fn proxy_neutral(
        &self,
        source: &ProcessingSource,
        field: Option<Arc<GpuFlatField>>,
        area: crate::geometry::SourceRegion,
    ) -> Result<Value, Error> {
        let geometry = source
            .geometry()
            .ok_or_else(|| Error::Gpu("preview source has no geometry".into()))?;
        if geometry.region() != area {
            return Err(Error::Gpu(
                "preview source geometry differs from the view frame".into(),
            ));
        }
        #[cfg(test)]
        if let Self::Fixture(input) = self
            && (!input.repairs.is_empty() || !input.replacements.is_empty())
        {
            return Err(Error::Gpu(
                "repaired previews require original-coordinate acquisition".into(),
            ));
        }
        let raster =
            crate::photographic::raster::Raster::region(geometry.region(), geometry.size());
        let codes = resident::codes(source, raster)?;
        if let Some(recipe) = self.recipe() {
            composition::sampled_unrepaired(codes, source, field, recipe)
        } else {
            self.neutral(
                codes,
                field,
                Mapping::Resident(Some(geometry)),
                source.camera_matrix(),
                source.continuous,
                Quality::CameraProxy,
            )
        }
    }

    pub(crate) fn require_sampled(
        &self,
        identity: Option<&crate::photographic::camera::identity::Identity>,
    ) -> Result<(), Error> {
        if let (Some(recipe), Some(identity)) = (self.recipe(), identity) {
            Self::require_sampled_source(recipe, identity)?;
            recipe.neutral.require_starting_exposure()?;
        }
        Ok(())
    }

    fn require_sampled_source(
        recipe: &ImageRecipe,
        identity: &crate::photographic::camera::identity::Identity,
    ) -> Result<(), Error> {
        let expected = &recipe.neutral.binding;
        if identity
            .file()
            .is_some_and(|file| !expected.matches_file(file))
        {
            return Err(Error::Raw(
                "captured recipe belongs to a different source file".into(),
            ));
        }
        if !identity.matches_development(expected.development()) {
            return Err(Error::Raw(
                "captured recipe differs from proxy development".into(),
            ));
        }
        Ok(())
    }

    pub(crate) fn require_proxy(&self, proxy: &crate::scan::CameraPixels) -> Result<(), Error> {
        let recipe = self.recipe().expect("sampled positive has a recipe");
        let identity = crate::photographic::camera::identity::Identity::proxy(proxy);
        Self::require_sampled_source(recipe, &identity)?;
        if glam::DMat3::from_cols_array_2d(&recipe.neutral.binding.development().camera_to_ap1)
            != proxy.camera_to_ap1()
        {
            return Err(Error::Gpu(
                "camera proxy does not match thumbnail source raster".into(),
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn filtered_fixture(
        limits: &wgpu::Limits,
        spec: &SourceRequest,
        neutral: Value,
        input: &AuthoredPhotograph,
    ) -> Result<Value, Error> {
        let presentation = spec.frame();
        if spec.is_inspection() {
            return Self::inspection_fixture(neutral, input, presentation);
        }
        let program = input.source_transform().ok_or_else(|| {
            Error::Gpu("positive view requires captured source interpretation".into())
        })?;
        if input_transform(&neutral)?.is_some_and(|captured| captured != *program) {
            return Err(Error::Gpu("physical-view source is stale".into()));
        }
        input.grade().unwrap().require_extent(spec.area)?;
        input.validate_controls(limits)?;
        let stages = input.definition();
        let grading = input
            .grade()
            .unwrap()
            .for_grid(neutral.domain().grid.coverage);
        authoring::filtered(
            &grading,
            neutral,
            &stages,
            presentation,
            spec.working_frame(),
        )
    }

    #[cfg(test)]
    fn inspection_fixture(
        neutral: Value,
        input: &AuthoredPhotograph,
        frame: crate::frame_raster::FrameRaster,
    ) -> Result<Value, Error> {
        if input.grade().is_some() {
            return Err(Error::Gpu(
                "physical-view source inspection identity differs".into(),
            ));
        }
        let view = InspectionView::from_parameters(input.parameters())?;
        composition::inspection_view(neutral, view.parameters()?, frame)
    }

    #[cfg(test)]
    pub(crate) fn source_view(
        &self,
        developed: &Arc<DevelopedSource>,
        field: Option<Arc<GpuFlatField>>,
        spec: &SourceRequest,
    ) -> Result<Value, Error> {
        let neutral =
            self.original_neutral(camera_source(developed)?, field, developed.camera_to_ap1())?;
        reconstruct_view_input(neutral, spec.working_frame())
    }

    #[cfg(test)]
    pub(crate) fn processing(&self, limits: &wgpu::Limits) -> Result<AuthoredPhotograph, Error> {
        let input = match self {
            Self::Recipe(recipe) => AuthoredPhotograph::from_recipe(limits, recipe)?,
            Self::Inspection(view, _) => AuthoredPhotograph::from(view.parameters()?),
            #[cfg(test)]
            Self::Fixture(input) => input.clone(),
        };
        Ok(input)
    }

    pub(crate) fn resident_processed(
        &self,
        limits: &wgpu::Limits,
        source: &ProcessingSource,
        layout: [u32; 2],
        field: Option<Arc<GpuFlatField>>,
    ) -> Result<Value, Error> {
        let image = match self {
            Self::Recipe(recipe) => {
                composition::processed_resident(limits, source, layout, field, recipe)?
            }
            Self::Inspection(view, _) => {
                let raster = resident::raster(source, layout);
                resident::inspection(resident::codes(source, raster)?, source, field, *view)?
            }
            #[cfg(test)]
            Self::Fixture(input) => {
                let raster = resident::raster(source, layout);
                let codes = resident::codes(source, raster)?;
                if let Some(program) = input.source_transform() {
                    input.definition().compose(resident::photograph(
                        limits,
                        codes,
                        source,
                        field,
                        *program,
                        input.grade().expect("positive grading").clone(),
                        &input.repairs,
                    )?)?
                } else {
                    resident::inspection(
                        codes,
                        source,
                        field,
                        crate::photographic::stages::interpretation::InspectionView::from_parameters(
                            input.parameters(),
                        )?,
                    )?
                }
            }
        };
        Ok(image)
    }

    pub(crate) fn resident_output(
        &self,
        limits: &wgpu::Limits,
        source: &ProcessingSource,
        layout: [u32; 2],
        corrections: &crate::photographic::stages::flat_field::resources::Cache,
        looks: &Looks,
        target: &drt::Target,
    ) -> Result<Value, Error> {
        self.display(
            self.resident_processed(limits, source, layout, self.correction(corrections)?)?,
            looks,
            target,
        )
    }

    pub(crate) fn proxy_output(
        &self,
        limits: &wgpu::Limits,
        source: &ProcessingSource,
        field: Option<Arc<GpuFlatField>>,
        spec: &SourceRequest,
        looks: &Looks,
        target: &drt::Target,
    ) -> Result<Value, Error> {
        self.require_sampled(Some(&spec.identity))?;
        let processed = self.proxy_processed(limits, source, field, spec.frame())?;
        self.display(processed, looks, target)
    }

    pub(crate) fn proxy_processed(
        &self,
        limits: &wgpu::Limits,
        source: &ProcessingSource,
        field: Option<Arc<GpuFlatField>>,
        frame: crate::frame_raster::FrameRaster,
    ) -> Result<Value, Error> {
        let neutral = self.proxy_prefix(source, field, frame)?;
        let processed = match self {
            Self::Recipe(recipe) => {
                composition::grade_display_grid(limits, neutral, recipe, frame)?
            }
            Self::Inspection(view, _) => {
                composition::inspection_view(neutral, view.parameters()?, frame)?
            }
            #[cfg(test)]
            Self::Fixture(input) if input.is_positive() => {
                input.validate_controls(limits)?;
                let grading = input
                    .grade()
                    .unwrap()
                    .for_grid(neutral.domain().grid.coverage);
                grading.require_extent(frame.composition.area())?;
                authoring::filtered(&grading, neutral, &input.definition(), frame, frame)?
            }
            #[cfg(test)]
            Self::Fixture(input) => Self::inspection_fixture(neutral, input, frame)?,
        };
        Ok(processed)
    }

    pub(crate) fn preview_output(
        &self,
        device: &wgpu::Device,
        corrections: &crate::photographic::stages::flat_field::resources::Cache,
        developed: &Arc<DevelopedSource>,
        (spec, quality): (&SourceRequest, PreviewQuality),
        looks: &Looks,
        target: &drt::Target,
    ) -> Result<Value, Error> {
        let limits = &device.limits();
        let image = match self {
            Self::Recipe(recipe) => composition::preview(
                limits,
                corrections,
                developed,
                recipe,
                (spec.frame(), quality),
            )?,
            #[cfg(test)]
            Self::Fixture(input) if input.is_positive() => {
                authoring::PhotographTaps::preview_with_input(
                    limits,
                    camera_source(developed)?,
                    input.field.clone(),
                    input,
                    spec.frame(),
                )?
                .processed
            }
            Self::Inspection(view, _) => {
                let neutral = self.original_neutral(
                    camera_source(developed)?,
                    self.correction(corrections)?,
                    developed.camera_to_ap1(),
                )?;
                let neutral = reconstruct_view_input(neutral, spec.frame())?;
                composition::inspection_view(neutral, view.parameters()?, spec.frame())?
            }
            #[cfg(test)]
            Self::Fixture(input) => {
                let source = self.source_view(developed, self.correction(corrections)?, spec)?;
                Self::filtered_fixture(limits, spec, source, input)?
            }
        };
        self.display(image, looks, target)
    }
}

fn reconstruct_view_input(
    input: Value,
    frame: crate::frame_raster::FrameRaster,
) -> Result<Value, Error> {
    let mut grid = Grid::from(frame);
    grid.coverage = 8;
    crate::reconstruction::reconstruct(input, Domain { bounds: None, grid })
}
