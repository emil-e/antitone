//! Processed thumbnails: image retention, preparation and worker execution.

pub(crate) use crate::scan::CameraPixels as Proxy;
use crate::{
    Error,
    acquisition::Acquisition,
    project::SourceId,
    rendering::OutputTarget,
    rendering::preview::{
        CameraCalculation, DisplayTexture, FinishedThumbnail, PreviewRenderer, ThumbnailSource,
    },
    source::{self as source_loading, SourceKey as NativeKey},
};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};
pub(crate) mod lru;
mod worker;
use lru::Cache;
pub(crate) use worker::Worker;
pub(crate) use worker::{Job, Outcome, Services, Stopped};
#[cfg(test)]
pub(crate) use worker::{Submission, prepare_proxy};

pub(crate) struct Thumbnail {
    pub product: Arc<Product>,
    pub current: bool,
}

impl Processed {
    pub(crate) fn image(&self, key: &ImageKey) -> Option<Result<Thumbnail, String>> {
        let (product, current) = self.image_product(key)?;
        Some(product.map(|product| Thumbnail { product, current }))
    }

    fn image_product(&self, key: &ImageKey) -> Option<(CachedProduct, bool)> {
        if let Some(product) = self.cache.peek(key) {
            return Some((product.clone(), true));
        }
        self.previous_product(key)
            .map(|(_, product)| (Ok(product.clone()), false))
    }
}

pub(crate) enum Demand {
    Skip,
    Request { render: bool },
}

pub(crate) struct Processed {
    pub(crate) cache: Cache<ImageKey, CachedProduct>,
    pub(crate) attempted_sources: Vec<ThumbnailSourceKey>,
    pub(crate) gpu: Option<Arc<PreviewRenderer>>,
    pub(crate) services: Option<Services>,
    pub(crate) pending: Option<(Ticket, ImageKey)>,
}

impl Processed {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            cache: Cache::new(budget, |key: &ImageKey, value: &CachedProduct| {
                key.storage_bytes()
                    + match value {
                        Ok(product) => product.byte_len(),
                        Err(reason) => reason.capacity(),
                    }
            }),
            attempted_sources: Vec::new(),
            gpu: None,
            services: None,

            pending: None,
        }
    }

    pub(crate) fn for_document(&self, budget: usize) -> Self {
        Self {
            gpu: self.gpu.clone(),
            services: self.services.clone(),
            ..Self::new(budget)
        }
    }

    pub(crate) fn request(
        &mut self,
        key: ImageKey,
        locator: PathBuf,
        render: bool,
        priority: source_loading::Priority,
        acquisition: Option<Acquisition>,
    ) -> Option<(
        impl Future<Output = Result<Outcome, Stopped>> + use<>,
        Dispatch,
    )> {
        if self.pending.is_some() || self.cache.get(&key).is_some() {
            return None;
        }
        let Some(services) = self.services.clone() else {
            self.mark_unavailable(std::slice::from_ref(&key));
            return None;
        };
        let ticket = Ticket::default();
        let camera = render.then(|| self.camera_for(&key)).flatten();
        let cancelled = crate::cancellation::Cancellation::default();
        let retire = cancelled.cancel_on_drop();
        let job = Job {
            cancelled,
            ticket: ticket.clone(),
            key: key.clone(),
            locator,
            render,
            priority,
            camera,
        };
        self.pending = Some((ticket.clone(), key.clone()));
        Some((
            async move { services.process(job, acquisition).await },
            Dispatch {
                id: ticket,
                key,
                retire,
            },
        ))
    }

    pub(crate) fn has_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn pending_key(&self) -> Option<&ImageKey> {
        self.pending.as_ref().map(|(_, key)| key)
    }

    pub(crate) fn reconcile(
        &mut self,
        current: bool,
        visible: bool,
        eager: bool,
        wanted: &[ImageKey],
    ) {
        if !current || (!visible && (!eager || wanted.iter().any(|key| !self.cache.contains(key))))
        {
            self.cancel();
        }
    }

    pub(crate) fn demand(&self, key: &ImageKey, visible: bool) -> Demand {
        if self.cache.contains(key) {
            return Demand::Skip;
        }
        let render = visible || self.can_retain(key);
        if !render && self.attempted_sources.contains(&key.source) {
            return Demand::Skip;
        }
        Demand::Request { render }
    }

    pub(crate) fn mark_unavailable(&mut self, wanted: &[ImageKey]) -> bool {
        if self.services.is_some() {
            return false;
        }
        if self.gpu.is_some() {
            for key in wanted {
                if !self.cache.contains(key) {
                    self.failed(key.clone(), "Thumbnail worker stopped".into());
                }
            }
        }
        true
    }

    pub(crate) fn complete(
        &mut self,
        outcome: Outcome,
        source_current: bool,
        recipe_current: impl FnOnce(&ImageKey) -> bool,
    ) -> bool {
        let matching = self
            .pending
            .as_ref()
            .is_some_and(|(ticket, _)| *ticket == outcome.ticket);
        if matching {
            self.pending = None;
        }
        // The GPU ticket can retire while useful CPU/disk work completes.
        if source_current
            && (outcome.proper || (matching && outcome.image.is_err()))
            && !self.attempted_sources.contains(&outcome.key.source)
        {
            self.attempted_sources.push(outcome.key.source.clone());
        }
        if !matching || !source_current || !recipe_current(&outcome.key) {
            return false;
        }
        match outcome.image {
            Ok(Some(image)) => {
                self.cache.retain(|key, _| key.source != outcome.key.source);
                self.cache.insert(outcome.key, Ok(image));
                true
            }
            Err(error) => {
                self.failed(outcome.key, error);
                false
            }
            Ok(None) => false,
        }
    }

    fn failed(&mut self, key: ImageKey, error: String) {
        // Keep the last successful fallback, but don't accumulate captured edits
        // for every failure while the user changes a setting.
        self.cache
            .retain(|old, entry| old.source != key.source || entry.is_ok());
        self.cache.insert(key, Err(error));
    }

    pub(crate) fn can_retain(&self, key: &ImageKey) -> bool {
        self.cache.can_retain(key.estimated_product_bytes())
    }

    pub(crate) fn camera_for(&self, key: &ImageKey) -> Option<Arc<ThumbnailSource>> {
        key.version.recipe()?;
        self.cache.entries.iter().rev().find_map(|(old, product)| {
            let finished = product.as_ref().ok()?.positive()?;
            key.source
                .same_pixels(&old.source)
                .then(|| finished.camera.clone())
        })
    }

    pub(crate) fn previous_product(&self, key: &ImageKey) -> Option<(&ImageKey, &Arc<Product>)> {
        self.cache.entries.iter().rev().find_map(|(old, product)| {
            let product = product.as_ref().ok()?;
            key.can_show_previous(old).then_some((old, product))
        })
    }

    pub(crate) fn set_budget(&mut self, bytes: usize) {
        self.cache.set_budget(bytes);
    }

    pub(crate) fn touch_visible(&mut self, keys: &[ImageKey]) {
        for key in keys {
            self.cache.get(key);
        }
    }

    pub(crate) fn protect_images(&mut self, mut wanted: Vec<ImageKey>) {
        let previous = wanted
            .iter()
            .filter(|key| {
                !self
                    .cache
                    .entries
                    .iter()
                    .any(|(old, product)| old == *key && product.is_ok())
            })
            .filter_map(|key| self.previous_product(key).map(|(old, _)| old.clone()))
            .collect::<Vec<_>>();
        wanted.extend(previous);
        self.cache.protect(wanted);
    }

    pub(crate) fn cancel(&mut self) {
        if let Some((ticket, _)) = self.pending.take() {
            ticket.0.cancel();
        }
    }

    pub(crate) fn stopped(&mut self, ticket: Ticket, key: ImageKey) {
        self.services = None;
        if self
            .pending
            .as_ref()
            .is_some_and(|(pending, _)| *pending == ticket)
        {
            self.pending = None;
            self.failed(key, "Thumbnail worker stopped".into());
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ThumbnailSourceKey {
    pub(crate) id: SourceId,
    pub(crate) facts: Arc<crate::photo_acquisition::PhotoFacts>,
    pub(crate) mode: crate::source::DevelopmentWhiteBalance,
}

// A header becoming available does not change the identity of an outstanding request.
impl PartialEq for ThumbnailSourceKey {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.facts.file == other.facts.file && self.mode == other.mode
    }
}

impl ThumbnailSourceKey {
    pub(crate) fn development(&self) -> Result<&crate::source::Development, Error> {
        self.facts.development(self.mode)
    }

    #[cfg(test)]
    pub(crate) fn set_test_development(&mut self, development: crate::source::Development) {
        self.mode = development.mode;
        self.facts = Arc::new(crate::photo_acquisition::PhotoFacts::new(
            self.facts.file.clone(),
            None,
        ));
        self.facts.bind(development).unwrap();
    }

    pub(crate) fn store_key_at(&self, path: &Path) -> Option<NativeKey> {
        self.facts.known_key(path, self.mode).ok()
    }

    pub(crate) fn store_key(&self) -> Option<NativeKey> {
        self.store_key_at(self.facts.file.path())
    }

    pub(crate) fn same_raster(&self, other: &Self) -> bool {
        self.id == other.id
            && self.facts.file == other.facts.file
            && self
                .development()
                .ok()
                .zip(other.development().ok())
                .is_some_and(|(a, b)| a.layout.active_area == b.layout.active_area)
    }

    pub(crate) fn same_pixels(&self, other: &Self) -> bool {
        self.id == other.id
            && self
                .store_key()
                .zip(other.store_key())
                .is_some_and(|(a, b)| a == b)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ImageKey {
    pub(crate) source: ThumbnailSourceKey,
    pub(crate) target: OutputTarget,
    pub(crate) version: Version,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Version {
    Camera,
    Graded(Arc<crate::image_recipe::ImageRecipe>),
    Unavailable(String),
}

impl Version {
    pub(crate) fn recipe(&self) -> Option<&Arc<crate::image_recipe::ImageRecipe>> {
        match self {
            Self::Graded(recipe) => Some(recipe),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn recipe_mut(&mut self) -> Option<&mut Arc<crate::image_recipe::ImageRecipe>> {
        match self {
            Self::Graded(recipe) => Some(recipe),
            _ => None,
        }
    }
}

pub(crate) enum Product {
    Camera(Arc<CameraCalculation>),
    Graded(FinishedThumbnail),
}

impl Product {
    pub(crate) fn camera(image: Arc<CameraCalculation>) -> Arc<Self> {
        Arc::new(Self::Camera(image))
    }

    pub(crate) fn positive(&self) -> Option<&FinishedThumbnail> {
        match self {
            Self::Graded(frame) => Some(frame),
            Self::Camera(_) => None,
        }
    }

    pub(crate) fn texture(&self) -> &Arc<DisplayTexture> {
        match self {
            Self::Camera(image) => image.texture(),
            Self::Graded(frame) => &frame.texture,
        }
    }

    // The card cache budgets raster payloads, not the temporary cost of rendering them.
    // Both paths retain float4 camera samples and a target texture. A live inspection
    // also needs a working raster to change gain without replacing the card.
    fn raster_bytes([width, height]: [u32; 2], graded: bool) -> usize {
        width as usize * height as usize * size_of::<[f32; 4]>() * if graded { 2 } else { 3 }
    }

    pub(crate) fn byte_len(&self) -> usize {
        Self::raster_bytes(self.texture().size(), self.positive().is_some())
    }
}

impl ImageKey {
    #[cfg(test)]
    pub(crate) fn field(&self) -> Option<&Arc<crate::flat_field::FlatField>> {
        self.version.recipe()?.neutral.correction.as_ref()
    }

    fn storage_bytes(&self) -> usize {
        size_of::<Self>()
            + size_of::<CachedProduct>()
            + match &self.version {
                Version::Unavailable(reason) => reason.capacity(),
                _ => 0,
            }
    }

    pub(crate) fn can_show_previous(&self, previous: &Self) -> bool {
        match (&self.version, &previous.version) {
            // Finished grades cover the full active raster. The draw applies current framing
            // and interprets the texture in its own output target.
            (Version::Graded(_), Version::Graded(_)) => self.source.same_raster(&previous.source),
            // A resident inspection runs today's parameters on compatible developed samples.
            (Version::Camera | Version::Graded(_), Version::Camera) => {
                self.source.same_pixels(&previous.source)
            }
            _ => false,
        }
    }

    pub(crate) fn estimated_product_bytes(&self) -> usize {
        let size = self
            .source
            .development()
            .ok()
            .and_then(|development| {
                Proxy::dimensions_for(development.layout.active_area.into()).ok()
            })
            .unwrap_or([Proxy::MAX_EDGE; 2]);
        self.storage_bytes() + Product::raster_bytes(size, self.version.recipe().is_some())
    }
}

pub(crate) type CachedProduct = Result<Arc<Product>, String>;

/// One GPU demand. Superseding it wakes graph waiters without cancelling
/// useful document-owned camera acquisition and disk publication.
#[derive(Clone, Default)]
pub(crate) struct Ticket(Arc<crate::cancellation::Cancellation>);

impl Ticket {
    pub(crate) fn retired(&self) -> bool {
        self.0.is_cancelled()
    }
}

impl PartialEq for Ticket {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

#[cfg(test)]
impl std::fmt::Debug for Ticket {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Ticket({:p})", Arc::as_ptr(&self.0))
    }
}

pub(crate) struct Dispatch {
    pub(crate) id: Ticket,
    pub(crate) key: ImageKey,
    pub(crate) retire: crate::cancellation::CancelOnDrop,
}

#[cfg(test)]
mod tests;
