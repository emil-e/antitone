//! Compose only the resources requested by this preview, independently of presentation.
use super::*;
#[cfg(test)]
use crate::photographic::camera::camera_source;
use crate::photographic::graph::{request::PhotographRequest, view_source::SourceRequest};
use crate::photographic::stages::interpretation::InspectionView;
use crate::photographic::stages::{
    display_rendering as drt, flat_field::resources::Cache, look::Looks,
};
use crate::scan::LoadedCapture;
use crate::source_recipe::SourceRecipe;

pub(crate) struct Preview<'a> {
    pub limits: &'a wgpu::Limits,
    pub corrections: &'a Arc<Cache>,
    pub display: Option<(&'a Looks, &'a drt::Target)>,
}

fn inspection_on_view(
    light: Value,
    field: Option<&GpuFlatField>,
    matrix: glam::DMat3,
    continuous: bool,
    frame: FrameRaster,
    view: InspectionView,
) -> Result<Value, Error> {
    // Reconstruct in unity AP1 so inspection controls can reuse the filtered image.
    let neutral = inspect_light(
        light,
        field,
        matrix,
        continuous,
        InspectionView::new(glam::DMat3::IDENTITY, 0.)?,
    )?;
    let filtered = request::reconstruct_view_input(neutral, frame)?;
    inspection_view(filtered, view.parameters()?, frame)
}

impl Preview<'_> {
    async fn positive(
        &self,
        measurements: Measurements,
        field: Option<Arc<GpuFlatField>>,
        recipe: &ImageRecipe,
        finish: Finish,
    ) -> Result<Value, Error> {
        let Some((looks, _)) = self.display else {
            let image = graded(self.limits, measurements, field, recipe, finish)?;
            return match finish {
                Finish::SampleGrid => Ok(image),
                Finish::View(frame) => {
                    PresentationMapping::new(frame, frame, image.domain().grid.coverage)
                        .compose(image)
                }
            };
        };
        photograph(
            self.limits,
            measurements,
            field,
            recipe,
            finish,
            looks,
            Fidelity::AllowOmissions,
        )
        .await
    }

    fn output(&self, scene: Value) -> Result<Value, Error> {
        match self.display {
            Some((_, target)) => target.apply(scene),
            None => Ok(scene),
        }
    }

    #[cfg(test)]
    fn fixture(
        &self,
        input: &crate::photographic::test_inputs::AuthoredPhotograph,
    ) -> crate::photographic::test_inputs::AuthoredPhotograph {
        if self.display.is_some() {
            return input.clone();
        }
        input.clone().with_definition(authoring::Assembly::authored(
            |image, output| match output {
                Some(mapping) => mapping.compose(image),
                None => Ok(image),
            },
        ))
    }

    #[cfg(test)]
    fn fixture_looks(
        &self,
        image: Value,
        input: &crate::photographic::test_inputs::AuthoredPhotograph,
    ) -> Result<Value, Error> {
        match self.display {
            Some((looks, _)) => looks.apply(image, input.luts()),
            None => Ok(image),
        }
    }

    async fn field(&self, capture: &PhotographRequest) -> Result<Option<Arc<GpuFlatField>>, Error> {
        #[cfg(test)]
        if let PhotographRequest::Fixture(input) = capture {
            return Ok(input.field.clone());
        }
        self.corrections
            .prepare(capture.correction_map())
            .acquire()
            .await
            .map_err(Error::Gpu)
    }

    pub(crate) async fn working(
        &self,
        capture: &PhotographRequest,
        source: &Arc<LoadedCapture>,
        spec: &SourceRequest,
    ) -> Result<Value, Error> {
        let field = self.field(capture).await?;
        let frame = spec.frame();
        let scene = match capture {
            PhotographRequest::Recipe(recipe) => {
                let light = recipe.neutral.source.original(source, field.clone())?;
                self.positive(
                    Measurements::Original(light),
                    field,
                    recipe,
                    Finish::View(frame),
                )
                .await?
            }
            PhotographRequest::Inspection(view, correction) => {
                let recipe = SourceRecipe::from_capture(source, correction.clone());
                let light = recipe.original(source, field.clone())?;
                inspection_on_view(
                    light,
                    field.as_deref(),
                    recipe.transforms().unity,
                    true,
                    frame,
                    *view,
                )?
            }
            #[cfg(test)]
            PhotographRequest::Fixture(input) => {
                let input = &self.fixture(input);
                let image = if input.is_positive() {
                    authoring::PhotographTaps::preview_with_input(
                        camera_source(source)?,
                        field,
                        input,
                        frame,
                    )?
                    .processed
                } else {
                    let source = capture.source_view(source, field, spec)?;
                    PhotographRequest::filtered_fixture(spec, source, input)?
                };
                self.fixture_looks(image, input)?
            }
        };
        self.output(scene)
    }

    pub(crate) async fn resident(
        &self,
        capture: &PhotographRequest,
        source: &ProcessingSource,
        layout: [u32; 2],
        identity: Option<&crate::photographic::camera::identity::Identity>,
    ) -> Result<Value, Error> {
        capture.require_sampled(identity)?;
        let field = self.field(capture).await?;
        let scene = match capture {
            PhotographRequest::Recipe(recipe) => {
                self.positive(
                    recipe
                        .neutral
                        .source
                        .sampled(source, layout, field.clone())?,
                    field,
                    recipe,
                    Finish::SampleGrid,
                )
                .await?
            }
            PhotographRequest::Inspection(view, _) => {
                let light = source::sampled_light(source, layout, field.clone())?;
                inspect_light(
                    light,
                    field.as_deref(),
                    source.camera_matrix(),
                    source.continuous,
                    *view,
                )?
            }
            #[cfg(test)]
            PhotographRequest::Fixture(input) => {
                let input = &self.fixture(input);
                let light = resident::camera_light(source, resident::raster(source, layout))?;
                let image = if let Some(program) = input.source_transform() {
                    input.definition().compose(resident::photograph(
                        light,
                        source,
                        field,
                        program.clone(),
                        input.grade().expect("positive grading").clone(),
                        &input.repairs,
                    )?)?
                } else {
                    resident::inspection(light, source, field,
                        crate::photographic::stages::interpretation::InspectionView::from_parameters(input.packed_parameters()?)?,
                    )?
                };
                self.fixture_looks(image, input)?
            }
        };
        self.output(scene)
    }

    pub(crate) async fn proxy(
        &self,
        capture: &PhotographRequest,
        source: &ProcessingSource,
        spec: &SourceRequest,
    ) -> Result<Value, Error> {
        capture.require_sampled(Some(&spec.identity))?;
        let field = self.field(capture).await?;
        let frame = spec.frame();
        let geometry = source
            .geometry()
            .ok_or_else(|| Error::Gpu("preview source has no geometry".into()))?;
        if geometry.region() != frame.composition.area() {
            return Err(Error::Gpu(
                "preview source geometry differs from the view frame".into(),
            ));
        }
        let scene = match capture {
            PhotographRequest::Recipe(recipe) => {
                self.positive(
                    recipe
                        .neutral
                        .source
                        .sampled(source, geometry.size(), field.clone())?,
                    field,
                    recipe,
                    Finish::View(frame),
                )
                .await?
            }
            PhotographRequest::Inspection(view, _) => {
                let light = source::sampled_light(source, geometry.size(), field.clone())?;
                inspection_on_view(
                    light,
                    field.as_deref(),
                    source.camera_matrix(),
                    source.continuous,
                    frame,
                    *view,
                )?
            }
            #[cfg(test)]
            PhotographRequest::Fixture(input) => {
                let input = &self.fixture(input);
                let image = capture.proxy_fixture(source, input, frame)?;
                self.fixture_looks(image, input)?
            }
        };
        self.output(scene)
    }

    pub(crate) async fn thumbnail(
        &self,
        recipe: &Arc<ImageRecipe>,
        source: &ProcessingSource,
        spec: &SourceRequest,
    ) -> Result<Value, Error> {
        self.proxy(&PhotographRequest::Recipe(recipe.clone()), source, spec)
            .await
    }
}
