//! Processed thumbnails: image retention, preparation and worker execution.
use crate::{
    project::SourceId,
    rendering::OutputTarget,
    rendering::preview::{CameraCalculation, DisplayFrame, DisplayTexture, PreviewRenderer},
    source::{self as source_loading, FileKey, SourceKey as NativeKey},
};
use std::{path::PathBuf, sync::Arc};
pub(crate) mod disk;
pub(crate) mod lru;
mod worker;
use lru::Cache;
pub(crate) use worker::Worker;
pub(crate) use worker::{Job, Outcome, Services, Stopped};
#[cfg(test)]
pub(crate) use worker::{Submission, prepare_proxy};
const SOURCE_SIZE: u32 = Proxy::MAX_EDGE;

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
    pub(crate) attempted_sources: Vec<SourceKey>,
    pub(crate) gpu: Option<Arc<PreviewRenderer>>,
    pub(crate) services: Option<Services>,
    pub(crate) generation: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) pending: Option<(u64, ImageKey)>,
}

impl Processed {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            cache: Cache::new(budget, |key: &ImageKey, value: &CachedProduct| {
                key.retained_bytes()
                    - key
                        .luts()
                        .assets()
                        .map(|asset| asset.numeric_bytes())
                        .sum::<usize>()
                    + match value {
                        Ok(product) => {
                            product.byte_len()
                                - product
                                    .look_resources()
                                    .iter()
                                    .map(|lut| lut.byte_len() as usize)
                                    .sum::<usize>()
                        }
                        Err(reason) => 1024 + reason.capacity(),
                    }
            })
            .with_shared_weight(shared_look_bytes),
            attempted_sources: Vec::new(),
            gpu: None,
            services: None,
            generation: Arc::default(),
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
        sources: Option<Arc<dyn source_loading::SourceProvider>>,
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
        let generation = self.generation.clone();
        let ticket = generation.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let previous = render
            .then(|| {
                self.source_product(&key)
                    .map(|(old, product)| (old.source.id, product.clone()))
            })
            .flatten();
        let cancelled = crate::cancellation::Cancellation::default();
        let retire = cancelled.cancel_on_drop();
        let job = Job {
            generation: generation.clone(),
            cancelled,
            ticket,
            key: key.clone(),
            locator,
            render,
            priority,
            previous,
        };
        self.pending = Some((ticket, key.clone()));
        Some((
            async move { services.process(job, sources).await },
            Dispatch {
                id: Ticket { ticket, generation },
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
                    self.cache
                        .insert(key.clone(), Err("Thumbnail worker stopped".into()));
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
        if !matching
            || !source_current
            || self.generation.load(std::sync::atomic::Ordering::Relaxed) != outcome.ticket
            || !recipe_current(&outcome.key)
        {
            return false;
        }
        match outcome.image {
            Ok(Some(image)) => {
                self.cache.retain(|key, _| key.source != outcome.key.source);
                self.cache.insert(outcome.key, Ok(image));
                true
            }
            Err(error) => {
                self.cache.insert(outcome.key, Err(error));
                false
            }
            Ok(None) => false,
        }
    }

    pub(crate) fn can_retain(&self, key: &ImageKey) -> bool {
        let Some(mut extra) = key.estimated_product_bytes() else {
            return false;
        };
        for look in key.luts().assets() {
            if self.cache.entries.iter().any(|(old, _)| {
                old.luts()
                    .assets()
                    .any(|old| old.allocation() == look.allocation())
            }) {
                extra -= look.numeric_bytes();
            }
            if self.cache.entries.iter().any(|(_, product)| {
                product.as_ref().ok().is_some_and(|product| {
                    product
                        .look_resources()
                        .iter()
                        .any(|old| old.id() == look.id())
                })
            }) {
                // The renderer reuses a live immutable GPU LUT by content identity.
                extra -= look.gpu_bytes() as usize;
            }
        }
        self.cache.can_retain(extra)
    }

    pub(crate) fn source_product(&self, key: &ImageKey) -> Option<(&ImageKey, &Arc<Product>)> {
        key.version.recipe()?;
        self.cache.entries.iter().rev().find_map(|(old, product)| {
            let product = product.as_ref().ok()?;
            (key.source.same_pixels(&old.source) && product.positive().is_some())
                .then_some((old, product))
        })
    }

    pub(crate) fn previous_product(&self, key: &ImageKey) -> Option<(&ImageKey, &Arc<Product>)> {
        self.cache.entries.iter().rev().find_map(|(old, product)| {
            let product = product.as_ref().ok()?;
            key.can_show_previous(old).then_some((old, product))
        })
    }

    pub(crate) fn set_budget(&mut self, bytes: usize) -> usize {
        self.cache.set_budget(bytes);
        self.cache.measured_bytes()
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
        self.pending = None;
        self.generation
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    pub(crate) fn stopped(&mut self, ticket: u64, key: ImageKey) {
        self.services = None;
        if self
            .pending
            .as_ref()
            .is_some_and(|(pending, _)| *pending == ticket)
        {
            self.pending = None;
            self.cache
                .insert(key, Err("Thumbnail worker stopped".into()));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SourceKey {
    pub(crate) id: SourceId,
    pub(crate) file: FileKey,
    pub(crate) development: crate::development_metadata::Capture,
}

impl SourceKey {
    #[cfg(test)]
    pub(crate) fn test_development(
        id: SourceId,
        file: &FileKey,
        development: crate::source::Development,
    ) -> crate::development_metadata::Capture {
        use crate::development_metadata::{Capture, Entry, Metadata};
        let mut photo = crate::project::Source::new(file.path().to_owned());
        photo.id = id;
        let mode = development.mode;
        let metadata = Metadata {
            entries: vec![Entry {
                source: id,
                origin: file.path().to_owned(),
                development,
                initial_photo: None,
            }],
        };
        Capture::for_source(&photo, file.path(), mode, &metadata)
    }

    #[cfg(test)]
    pub(crate) fn set_test_development(&mut self, development: crate::source::Development) {
        self.development = Self::test_development(self.id, &self.file, development);
    }

    pub(crate) fn store_key_at(&self, path: &std::path::Path) -> Option<NativeKey> {
        let development = self.development.resolved().ok()?;
        Some(NativeKey::for_load(path, self.file.clone(), development))
    }

    pub(crate) fn store_key(&self) -> Option<NativeKey> {
        self.store_key_at(self.file.path())
    }

    fn same_raster(&self, other: &Self) -> bool {
        self.id == other.id
            && self.file == other.file
            && self
                .development
                .resolved()
                .ok()
                .zip(other.development.resolved().ok())
                .is_some_and(|(a, b)| a.layout.active_area == b.layout.active_area)
    }

    pub(crate) fn same_pixels(&self, other: &Self) -> bool {
        self.id == other.id
            && self
                .store_key()
                .zip(other.store_key())
                .is_some_and(|(a, b)| a == b)
    }

    #[cfg(test)]
    pub(crate) fn new(
        source: &crate::project::Source,
        file: FileKey,
        mode: crate::source::DevelopmentWhiteBalance,
        metadata: &crate::development_metadata::Metadata,
    ) -> Self {
        let development =
            crate::development_metadata::Capture::for_source(source, file.path(), mode, metadata);
        Self {
            id: source.id,
            file,
            development,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ImageKey {
    pub(crate) source: SourceKey,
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

    pub(crate) fn recipe_mut(&mut self) -> Option<&mut Arc<crate::image_recipe::ImageRecipe>> {
        match self {
            Self::Graded(recipe) => Some(recipe),
            _ => None,
        }
    }
}

pub(crate) enum Product {
    Camera(Arc<CameraCalculation>),
    Graded(Arc<DisplayFrame>),
}

impl Product {
    pub(crate) fn camera(image: Arc<CameraCalculation>) -> Arc<Self> {
        Arc::new(Self::Camera(image))
    }

    pub(crate) fn positive(&self) -> Option<&Arc<DisplayFrame>> {
        match self {
            Self::Graded(frame) => Some(frame),
            Self::Camera(_) => None,
        }
    }

    pub(crate) fn texture(&self) -> &Arc<DisplayTexture> {
        match self {
            Self::Camera(image) => image.texture(),
            Self::Graded(frame) => frame.texture(),
        }
    }

    pub(crate) fn overhead(positive: bool) -> usize {
        std::mem::size_of::<Self>()
            + std::mem::size_of::<DisplayTexture>()
            + 1024
            + if positive {
                DisplayFrame::allocation_overhead()
            } else {
                std::mem::size_of::<CameraCalculation>()
            }
    }

    pub(crate) fn look_resources(&self) -> Vec<Arc<crate::photographic::stages::look::Lut>> {
        match self {
            Self::Camera(image) => image.look_resources(),
            Self::Graded(frame) => frame.look_resources(),
        }
    }

    pub(crate) fn byte_len(&self) -> usize {
        let [width, height] = self.texture().size();
        let texture = u64::from(width) * u64::from(height) * 16;
        let retained = match self {
            Self::Camera(image) => {
                let (source, working) = image.processing_byte_len();
                source + working
            }
            Self::Graded(frame) => frame.photographic_bytes(),
        };
        (texture + retained) as usize + Self::overhead(self.positive().is_some())
    }
}

impl ImageKey {
    #[cfg(test)]
    pub(crate) fn field(&self) -> Option<&Arc<crate::flat_field::FlatField>> {
        self.version.recipe()?.neutral.correction.as_ref()
    }

    pub(crate) fn luts(&self) -> crate::colour_treatments::LutChain {
        self.version
            .recipe()
            .map_or_else(Default::default, |recipe| recipe.luts.clone())
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            + self.source.file.retained_path_bytes()
            + match &self.version {
                Version::Graded(recipe) => recipe.retained_bytes(),
                Version::Unavailable(reason) => reason.capacity(),
                Version::Camera => 0,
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

    pub(crate) fn estimated_product_bytes(&self) -> Option<usize> {
        let recipe = self.version.recipe();
        let positive = recipe.is_some();
        let mut bytes =
            256_u64 * 256 * if positive { 64 } else { 48 } + Product::overhead(positive) as u64;
        if let Some(recipe) = recipe {
            if recipe.grain.enabled {
                bytes = bytes.checked_add(256 * 256 * 16)?;
            }
            for look in recipe.luts.assets() {
                bytes = bytes
                    .checked_add(256 * 256 * 16)?
                    .checked_add(look.gpu_bytes())?;
            }
            bytes = bytes.checked_add(
                2 * (crate::photographic::stages::grading::Grading::byte_len_for(&recipe.grade)
                    + recipe.grade.retained_bytes() as u64),
            )?;
        }
        usize::try_from(bytes)
            .ok()?
            .checked_add(self.retained_bytes())
    }
}

pub(crate) use crate::scan::CameraPixels as Proxy;

pub(crate) type CachedProduct = Result<Arc<Product>, String>;

pub(crate) fn shared_look_bytes(
    entries: &std::collections::VecDeque<(ImageKey, CachedProduct)>,
) -> usize {
    let mut cpu = std::collections::HashSet::new();
    let mut gpu = std::collections::HashSet::new();
    let mut bytes = 0;
    for (key, product) in entries {
        for asset in key.luts().assets() {
            if cpu.insert(asset.allocation()) {
                bytes += asset.numeric_bytes();
            }
        }
        if let Ok(product) = product {
            for lut in product.look_resources() {
                if gpu.insert(Arc::as_ptr(&lut)) {
                    bytes += lut.byte_len() as usize;
                }
            }
        }
    }
    bytes
}

#[derive(Clone)]
pub(crate) struct Ticket {
    pub(crate) ticket: u64,
    generation: Arc<std::sync::atomic::AtomicU64>,
}

impl PartialEq for Ticket {
    fn eq(&self, other: &Self) -> bool {
        self.ticket == other.ticket && Arc::ptr_eq(&self.generation, &other.generation)
    }
}

pub(crate) struct Dispatch {
    pub(crate) id: Ticket,
    pub(crate) key: ImageKey,
    pub(crate) retire: crate::cancellation::CancelOnDrop,
}

#[cfg(test)]
mod tests;
