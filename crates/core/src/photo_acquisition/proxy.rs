//! Camera samples and photographic recipes for consumers that can reuse a raster.
use super::{PhotoFacts, Photos};
use crate::{
    Error,
    image_recipe::ImageRecipe,
    source::{
        CameraPixels, CameraPreviews, DevelopmentWhiteBalance, Priority, ProxyLoad, SourceKey,
        camera_previews::Lookup,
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
        previews: &CameraPreviews,
        recipe: Option<&mut Arc<ImageRecipe>>,
    ) -> Result<(Arc<CameraPixels>, Lookup), Error> {
        if let Some(recipe) = &recipe {
            self.check_binding(recipe)?;
        }
        let ProxyLoad {
            pixels,
            developed,
            lookup,
        } = previews.acquire(self.key.clone(), self.priority).await?;
        if let Some(recipe) = recipe {
            if !self.key.matches_proxy(&pixels)
                || !pixels.matches_provenance(self.key.file(), self.key.development())
            {
                return Err(Error::Raw("proxy differs from requested source".into()));
            }
            self.resolve(recipe, developed).await?;
        } else if developed.is_some() && self.photos.sources.known_viewing(&self.key).is_none() {
            self.photos
                .inspect(self.key.path(), &self.facts, self.key.development().mode)
                .await?;
        }
        Ok((pixels, lookup))
    }

    /// A retained camera raster can supply pixels, never a registration's grade.
    pub async fn reuse(&self, recipe: &mut Arc<ImageRecipe>) -> Result<(), Error> {
        self.check_binding(recipe)?;
        self.resolve(recipe, None).await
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

    async fn resolve(
        &self,
        recipe: &mut Arc<ImageRecipe>,
        developed: Option<Arc<crate::scan::DevelopedSource>>,
    ) -> Result<(), Error> {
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
