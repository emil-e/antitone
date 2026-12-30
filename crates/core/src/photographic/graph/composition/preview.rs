//! Compose only the resources requested by this preview, independently of presentation.
use super::*;
use crate::photographic::camera::camera_source;
use crate::photographic::graph::{request::PhotographRequest, view_source::SourceRequest};
use crate::photographic::stages::{
    display_rendering as drt, flat_field::resources::Cache, look::Looks,
};
use crate::scan::CapturedSource;

pub(crate) struct Preview<'a> {
    pub limits: &'a wgpu::Limits,
    pub corrections: &'a Arc<Cache>,
    pub looks: &'a Looks,
    pub target: &'a drt::Target,
}

impl Preview<'_> {
    async fn positive(
        &self,
        camera: Camera<'_>,
        field: Option<Arc<GpuFlatField>>,
        recipe: &ImageRecipe,
        finish: Finish,
    ) -> Result<Value, Error> {
        photograph(
            self.limits,
            camera,
            field,
            recipe,
            finish,
            self.looks,
            Fidelity::AllowOmissions,
        )
        .await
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

    pub(crate) async fn original(
        &self,
        capture: &PhotographRequest,
        source: &Arc<CapturedSource>,
    ) -> Result<Value, Error> {
        let field = self.field(capture).await?;
        let scene = match capture {
            PhotographRequest::Recipe(recipe) => {
                self.positive(Camera::Capture(source), field, recipe, Finish::CameraGrid)
                    .await?
            }
            PhotographRequest::Inspection(view, _) => inspection_original(
                camera_source(source)?,
                field,
                source.info().transforms.unity,
                *view,
            )?,
            #[cfg(test)]
            PhotographRequest::Fixture(input) => {
                return authoring::original_chain(
                    source,
                    None,
                    field,
                    input,
                    self.looks,
                    self.target,
                );
            }
        };
        self.target.apply(scene)
    }

    pub(crate) async fn working(
        &self,
        capture: &PhotographRequest,
        source: &Arc<CapturedSource>,
        spec: &SourceRequest,
    ) -> Result<Value, Error> {
        let field = self.field(capture).await?;
        let frame = spec.frame();
        let scene = match capture {
            PhotographRequest::Recipe(recipe) => {
                self.positive(Camera::Capture(source), field, recipe, Finish::View(frame))
                    .await?
            }
            PhotographRequest::Inspection(view, _) => {
                let neutral = capture.original_neutral(
                    camera_source(source)?,
                    field,
                    source.info().transforms.unity,
                )?;
                let neutral = request::reconstruct_view_input(neutral, frame)?;
                inspection_view(neutral, view.parameters()?, frame)?
            }
            #[cfg(test)]
            PhotographRequest::Fixture(input) => {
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
                self.looks.apply(image, input.luts())?
            }
        };
        self.target.apply(scene)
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
                    Camera::Proxy(source, layout),
                    field,
                    recipe,
                    Finish::CameraGrid,
                )
                .await?
            }
            PhotographRequest::Inspection(view, _) => {
                let light = resident::camera_light(source, resident::raster(source, layout))?;
                resident::inspection(light, source, field, *view)?
            }
            #[cfg(test)]
            PhotographRequest::Fixture(input) => {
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
                self.looks.apply(image, input.luts())?
            }
        };
        self.target.apply(scene)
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
        let scene = match capture {
            PhotographRequest::Recipe(recipe) => {
                let geometry = source
                    .geometry()
                    .ok_or_else(|| Error::Gpu("preview source has no geometry".into()))?;
                if geometry.region() != frame.composition.area() {
                    return Err(Error::Gpu(
                        "preview source geometry differs from the view frame".into(),
                    ));
                }
                self.positive(
                    Camera::Proxy(source, geometry.size()),
                    field,
                    recipe,
                    Finish::View(frame),
                )
                .await?
            }
            PhotographRequest::Inspection(view, _) => {
                let neutral = capture.proxy_prefix(source, field, frame)?;
                inspection_view(neutral, view.parameters()?, frame)?
            }
            #[cfg(test)]
            PhotographRequest::Fixture(input) => {
                let image = capture.proxy_fixture(source, input, frame)?;
                self.looks.apply(image, input.luts())?
            }
        };
        self.target.apply(scene)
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
