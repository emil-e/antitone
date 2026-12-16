//! Compose only the resources requested by this preview, independently of presentation.
use super::*;
use crate::photographic::camera::camera_source;
use crate::photographic::graph::{request::PhotographRequest, view_source::SourceRequest};
use crate::photographic::stages::{
    display_rendering as drt, flat_field::resources::Cache, look::Looks,
};
use crate::scan::DevelopedSource;

pub(crate) struct Preview<'a> {
    pub limits: &'a wgpu::Limits,
    pub corrections: &'a Arc<Cache>,
    pub looks: &'a Looks,
    pub target: &'a drt::Target,
}

pub(crate) async fn preview_display(
    capture: &PhotographRequest,
    image: Value,
    looks: &Looks,
    target: &drt::Target,
) -> Result<Value, Error> {
    match capture {
        PhotographRequest::Recipe(recipe) => {
            composition::display(
                image,
                &recipe.luts,
                looks,
                target,
                composition::Fidelity::AllowOmissions,
            )
            .await
        }
        PhotographRequest::Inspection(..) => target.apply(image),
        #[cfg(test)]
        PhotographRequest::Fixture(input) => display_output(image, input.luts(), looks, target),
    }
}

impl Preview<'_> {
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
        developed: &Arc<DevelopedSource>,
    ) -> Result<Value, Error> {
        let image = match capture {
            PhotographRequest::Recipe(recipe) => processed_originals(
                self.limits,
                native_source(developed, recipe)?,
                self.field(capture).await?,
                recipe,
            )?,
            PhotographRequest::Inspection(view, _) => inspection_original(
                camera_source(developed)?,
                self.field(capture).await?,
                developed.camera_to_ap1(),
                *view,
            )?,
            #[cfg(test)]
            PhotographRequest::Fixture(input) => {
                return authoring::original_chain(
                    developed,
                    None,
                    input.field.clone(),
                    input,
                    self.looks,
                    self.target,
                );
            }
        };
        preview_display(capture, image, self.looks, self.target).await
    }

    pub(crate) async fn working(
        &self,
        capture: &PhotographRequest,
        developed: &Arc<DevelopedSource>,
        spec: &SourceRequest,
        quality: PreviewQuality,
    ) -> Result<Value, Error> {
        let image = match capture {
            PhotographRequest::Recipe(recipe) => composition::preview(
                self.limits,
                self.field(capture).await?,
                developed,
                recipe,
                (spec.frame(), quality),
            )?,
            #[cfg(test)]
            PhotographRequest::Fixture(input) if input.is_positive() => {
                authoring::PhotographTaps::preview_with_input(
                    camera_source(developed)?,
                    input.field.clone(),
                    input,
                    spec.frame(),
                )?
                .processed
            }
            PhotographRequest::Inspection(view, _) => {
                let neutral = capture.original_neutral(
                    camera_source(developed)?,
                    self.field(capture).await?,
                    developed.camera_to_ap1(),
                )?;
                let neutral = request::reconstruct_view_input(neutral, spec.frame())?;
                composition::inspection_view(neutral, view.parameters()?, spec.frame())?
            }
            #[cfg(test)]
            PhotographRequest::Fixture(input) => {
                let source = capture.source_view(developed, self.field(capture).await?, spec)?;
                PhotographRequest::filtered_fixture(spec, source, input)?
            }
        };

        preview_display(capture, image, self.looks, self.target).await
    }

    pub(crate) async fn resident(
        &self,
        capture: &PhotographRequest,
        source: &ProcessingSource,
        layout: [u32; 2],
        identity: Option<&crate::photographic::camera::identity::Identity>,
    ) -> Result<Value, Error> {
        capture.require_sampled(identity)?;
        let image =
            capture.resident_processed(self.limits, source, layout, self.field(capture).await?)?;
        preview_display(capture, image, self.looks, self.target).await
    }

    pub(crate) async fn proxy(
        &self,
        capture: &PhotographRequest,
        source: &ProcessingSource,
        spec: &SourceRequest,
    ) -> Result<Value, Error> {
        capture.require_sampled(Some(&spec.identity))?;
        let image = capture.proxy_processed(
            self.limits,
            source,
            self.field(capture).await?,
            spec.frame(),
        )?;
        preview_display(capture, image, self.looks, self.target).await
    }

    pub(crate) async fn thumbnail(
        &self,
        recipe: &Arc<ImageRecipe>,
        source: &ProcessingSource,
        spec: &SourceRequest,
    ) -> Result<Value, Error> {
        let capture = PhotographRequest::Recipe(recipe.clone());
        capture.require_sampled(Some(&spec.identity))?;
        let image = thumbnail(
            self.limits,
            source,
            self.field(&capture).await?,
            recipe,
            spec.frame(),
        )?;
        preview_display(&capture, image, self.looks, self.target).await
    }
}
