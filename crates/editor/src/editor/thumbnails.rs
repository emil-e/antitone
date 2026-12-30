use super::*;
use super::{canvas::preview::DisplayTarget, editing::session::Reader};
use crate::acquisition::Acquisition;
use crate::application::Executor;
#[cfg(test)]
use crate::gpu::submission::Queue;
use crate::rendering::preview::PhotographRequest;
use crate::rendering::preview::{
    CameraCalculation, DisplayTexture, PreparedCamera, PreviewRenderer,
};
#[cfg(test)]
pub(super) use crate::source::FileKey;
#[cfg(test)]
use crate::source::{SourceKey as NativeKey, source_proxies::disk};
use crate::thumbnails::{
    ImageKey, Outcome, Processed, Product, Services, ThumbnailSourceKey, Version, Worker,
};
#[cfg(test)]
use crate::thumbnails::{Job, Stopped, Submission, lru::Cache};
use std::{cell::RefCell, rc::Rc, time::Instant};

const REFRESH_QUIET_PERIOD: Duration = Duration::from_millis(150);

mod embedded;
mod work;
#[cfg(test)]
mod worker_tests;
#[cfg(test)]
mod workflow_tests;
#[cfg(test)]
pub(super) use crate::scan::SourceProxy as Proxy;

impl ImageKey {
    fn current_recipe(&self, document: &Document) -> bool {
        match &self.version {
            Version::Camera => true,
            Version::Graded(recipe) => document
                .image_recipe(self.source.id)
                .is_ok_and(|current| &current == recipe.as_ref()),
            Version::Unavailable(reason) => document
                .image_recipe(self.source.id)
                .is_err_and(|error| error.to_string() == *reason),
        }
    }
}

/// Tool overrides shared by all cards in a workspace pass.
#[derive(Default)]
pub(super) struct Preview {
    pub photograph: Option<(SourceId, Arc<crate::image_recipe::ImageRecipe>)>,
    pub compositions: Vec<(SourceId, Composition)>,
    pub sources: Vec<SourceId>,
}

impl Preview {
    fn photograph_for(&self, id: SourceId) -> Option<&Arc<crate::image_recipe::ImageRecipe>> {
        let (target, recipe) = self.photograph.as_ref()?;
        (*target == id).then_some(recipe)
    }
}

#[cfg(test)]
fn thumbnail_renderer(
    device: &wgpu::Device,
    queue: &Queue,
    resources: &crate::editor::display::DisplayFixture,
) -> Arc<PreviewRenderer> {
    assert_eq!(resources.evaluation().device(), device);
    resources.renderer(queue)
}

pub(super) struct ThumbnailImages {
    pub(super) processed: Processed,
    work: work::ThumbnailWork,
    composing: Vec<ResidentCalculation>,
    // An upload can replace a visible camera before its first draw is ready.
    // Retain just the old texture through that handoff, not its working storage.
    handoffs: Vec<(std::sync::Weak<CameraCalculation>, Arc<DisplayTexture>)>,
    #[cfg(test)]
    sources: Arc<crate::source::PixelCache>,
    #[cfg(test)]
    seed: Option<Arc<Proxy>>,
    card_limit: usize,
    pressure: memory::Pressure,
    #[cfg(test)]
    test_source_limit: u64,
    refresh: Option<(ImageKey, std::time::Instant)>,
    repaint: Arc<std::sync::OnceLock<egui::Context>>,
    embedded: embedded::EmbeddedPreviews,
    acquisition: Option<Acquisition>,
    #[cfg(test)]
    test_backend: Option<Arc<dyn source_loading::SourceProvider>>,
    visible: Vec<SourceId>,
    preview: Preview,
}

impl Default for ThumbnailImages {
    fn default() -> Self {
        let card_limit = 128 << 20;
        #[cfg(test)]
        let test_source_limit = cache_limits::Hardware::current(None).defaults().cpu_bytes;
        Self {
            processed: Processed::new(card_limit),
            work: Default::default(),
            composing: Vec::new(),
            handoffs: Vec::new(),
            #[cfg(test)]
            sources: Arc::new(crate::source::PixelCache::new(test_source_limit)),
            #[cfg(test)]
            seed: None,
            card_limit,
            pressure: memory::Pressure::Normal,
            #[cfg(test)]
            test_source_limit,
            refresh: None,
            repaint: Arc::default(),
            embedded: Default::default(),
            acquisition: None,
            #[cfg(test)]
            test_backend: None,
            visible: Vec::new(),
            preview: Preview::default(),
        }
    }
}

impl ThumbnailImages {
    #[cfg(test)]
    fn finish_visible_draws(&self) {
        for pending in &self.composing {
            pollster::block_on(pending.drawing.clone()).unwrap();
        }
    }

    #[cfg(test)]
    pub fn seed(&mut self, info: &crate::source::SourceInfo, file: FileKey, proxy: Arc<Proxy>) {
        let path = file.path().to_path_buf();
        let key = crate::source::SourceKey::for_load(&path, file, info);
        self.seed_proxy(key, proxy);
    }

    #[cfg(test)]
    fn seed_proxy(&mut self, key: NativeKey, proxy: Arc<Proxy>) {
        self.sources.publish_proxy(key, proxy.clone()).unwrap();
        self.seed = Some(proxy);
    }

    #[cfg(test)]
    fn release_seed(&mut self) {
        self.seed = None;
    }

    pub(super) fn clear_visible(&mut self) {
        self.visible.clear();
        self.composing.clear();
        self.handoffs.clear();
        self.embedded.request_visible(Vec::new());
        self.processed.protect_images(Vec::new());
    }

    #[cfg(test)]
    pub(super) fn for_sources(sources: Arc<crate::source::PixelCache>) -> Self {
        Self {
            sources,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn with_sources(mut self, sources: Arc<crate::source::PixelCache>) -> Self {
        sources.set_budget(self.test_source_limit);
        self.set_sources(sources);
        self
    }

    #[cfg(test)]
    pub(super) fn set_sources(&mut self, sources: Arc<crate::source::PixelCache>) {
        self.sources = sources;
        if let Some(backend) = self.test_backend.clone() {
            self.set_backend(backend);
        }
    }

    pub(super) fn for_document(
        &self,
        #[cfg(test)] sources: Arc<crate::source::PixelCache>,
        acquisition: Option<Acquisition>,
    ) -> Self {
        #[cfg(test)]
        let acquisition = match self.test_backend.clone() {
            Some(backend) => {
                let disk = self
                    .acquisition
                    .as_ref()
                    .and_then(|a| a.proxies.samples().disk())
                    .cloned();
                Some(Acquisition::new(backend, sources.clone(), disk))
            }
            None => acquisition,
        };
        Self {
            acquisition,
            #[cfg(test)]
            test_backend: self.test_backend.clone(),
            #[cfg(test)]
            sources,
            card_limit: self.card_limit,
            pressure: self.pressure,
            #[cfg(test)]
            test_source_limit: self.test_source_limit,
            processed: self
                .processed
                .for_document(memory::allowance(self.card_limit, self.pressure)),
            repaint: self.repaint.clone(),
            embedded: self.embedded.for_document(),
            ..Self::default()
        }
    }

    #[cfg(test)]
    fn set_backend(&mut self, backend: Arc<dyn source_loading::SourceProvider>) {
        self.test_backend = Some(backend.clone());
        let disk = self
            .acquisition
            .as_ref()
            .and_then(|a| a.proxies.samples().disk())
            .cloned();
        self.acquisition = Some(Acquisition::new(backend, self.sources.clone(), disk));
    }

    #[cfg(test)]
    pub(super) fn default_limits(&self) -> cache_limits::CacheLimits {
        cache_limits::Hardware::current(
            self.processed
                .gpu
                .as_ref()
                .map(|renderer| renderer.evaluation().device()),
        )
        .defaults()
    }

    #[cfg(test)]
    pub(super) fn set_limits(&mut self, limits: cache_limits::CacheLimits) {
        self.apply_test_budgets(memory::CacheBudgets::new(limits, memory::Pressure::Normal));
    }

    #[cfg(test)]
    fn apply_test_budgets(&mut self, budgets: memory::CacheBudgets) {
        self.test_source_limit = budgets.sources as u64;
        let sources = self.sources.clone();
        let evaluation = self
            .processed
            .gpu
            .as_ref()
            .map(|renderer| renderer.evaluation().clone());
        memory::apply_budgets(budgets, &sources, evaluation.as_ref());
        self.apply_pressure(budgets.pressure);
    }

    fn apply_pressure(&mut self, pressure: memory::Pressure) {
        if pressure == memory::Pressure::Critical && self.pressure != pressure {
            self.processed.cancel();
            self.embedded.cancel();
        }
        self.pressure = pressure;
        self.embedded
            .set_budget(memory::allowance(embedded::LIMIT, pressure));
        self.processed
            .set_budget(memory::allowance(self.card_limit, pressure));
    }

    pub(super) fn new(
        gpu: Arc<PreviewRenderer>,
        acquisition: Acquisition,
        card_limit: usize,
    ) -> Self {
        let mut processed = Processed::new(card_limit);
        processed.gpu = Some(gpu.clone());
        processed.services = Some(Services::Production(Worker::new(gpu)));
        Self {
            card_limit,
            #[cfg(test)]
            sources: acquisition.cache.clone(),
            acquisition: Some(acquisition),
            processed,
            embedded: embedded::EmbeddedPreviews::new(),
            ..Self::default()
        }
    }

    #[cfg(test)]
    fn with_disk(
        device: wgpu::Device,
        queue: crate::gpu::submission::Queue,
        renderers: Arc<crate::editor::display::DisplayFixture>,
        disk: Option<disk::DiskCache>,
    ) -> Self {
        Self::with_loader(
            device,
            queue,
            renderers,
            disk,
            source_loading::SourceLoader::new(),
        )
    }

    #[cfg(test)]
    fn with_loader(
        device: wgpu::Device,
        queue: Queue,
        renderers: Arc<crate::editor::display::DisplayFixture>,
        disk: Option<disk::DiskCache>,
        loader: source_loading::SourceLoader,
    ) -> Self {
        Self::with_provider(&device, &queue, &renderers, disk, loader.provider(None))
    }

    #[cfg(test)]
    fn with_provider(
        device: &wgpu::Device,
        queue: &Queue,
        display: &super::display::DisplayFixture,
        disk: Option<disk::DiskCache>,
        provider: Arc<dyn source_loading::SourceProvider>,
    ) -> Self {
        let mut state = Self::with_gpu(
            thumbnail_renderer(device, queue, display),
            disk,
            provider,
            cache_limits::Hardware::current(Some(device)).thumbnail_bytes(),
        );
        state.set_limits(state.default_limits());
        state
    }

    #[cfg(test)]
    fn with_gpu(
        gpu: Arc<PreviewRenderer>,
        disk: Option<disk::DiskCache>,
        backend: Arc<dyn source_loading::SourceProvider>,
        card_limit: usize,
    ) -> Self {
        let cache = Arc::new(crate::source::PixelCache::new(0));
        let acquisition = Acquisition::new(backend.clone(), cache.clone(), disk);
        let mut state = Self::new(gpu, acquisition, card_limit);
        state.test_backend = Some(backend);
        state
    }

    #[cfg(test)]
    pub(super) fn ready_count(&self, document: &Document, target: OutputTarget) -> usize {
        self.processed
            .cache
            .entries
            .iter()
            .filter(|(key, value)| {
                value.is_ok()
                    && key.target == target
                    && key.current_recipe(document)
                    && !matches!(&key.version, Version::Unavailable(_))
                    && (key.version.recipe().is_some() == document.project.input.ready())
                    && document
                        .project
                        .source(key.source.id)
                        .ok()
                        .is_some_and(|source| {
                            ThumbnailSourceKey::for_document(source, document) == key.source
                        })
            })
            .count()
    }

    fn painted_camera(&self, image: &Arc<CameraCalculation>) -> Option<Arc<DisplayTexture>> {
        image.painted_texture().cloned().or_else(|| {
            self.handoffs
                .iter()
                .find(|(next, _)| next.as_ptr() == Arc::as_ptr(image))
                .map(|(_, texture)| texture.clone())
        })
    }

    fn complete(&mut self, outcome: Outcome, document: &Document, target: OutputTarget) -> bool {
        let source_current = document
            .project
            .source(outcome.key.source.id)
            .ok()
            .is_some_and(|source| {
                ThumbnailSourceKey::for_document(source, document) == outcome.key.source
            });
        let handoff = outcome.image.as_ref().ok().and_then(|image| {
            let Product::Camera(next) = image.as_deref()? else {
                return None;
            };
            if !self.visible.contains(&outcome.key.source.id) {
                return None;
            }
            let (_, previous) = self.processed.previous_product(&outcome.key)?;
            let Product::Camera(old) = previous.as_ref() else {
                return None;
            };
            Some((Arc::downgrade(next), self.painted_camera(old)?))
        });
        let preview = &self.preview;
        let accepted = self.processed.complete(outcome, source_current, |key| {
            if key.target != target {
                return false;
            }
            match preview.photograph_for(key.source.id) {
                Some(recipe) => key.version.recipe() == Some(recipe),
                None => key.current_recipe(document),
            }
        });
        if accepted && let Some(handoff) = handoff {
            self.handoffs.push(handoff);
        }
        accepted
    }
}

/// The registered roll supplies source facts; working settings supply the image.
struct Roll {
    document: Arc<Document>,
    project: Arc<crate::project::Project>,
    target: OutputTarget,
}

impl Roll {
    fn read(reader: &Reader, output: &DisplayTarget) -> Result<Self, Error> {
        let document = reader.accepted()?;
        let project = reader.effective()?;
        let target = output.resolve(project.rendering.display_target);
        Ok(Self {
            document,
            project,
            target,
        })
    }

    fn key(&self, source: &Source, preview: &Preview) -> ImageKey {
        let key = ThumbnailSourceKey::for_document(source, &self.document);
        let version = if key.facts.info().is_err() {
            // Acquire the camera proxy before binding edits to a raster.
            Version::Camera
        } else {
            match self.recipe(source.id, preview) {
                Ok(None) => Version::Camera,
                Ok(Some(recipe)) => Version::Graded(recipe),
                Err(reason) => Version::Unavailable(reason),
            }
        };
        ImageKey {
            source: key,
            version,
            target: self.target,
        }
    }

    fn recipe(
        &self,
        id: SourceId,
        preview: &Preview,
    ) -> Result<Option<Arc<crate::image_recipe::ImageRecipe>>, String> {
        if !self.project.input.ready() || preview.sources.contains(&id) {
            return Ok(None);
        }
        if let Some(recipe) = preview.photograph_for(id) {
            return Ok(Some(recipe.clone()));
        }
        self.document
            .image_recipe_in(&self.project, id)
            .map(|recipe| Some(Arc::new(recipe)))
            .map_err(|error| error.to_string())
    }

    fn request(
        &self,
        key: &ImageKey,
        current: bool,
        viewing: viewer::SourceViewing,
    ) -> Result<PhotographRequest, String> {
        if current {
            match &key.version {
                Version::Graded(recipe) => return Ok(PhotographRequest::Recipe(recipe.clone())),
                Version::Unavailable(reason) => return Err(reason.clone()),
                Version::Camera => {}
            }
        }
        let preview = key
            .source
            .facts
            .info()
            .map(|info| info.viewing())
            .unwrap_or_default();
        viewing
            .parameters(&self.project.input, preview)
            .and_then(PhotographRequest::inspection)
            .map_err(|error| error.to_string())
    }
}

impl Preview {
    fn composition(
        &self,
        roll: &Roll,
        source: &Source,
        area: crate::geometry::SourceRegion,
    ) -> Result<Composition, Error> {
        if let Some((_, composition)) = self.compositions.iter().find(|(id, _)| *id == source.id) {
            return Ok(*composition);
        }
        let photo = roll.project.source(source.id)?;
        Composition::with_crop(
            area,
            roll.project.input.scan_orientation(),
            roll.document.photo_orientation_for(photo),
            photo.crop,
        )
    }
}

pub(super) mod card;

/// One document owns the images and all continuations that can publish into them.
pub(super) struct Thumbnails {
    reader: Reader,
    images: RefCell<ThumbnailImages>,
}

/// Transient choices for inspecting and navigating this roll.
pub(super) struct View {
    pub active: Option<SourceId>,
    pub viewing: viewer::SourceViewing,
    pub correction: correction::Handle,
}

/// Every lookup in the workspace contributes to one set of visible photos.
/// The last pass's protection expires even when no surface asks for an image.
pub(super) struct Pass<'s> {
    owner: Rc<Thumbnails>,
    executor: Executor<'s>,
    output: DisplayTarget,
    presentation: Result<Presentation, Error>,
    view: View,
    roll: Roll,
    demand: Demand,
}

#[derive(Default)]
struct Demand {
    seen: std::collections::HashSet<SourceId>,
    visible: Vec<SourceId>,
    placeholders: Vec<ThumbnailSourceKey>,
    composing: Vec<ResidentCalculation>,
}

/// A resident card can be drawn in more than one roll view. Only visible requests
/// keep their suspended graph, and both the pixels and the edits must still match.
struct ResidentCalculation {
    image: Arc<CameraCalculation>,
    request: PhotographRequest,
    drawing: futures_util::future::Shared<
        futures_util::future::LocalBoxFuture<'static, Result<ThumbnailPixels, Error>>,
    >,
}

struct Repaint(Arc<std::sync::OnceLock<egui::Context>>);

impl std::task::Wake for Repaint {
    fn wake(self: Arc<Self>) {
        if let Some(ui) = self.0.get() {
            ui.request_repaint();
        }
    }
}

pub(super) struct CardImage<'a> {
    pub thumbnail: Option<Result<ThumbnailDraw<'a>, String>>,
    pub camera_preview: Option<CameraPreviewDraw>,
}

#[derive(Clone)]
pub(super) struct CameraPreviewDraw {
    texture: egui::TextureHandle,
    size: egui::Vec2,
    mapping: crate::geometry::TextureMapping,
}

impl CameraPreviewDraw {
    fn new(texture: &egui::TextureHandle, composition: Composition) -> Self {
        use crate::geometry::FramePoint;

        let composition = composition.uncropped();
        let mapping = composition.texture_mapping(
            FramePoint([0., 0.]),
            FramePoint(composition.size().map(f64::from)),
            composition.area(),
        );
        let mut size = texture.size_vec2();
        if mapping.x_axis[1] != 0. {
            size = egui::vec2(size.y, size.x);
        }
        Self {
            texture: texture.clone(),
            size,
            mapping,
        }
    }

    pub(super) fn fitted_size(&self, slot: egui::Vec2) -> egui::Vec2 {
        self.size * (slot.x / self.size.x).min(slot.y / self.size.y)
    }

    pub(super) fn paint(&self, painter: &egui::Painter, rect: egui::Rect) {
        let mut mesh = egui::Mesh::with_texture(self.texture.id());
        mesh.add_rect_with_uv(
            rect,
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(1.)),
            egui::Color32::WHITE,
        );
        for vertex in &mut mesh.vertices {
            let egui::Pos2 { x, y } = vertex.uv;
            let [u, v] = std::array::from_fn(|i| {
                self.mapping.origin[i] + x * self.mapping.x_axis[i] + y * self.mapping.y_axis[i]
            });
            vertex.uv = egui::pos2(u, v);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
}

pub(super) struct ThumbnailDraw<'a> {
    pixels: ThumbnailPixels,
    composition: Composition,
    presentation: &'a Result<Presentation, Error>,
}

#[derive(Clone)]
enum ThumbnailPixels {
    Finished(Arc<DisplayTexture>),
    Camera(Arc<PreparedCamera>),
}

impl ThumbnailDraw<'_> {
    pub(super) fn fitted_rect(&self, slot: egui::Rect) -> egui::Rect {
        let [width, height] = self.composition.size();
        let aspect = width as f32 / height as f32;
        let size = egui::vec2(
            (slot.height() * aspect).min(slot.width()),
            (slot.width() / aspect).min(slot.height()),
        );
        egui::Rect::from_center_size(slot.center(), size)
    }

    pub(super) fn show(self, ui: &egui::Ui, full: egui::Rect) -> Result<(), String> {
        let draw = full.intersect(ui.clip_rect());
        let Some(mapping) =
            clipped_mapping(self.composition, full, draw, ui.ctx().pixels_per_point())
        else {
            return Ok(());
        };
        let paint = self.paint(mapping)?;
        ui.painter()
            .with_clip_rect(draw)
            .add(egui_wgpu::Callback::new_paint_callback(draw, paint));
        Ok(())
    }

    fn paint(self, mapping: crate::geometry::TextureMapping) -> Result<ImagePaint, String> {
        let presentation = self.presentation.as_ref().map_err(ToString::to_string)?;
        let paint = match self.pixels {
            ThumbnailPixels::Finished(texture) => {
                ImagePaint::finished_texture(presentation, &texture, mapping)
            }
            ThumbnailPixels::Camera(camera) => {
                ImagePaint::camera_calculation(presentation, camera, mapping)
            }
        };
        paint.map_err(|error| error.to_string())
    }
}

fn clipped_mapping(
    composition: Composition,
    full: egui::Rect,
    draw: egui::Rect,
    scale: f32,
) -> Option<crate::geometry::TextureMapping> {
    use crate::geometry::FramePoint;

    // egui-wgpu clamps offscreen viewports; remap clipped, pixel-rounded bounds
    // instead of squeezing the whole image into the remaining space.
    let min = (full.min.to_vec2() * scale).round();
    let extent = (full.max.to_vec2() * scale).round() - min;
    let draw_min = (draw.min.to_vec2() * scale).round();
    let draw_max = (draw.max.to_vec2() * scale).round();
    if draw_max.x <= draw_min.x || draw_max.y <= draw_min.y {
        return None;
    }
    let dimensions = composition.size();
    let frame_point = |point: egui::Vec2| {
        let fraction = (point - min) / extent;
        FramePoint([
            f64::from(fraction.x) * f64::from(dimensions[0]),
            f64::from(fraction.y) * f64::from(dimensions[1]),
        ])
    };
    Some(composition.texture_mapping(
        frame_point(draw_min),
        frame_point(draw_max),
        composition.area(),
    ))
}

impl Demand {
    fn resident(
        &mut self,
        thumbnails: &ThumbnailImages,
        image: &Arc<CameraCalculation>,
        request: PhotographRequest,
    ) -> Result<Option<ThumbnailPixels>, String> {
        use futures_util::{FutureExt, future::Either};
        use std::{
            future::Future,
            task::{Context, Poll, Waker},
        };

        // Shared wakes every waiter on completion, including the paint polling it.
        // Only share calculations that actually suspend across paints.
        let mut drawing = thumbnails
            .composing
            .iter()
            .find(|pending| Arc::ptr_eq(&pending.image, image) && pending.request == request)
            .map(|pending| Either::Left(pending.drawing.clone()))
            .unwrap_or_else(|| {
                let image = image.clone();
                let request = request.clone();
                Either::Right(
                    async move {
                        let root = image.capture_calculation(&request).await?;
                        if image.prepared(&root) {
                            return Ok(ThumbnailPixels::Finished(image.texture().clone()));
                        }
                        image
                            .request_calculation(root)
                            .await
                            .map(ThumbnailPixels::Camera)
                    }
                    .boxed_local(),
                )
            });
        let wake = Waker::from(Arc::new(Repaint(thumbnails.repaint.clone())));
        match std::pin::Pin::new(&mut drawing).poll(&mut Context::from_waker(&wake)) {
            Poll::Ready(result) => result.map(Some).map_err(|error| error.to_string()),
            Poll::Pending => {
                self.composing.push(ResidentCalculation {
                    image: image.clone(),
                    request,
                    drawing: match drawing {
                        Either::Left(shared) => shared,
                        Either::Right(started) => started.shared(),
                    },
                });
                Ok(thumbnails
                    .painted_camera(image)
                    .map(ThumbnailPixels::Finished))
            }
        }
    }
}

impl Pass<'_> {
    pub(super) fn lookup(&mut self, source: &Source) -> CardImage<'_> {
        let images = self.owner.images.borrow();
        let key = self.roll.key(source, &images.preview);
        let composition = key.source.facts.info().and_then(|info| {
            images
                .preview
                .composition(&self.roll, source, info.area.into())
        });
        let camera_preview = images
            .embedded
            .get(&key.source)
            .zip(composition.as_ref().ok())
            .map(|(texture, composition)| CameraPreviewDraw::new(texture, *composition));
        let processed = images.processed.image(&key);
        let thumbnail = processed.and_then(|result| {
            let result = (|| {
                let thumbnail = result?;
                let pixels = match &*thumbnail.product {
                    Product::Graded(frame) => ThumbnailPixels::Finished(frame.texture.clone()),
                    Product::Camera(image) => {
                        let request =
                            self.roll
                                .request(&key, thumbnail.current, self.view.viewing)?;
                        let correction = self
                            .view
                            .correction
                            .display(self.roll.project.input.flat_field(), &self.executor);
                        if correction.pending() {
                            return Ok(None);
                        }
                        let correction = if correction.error().is_none() {
                            correction.map().cloned()
                        } else {
                            None
                        };
                        let request = request.with_inspection_correction(correction);
                        let Some(pixels) = self.demand.resident(&images, image, request)? else {
                            return Ok(None);
                        };
                        pixels
                    }
                };
                Ok(Some(ThumbnailDraw {
                    pixels,
                    composition: composition.map_err(|error| error.to_string())?,
                    presentation: &self.presentation,
                }))
            })();
            result.transpose()
        });
        if self.demand.seen.insert(source.id) {
            if self.view.active == Some(source.id) {
                self.demand.visible.insert(0, source.id);
            } else {
                self.demand.visible.push(source.id);
            }
            if thumbnail.is_none() {
                self.demand.placeholders.push(key.source);
            }
        }
        CardImage {
            thumbnail,
            camera_preview,
        }
    }
}

impl Drop for Pass<'_> {
    fn drop(&mut self) {
        self.owner.publish(
            std::mem::take(&mut self.demand),
            &self.executor,
            &self.output,
        );
    }
}

impl Thumbnails {
    pub(super) fn new(reader: Reader, images: ThumbnailImages) -> Rc<Self> {
        Rc::new(Self {
            reader,
            images: RefCell::new(images),
        })
    }

    pub(super) fn for_document(
        &self,
        reader: Reader,
        #[cfg(test)] sources: Arc<crate::source::PixelCache>,
        acquisition: Option<Acquisition>,
    ) -> Rc<Self> {
        Self::new(
            reader,
            self.images.borrow().for_document(
                #[cfg(test)]
                sources,
                acquisition,
            ),
        )
    }

    pub(super) fn apply_pressure(&self, pressure: memory::Pressure) {
        self.images.borrow_mut().apply_pressure(pressure);
    }

    pub(super) fn clear_visible(&self) {
        self.images.borrow_mut().clear_visible();
    }

    pub(super) fn pass<'s>(
        self: &Rc<Self>,
        preview: Preview,
        display: &canvas::preview::Display,
        view: View,
        context: &egui::Context,
        executor: Executor<'s>,
    ) -> Pass<'s> {
        let mut images = self.images.borrow_mut();
        images.preview = preview;
        images.repaint.get_or_init(|| context.clone());
        Pass {
            owner: self.clone(),
            roll: Roll::read(&self.reader, &display.output).expect("live thumbnail document"),
            output: display.output.clone(),
            presentation: display.presentation.clone(),
            view,
            executor,
            demand: Demand::default(),
        }
    }

    fn publish(self: &Rc<Self>, demand: Demand, executor: &Executor<'_>, output: &DisplayTarget) {
        let mut images = self.images.borrow_mut();
        images.handoffs.retain(|(next, _)| {
            demand
                .composing
                .iter()
                .any(|pending| next.as_ptr() == Arc::as_ptr(&pending.image))
        });
        images.composing = demand.composing;
        images.visible = demand.visible;
        images.embedded.request_visible(demand.placeholders);
        drop(images);
        self.advance(executor, output);
    }

    pub(super) fn advance(self: &Rc<Self>, executor: &Executor<'_>, output: &DisplayTarget) {
        self.schedule(executor, output, Instant::now(), false);
        let context = self.images.borrow().repaint.get().cloned();
        if let Some(context) = context {
            self.start_embedded(&context, executor);
            let images = self.images.borrow();
            if images.processed.has_pending() || images.embedded.pending() {
                context.request_repaint_after(Duration::from_millis(50));
            }
        }
    }

    fn start_embedded(self: &Rc<Self>, context: &egui::Context, executor: &Executor<'_>) {
        let Ok(document) = self.reader.accepted() else {
            return;
        };
        let mut images = self.images.borrow_mut();
        if images.pressure == memory::Pressure::Critical {
            images.embedded.cancel();
            return;
        }
        let sources = images
            .acquisition
            .as_ref()
            .map(|p| p.photos.sources.clone());
        let next = executor.clone();
        let presentation = context.clone();
        let owner = Rc::downgrade(self);
        images
            .embedded
            .start(&document, sources, context, executor, move |finished| {
                let Some(owner) = owner.upgrade() else { return };
                let Ok(current) = owner.reader.accepted() else {
                    return;
                };
                let more =
                    owner
                        .images
                        .borrow_mut()
                        .embedded
                        .complete(finished, &current, &presentation);
                if more {
                    owner.start_embedded(&presentation, &next);
                }
                next.request_repaint();
            });
    }

    fn request(
        self: &Rc<Self>,
        key: ImageKey,
        render: bool,
        priority: source_loading::Priority,
        executor: &Executor<'_>,
        output: &DisplayTarget,
    ) {
        let Ok(document) = self.reader.accepted() else {
            return;
        };
        let locator = document
            .source_path(key.source.id)
            .expect("thumbnail locator");
        let mut images = self.images.borrow_mut();
        let acquisition = images.acquisition.clone();
        let Some((request, task)) =
            images
                .processed
                .request(key, locator, render, priority, acquisition)
        else {
            return;
        };
        let completion = task.id.clone();
        let fallback = task.key.clone();
        let owner = Rc::downgrade(self);
        let next = executor.clone();
        let output = output.clone();
        let Some(continuation) = executor.spawn(async move {
            let result = request.await;
            let Some(owner) = owner.upgrade() else { return };
            let mut images = owner.images.borrow_mut();
            let Some(pending) = images.work.take(&completion) else {
                return;
            };
            let rendered = match result {
                Ok(outcome) => {
                    let Ok(current) = owner.reader.effective_document() else {
                        return;
                    };
                    let target = output.resolve(current.project.rendering.display_target);
                    images.complete(outcome, &current, target)
                }
                Err(_) => {
                    images.processed.stopped(completion, fallback);
                    false
                }
            };
            drop(pending);
            drop(images);
            owner.schedule(&next, &output, Instant::now(), rendered);
            next.request_repaint();
        }) else {
            images.processed.stopped(task.id, task.key);
            return;
        };
        images.work.track(task, continuation);
    }

    fn schedule(
        self: &Rc<Self>,
        executor: &Executor<'_>,
        output: &DisplayTarget,
        now: Instant,
        continuing: bool,
    ) {
        let Ok(roll) = Roll::read(&self.reader, output) else {
            return;
        };
        let request = self
            .images
            .borrow_mut()
            .next_request(&roll, now, continuing);
        if let Some((key, render, priority)) = request {
            self.request(key, render, priority, executor, output);
        }
    }
}

impl ThumbnailImages {
    fn next_request(
        &mut self,
        roll: &Roll,
        now: Instant,
        continuing: bool,
    ) -> Option<(ImageKey, bool, source_loading::Priority)> {
        let document = &roll.document;
        let protected: Vec<_> = self
            .visible
            .iter()
            .filter_map(|id| document.project.source(*id).ok())
            .map(|source| roll.key(source, &self.preview))
            .collect();
        self.processed.touch_visible(&protected);
        let visible = &self.visible;
        let pressure = self.pressure;
        let eager = pressure == memory::Pressure::Normal;
        if let Some(key) = self.processed.pending_key() {
            let visible = visible.contains(&key.source.id);
            let current = if visible {
                protected.contains(key)
            } else {
                document
                    .project
                    .source(key.source.id)
                    .ok()
                    .map(|source| roll.key(source, &self.preview))
                    .as_ref()
                    == Some(key)
            };
            self.processed
                .reconcile(current, visible, eager, &protected);
        }
        self.processed.protect_images(protected.clone());
        if self.processed.mark_unavailable(&protected)
            || pressure == memory::Pressure::Critical
            || self.processed.has_pending()
        {
            return None;
        }
        let eager_keys = document
            .project
            .sources
            .iter()
            .filter(|source| eager && !visible.contains(&source.id))
            .map(|source| {
                (
                    roll.key(source, &self.preview),
                    source_loading::Priority::Eager,
                )
            });
        let candidates = protected
            .into_iter()
            .map(|key| (key, source_loading::Priority::Visible))
            .chain(eager_keys);
        for (key, priority) in candidates {
            let render = match self
                .processed
                .demand(&key, priority == source_loading::Priority::Visible)
            {
                crate::thumbnails::Demand::Skip => continue,
                crate::thumbnails::Demand::Request { render } => render,
            };
            // Defer the first replacement during a drag, not every card in the roll.
            if !continuing
                && render
                && self
                    .processed
                    .previous_product(&key)
                    .is_some_and(|(_, product)| product.positive().is_some())
                && self.defer_refresh(&key, now)
            {
                return None;
            }
            self.refresh = None;
            return Some((key, render, priority));
        }
        self.refresh = None;
        None
    }

    fn defer_refresh(&mut self, key: &ImageKey, now: std::time::Instant) -> bool {
        let Some(repaint) = self.repaint.get() else {
            return false;
        };
        if self
            .refresh
            .as_ref()
            .is_none_or(|(waiting, _)| waiting != key)
        {
            self.refresh = Some((key.clone(), now + REFRESH_QUIET_PERIOD));
        }
        let (_, deadline) = self.refresh.as_ref().expect("waiting refresh");
        let remaining = deadline.saturating_duration_since(now);
        if remaining.is_zero() {
            return false;
        }
        repaint.request_repaint_after(remaining);
        true
    }
}

#[cfg(test)]
mod clipping_tests;
#[cfg(all(test, target_os = "macos"))]
use crate::cache_observation as observation;
#[cfg(test)]
mod recipe_tests;
#[cfg(test)]
mod renderer_tests;
#[cfg(test)]
mod selected_tests;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod source_cache_tests;
#[cfg(test)]
mod style_tests;
#[cfg(all(test, target_os = "macos"))]
mod switch_observation;
#[cfg(test)]
mod tests;
