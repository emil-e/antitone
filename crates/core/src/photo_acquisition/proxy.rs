//! Camera samples and photographic recipes for consumers that can reuse a raster.
use super::{PhotoFacts, Photos};
#[cfg(feature = "render")]
use crate::rendering::preview::{GpuCaptureProxies, GpuCaptureProxy, PreviewRenderer};
use crate::{
    Error,
    capture::{
        CaptureKey, CaptureProxies, CaptureProxy, Priority, ProxyLoad, capture_proxies::Lookup,
    },
    image_recipe::ImageRecipe,
};
use std::{path::Path, sync::Arc};

/// A shared camera raster still needs this registration's binding and starting exposure.
pub struct ProxyRequest<'a> {
    photos: &'a Photos,
    facts: Arc<PhotoFacts>,
    key: CaptureKey,
    priority: Priority,
}

impl Photos {
    pub async fn proxy(
        &self,
        locator: &Path,
        facts: Arc<PhotoFacts>,
        priority: Priority,
    ) -> Result<ProxyRequest<'_>, Error> {
        let key = self.capture_key(locator, &facts).await?;
        Ok(ProxyRequest {
            photos: self,
            facts,
            key,
            priority,
        })
    }
}

impl ProxyRequest<'_> {
    pub async fn acquire(
        &self,
        proxies: &CaptureProxies,
        recipe: Option<&mut Arc<ImageRecipe>>,
        context: &crate::evaluation::Context,
        queue: &crate::gpu::submission::Queue,
    ) -> Result<(Arc<CaptureProxy>, Lookup), Error> {
        if let Some(recipe) = &recipe {
            self.check_binding(recipe)?;
        }
        let ProxyLoad {
            pixels,
            capture,
            lookup,
        } = proxies
            .acquire(
                self.key.clone(),
                self.priority,
                sample_proxy(context, queue),
            )
            .await?;
        if !self.key.matches_proxy(&pixels) {
            return Err(Error::Raw("proxy differs from requested source".into()));
        }
        self.finish(recipe, capture, context, queue).await?;
        Ok((pixels, lookup))
    }

    /// Resolve this registration and return the shared upload separately: a retired
    /// GPU ticket need not cancel useful source acquisition or disk publication.
    #[cfg(feature = "render")]
    pub async fn prepare_gpu(
        &self,
        proxies: &GpuCaptureProxies,
        renderer: &PreviewRenderer,
        recipe: Option<&mut Arc<ImageRecipe>>,
    ) -> Result<
        (
            impl Future<Output = Result<Arc<GpuCaptureProxy>, Error>> + use<>,
            Option<Lookup>,
        ),
        Error,
    > {
        if let Some(recipe) = &recipe {
            self.check_binding(recipe)?;
        }
        let load = proxies.acquire(renderer, &self.key, self.priority).await?;
        self.finish(
            recipe,
            load.capture,
            renderer.evaluation(),
            renderer.queue(),
        )
        .await?;
        Ok((load.upload, load.lookup))
    }

    fn check_binding(&self, recipe: &ImageRecipe) -> Result<(), Error> {
        let binding = &recipe.neutral.binding;
        if !binding.matches_file(self.key.file().path()) || binding.info() != self.key.info() {
            return Err(Error::Raw(
                "proxy request differs from the photographic recipe".into(),
            ));
        }
        Ok(())
    }

    async fn finish(
        &self,
        recipe: Option<&mut Arc<ImageRecipe>>,
        capture: Option<Arc<crate::scan::LoadedCapture>>,
        context: &crate::evaluation::Context,
        queue: &crate::gpu::submission::Queue,
    ) -> Result<(), Error> {
        let Some(recipe) = recipe else {
            return Ok(());
        };
        if !recipe.neutral.input().is_negative() && recipe.neutral.starting_exposure().is_none() {
            let value = self
                .photos
                .starting_exposure(
                    &self.key,
                    self.facts.clone(),
                    capture,
                    self.priority,
                    context,
                    queue,
                )
                .await?;
            Arc::make_mut(recipe).neutral.supply_reference(Some(&value));
        }
        Ok(())
    }
}

pub(crate) fn sample_proxy(
    context: &crate::evaluation::Context,
    queue: &crate::gpu::submission::Queue,
) -> impl FnOnce(
    Arc<crate::scan::LoadedCapture>,
    &dyn Fn() -> bool,
) -> Result<CaptureProxy, crate::capture::Error>
+ use<> {
    let context = context.clone();
    let queue = queue.clone();
    move |source, cancelled| {
        crate::photographic::camera::measurement::proxy_with_cancel(
            &context, &queue, &source, cancelled,
        )
        .map_err(|error| crate::capture::Error::Acquisition(error.to_string()))
    }
}
