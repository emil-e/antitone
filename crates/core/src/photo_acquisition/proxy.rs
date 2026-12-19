//! Camera samples and photographic recipes for consumers that can reuse a raster.
use super::{PhotoFacts, Photos};
use crate::{
    Error,
    image_recipe::ImageRecipe,
    source::{CameraPixels, DevelopmentWhiteBalance, Priority, SourceKey},
};
use std::{path::Path, sync::Arc};

/// The inspected development and the registration that requested it stay together
/// while the caller looks for compatible pixels in its own storage.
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
    pub fn available(&self) -> Option<Arc<CameraPixels>> {
        self.photos.sources.available_proxy(&self.key)
    }

    pub async fn acquire(
        &self,
        cached: Option<Arc<CameraPixels>>,
        recipe: Option<&mut Arc<ImageRecipe>>,
    ) -> Result<Arc<CameraPixels>, Error> {
        if let Some(recipe) = &recipe {
            self.check_binding(recipe)?;
        }
        let (pixels, developed) = match cached {
            Some(pixels) => (pixels, None),
            None => {
                let loaded = self
                    .photos
                    .sources
                    .load_proxy(self.key.clone(), self.priority)
                    .await?;
                (loaded.pixels, loaded.developed)
            }
        };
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
        Ok(pixels)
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
        if !recipe.neutral.input.is_negative() && recipe.neutral.starting_exposure().is_none() {
            let value = self
                .photos
                .starting_exposure(&self.key, self.facts.clone(), developed, self.priority)
                .await?;
            Arc::make_mut(recipe).neutral.reference = Some(value);
        }
        Ok(())
    }
}
