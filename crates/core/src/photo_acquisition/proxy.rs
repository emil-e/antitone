//! Camera samples and photographic recipes for consumers that can reuse a raster.
use super::{PhotoFacts, Photos};
#[cfg(feature = "render")]
use crate::rendering::preview::{GpuSourceProxies, GpuSourceProxy, PreviewRenderer};
use crate::{
    Error,
    image_recipe::ImageRecipe,
    source::{
        DevelopmentWhiteBalance, Priority, ProxyLoad, SourceKey, SourceProxies, SourceProxy,
        source_proxies::Lookup,
    },
};
use std::{path::Path, sync::Arc};

/// A shared camera raster still needs this registration's binding and starting exposure.
pub struct ProxyRequest<'a> {
    photos: &'a Photos,
    facts: Arc<PhotoFacts>,
    key: SourceKey,
    priority: Priority,
}

impl Photos {
    pub async fn proxy(
        &self,
        locator: &Path,
        facts: Arc<PhotoFacts>,
        mode: DevelopmentWhiteBalance,
        priority: Priority,
    ) -> Result<ProxyRequest<'_>, Error> {
        let key = self.source_key(locator, &facts, mode).await?;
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
        proxies: &SourceProxies,
        recipe: Option<&mut Arc<ImageRecipe>>,
    ) -> Result<(Arc<SourceProxy>, Lookup), Error> {
        if let Some(recipe) = &recipe {
            self.check_binding(recipe)?;
        }
        let ProxyLoad {
            pixels,
            developed,
            lookup,
        } = proxies.acquire(self.key.clone(), self.priority).await?;
        if recipe.is_some()
            && (!self.key.matches_proxy(&pixels)
                || !pixels.matches_provenance(self.key.file(), self.key.development()))
        {
            return Err(Error::Raw("proxy differs from requested source".into()));
        }
        self.finish(recipe, developed).await?;
        Ok((pixels, lookup))
    }

    /// Resolve this registration and return the shared upload separately: a retired
    /// GPU ticket need not cancel useful source acquisition or disk publication.
    #[cfg(feature = "render")]
    pub async fn prepare_gpu(
        &self,
        proxies: &GpuSourceProxies,
        renderer: &PreviewRenderer,
        recipe: Option<&mut Arc<ImageRecipe>>,
    ) -> Result<
        (
            impl Future<Output = Result<Arc<GpuSourceProxy>, Error>> + use<>,
            Option<Lookup>,
        ),
        Error,
    > {
        if let Some(recipe) = &recipe {
            self.check_binding(recipe)?;
        }
        let load = proxies.acquire(renderer, &self.key, self.priority).await?;
        self.finish(recipe, load.developed).await?;
        Ok((load.upload, load.lookup))
    }

    fn check_binding(&self, recipe: &ImageRecipe) -> Result<(), Error> {
        let binding = &recipe.neutral.binding;
        if !binding.matches_file(self.key.file().path())
            || binding.development() != self.key.development()
        {
            return Err(Error::Raw(
                "proxy request differs from the photographic recipe".into(),
            ));
        }
        Ok(())
    }

    async fn finish(
        &self,
        recipe: Option<&mut Arc<ImageRecipe>>,
        developed: Option<Arc<crate::scan::DevelopedSource>>,
    ) -> Result<(), Error> {
        let Some(recipe) = recipe else {
            if developed.is_some() && self.photos.sources.known_viewing(&self.key).is_none() {
                self.photos
                    .inspect(self.key.path(), &self.facts, self.key.development().mode)
                    .await?;
            }
            return Ok(());
        };
        if !recipe.neutral.input().is_negative() && recipe.neutral.starting_exposure().is_none() {
            let value = self
                .photos
                .starting_exposure(&self.key, self.facts.clone(), developed, self.priority)
                .await?;
            Arc::make_mut(recipe).neutral.supply_reference(Some(&value));
        }
        Ok(())
    }
}
