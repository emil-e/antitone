use super::*;
#[cfg(test)]
use crate::gpu::submission::Queue;
use crate::photographic::parameters::ProcessingParameters;
use crate::rendering::preview::PhotographRequest;
use crate::rendering::preview::{CameraCalculation, DisplayTexture, PreviewRenderer};
pub(super) use crate::source::FileKey;
use crate::source::SourceKey as NativeKey;
use crate::thumbnails::{
    ImageKey, Outcome, Processed, Product, Services, SourceKey, Version, Worker, disk,
};
#[cfg(test)]
use crate::thumbnails::{Job, Stopped, Submission, lru::Cache, shared_bytes};
const REFRESH_QUIET_PERIOD: Duration = Duration::from_millis(150);

mod embedded;
mod work;
#[cfg(test)]
mod worker_tests;
#[cfg(test)]
mod workflow_tests;
pub(super) use crate::scan::CameraPixels as Proxy;

impl SourceKey {
    fn for_document(source: &Source, file: FileKey, document: &Document) -> Self {
        let mode = crate::photo_acquisition::development_request(&document.project.input).mode;
        let development = crate::development_metadata::Capture::for_source(
            source,
            file.path(),
            mode,
            &document.development_metadata,
        );
        Self {
            id: source.id,
            file,
            development,
        }
    }
}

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

pub(super) struct SelectedPreview {
    key: SourceKey,
    area: Rect,
    pub(super) proxy: crate::rendering::preview::GpuProxy,
}

impl SelectedPreview {
    pub(super) fn area(&self) -> Rect {
        self.area
    }

    pub(super) fn current_source(&self, document: &Document, source: Option<SourceId>) -> bool {
        source == Some(self.key.id)
            && document
                .project
                .source(self.key.id)
                .ok()
                .zip(document.source_path(self.key.id).ok())
                .is_some_and(|(source, path)| {
                    SourceKey::for_document(source, document.file_key(&path), document) == self.key
                })
    }
}

/// Filmstrip inputs captured by its caller for the current presentation.
#[derive(Default)]
pub(super) struct Preview {
    pub compositions: Vec<(SourceId, Composition)>,
    pub sources: Vec<(SourceId, Result<ProcessingParameters, String>)>,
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

pub(super) struct Thumbnails {
    pub(super) processed: Processed,
    work: work::ThumbnailWork,
    composing: Vec<ResidentCalculation>,
    pub(super) sources: Arc<crate::source::SourceCache>,
    selected_key: Option<NativeKey>,
    visible_keys: Vec<NativeKey>,
    budgets: memory::CacheBudgets,
    refresh: Option<(ImageKey, std::time::Instant)>,
    repaint: Arc<std::sync::OnceLock<egui::Context>>,
    embedded: embedded::EmbeddedPreviews,
    backend: Option<Arc<dyn crate::source::SourceProvider>>,
    #[cfg(test)]
    test_evaluation: Option<crate::evaluation::Context>,
    visible: Vec<SourceId>,
    preview: Preview,
}

impl Default for Thumbnails {
    fn default() -> Self {
        #[cfg(not(test))]
        let limits = cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 0,
        };
        #[cfg(test)]
        let limits = cache_limits::Hardware::current(None).defaults();
        let budgets = memory::CacheBudgets::new(limits, memory::Pressure::Normal);
        Self {
            processed: Processed::new(budgets.images),
            work: Default::default(),
            composing: Vec::new(),
            sources: Arc::new(crate::source::SourceCache::new(budgets.sources as u64)),
            selected_key: None,
            visible_keys: Vec::new(),
            budgets,
            refresh: None,
            repaint: Arc::default(),
            embedded: Default::default(),
            backend: None,
            #[cfg(test)]
            test_evaluation: None,
            visible: Vec::new(),
            preview: Preview::default(),
        }
    }
}

impl Thumbnails {
    #[cfg(test)]
    pub(super) fn visible_order(&self) -> &[SourceId] {
        &self.visible
    }

    #[cfg(test)]
    pub(super) fn preview(&self) -> &Preview {
        &self.preview
    }

    pub(super) fn selected_preview(
        &mut self,
        document: &Document,
        id: SourceId,
    ) -> Result<Option<SelectedPreview>, Error> {
        let started = std::time::Instant::now();
        let source = document.project.source(id)?;
        let key = SourceKey::for_document(
            source,
            document.file_key(&document.source_path(id)?),
            document,
        );
        let Some(native_key) = key.store_key_at(&document.source_path(id)?) else {
            return Ok(None);
        };
        if let Some(crop) = source.crop {
            crop.region(key.development.resolved()?.layout.active_area.into())?;
        }
        let Some(proxy) = self.sources.get_proxy(&native_key) else {
            return Ok(None);
        };
        if !document.project.input.is_negative() && document.reference_exposure(source).is_none() {
            return Ok(None);
        }
        let Some(gpu) = &self.processed.gpu else {
            return Ok(None);
        };
        let area = key.development.resolved()?.layout.active_area;
        // Selected and filmstrip outputs have independent mutable processing state.
        let preview = SelectedPreview {
            key: key.clone(),
            area: area.into(),
            proxy: gpu.camera_proxy(&proxy, area)?,
        };
        if !preview.current_source(document, Some(id)) {
            return Ok(None);
        }
        self.selected_key = Some(native_key.clone());
        self.protect_cpu();
        let _ = self.sources.get_proxy(&native_key);
        let bytes = preview.proxy.byte_len();
        let [width, height] = proxy.dimensions();
        log::debug!(
            source_id = id.0,
            cache = "memory",
            width,
            height,
            gpu_pixel_bytes = bytes,
            preparation_ms = started.elapsed().as_secs_f64() * 1000.;
            "selected_preview"
        );
        Ok(Some(preview))
    }

    #[cfg(test)]
    pub fn seed(
        &mut self,
        development: &crate::source::Development,
        file: FileKey,
        proxy: Arc<Proxy>,
    ) {
        let path = file.path().to_path_buf();
        let key = crate::source::SourceKey::for_load(&path, file, development);
        self.seed_proxy(key, proxy);
    }

    pub(super) fn seed_proxy(&mut self, key: NativeKey, proxy: Arc<Proxy>) {
        self.selected_key = Some(key.clone());
        self.protect_cpu();
        // Readmit a live candidate/selected native by-product after the accepted budget is bound.
        let _ = self.sources.get(&key);
        if let Err(error) = self.sources.publish_proxy(key, proxy) {
            log::warn!(error = error.to_string().as_str(); "selected_proxy_admission_rejected");
        }
    }

    pub(super) fn release_selected(&mut self) {
        self.selected_key = None;
        self.protect_cpu();
    }

    pub(super) fn clear_visible(&mut self) {
        self.visible.clear();
        self.composing.clear();
        self.embedded.request_visible(&[]);
        self.protect_visible(&[]);
    }

    fn protect_visible(&mut self, wanted: &[ImageKey]) {
        self.visible_keys = wanted
            .iter()
            .filter_map(|key| key.source.store_key())
            .collect();
        self.protect_cpu();
        self.processed.protect_images(wanted.to_vec());
    }

    fn protect_cpu(&self) {
        let mut keys = self.visible_keys.clone();
        keys.extend(self.selected_key.clone());
        self.sources.protect_proxies(keys);
    }

    pub(super) fn for_sources(sources: Arc<crate::source::SourceCache>) -> Self {
        Self {
            sources,
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn with_sources(mut self, sources: Arc<crate::source::SourceCache>) -> Self {
        sources.set_budget(self.budgets.sources as u64);
        self.sources = sources;
        self
    }

    pub(super) fn for_document(&self, sources: Arc<crate::source::SourceCache>) -> Self {
        let mut next = Self {
            sources,
            processed: self.processed.for_document(self.budgets.images),
            backend: self.backend.clone(),
            #[cfg(test)]
            test_evaluation: self.test_evaluation.clone(),
            repaint: self.repaint.clone(),
            embedded: self.embedded.for_document(),
            ..Self::default()
        };
        next.budgets = self.budgets;
        next
    }

    pub(super) fn source_provider(&self) -> Option<Arc<dyn crate::source::SourceProvider>> {
        self.backend
            .as_ref()
            .map(|backend| self.sources.provider(backend.clone()))
    }

    #[cfg(test)]
    pub(super) fn default_limits(&self) -> cache_limits::CacheLimits {
        cache_limits::Hardware::current(
            self.test_evaluation
                .as_ref()
                .map(|evaluation| evaluation.device()),
        )
        .defaults()
    }

    #[cfg(test)]
    pub(super) fn set_limits(&mut self, limits: cache_limits::CacheLimits) {
        self.apply_test_budgets(memory::CacheBudgets::new(limits, memory::Pressure::Normal));
    }

    #[cfg(test)]
    fn apply_test_budgets(&mut self, budgets: memory::CacheBudgets) {
        let sources = self.sources.clone();
        let evaluation = self.test_evaluation.clone();
        memory::apply_budgets(budgets, &sources, self, evaluation.as_ref());
    }

    pub(super) fn apply_budgets(&mut self, budgets: memory::CacheBudgets) -> usize {
        if budgets.pressure == memory::Pressure::Critical
            && self.budgets.pressure != memory::Pressure::Critical
        {
            self.processed.cancel();
            self.embedded.cancel();
        }
        self.budgets = budgets;
        self.embedded.set_budget(budgets.images.min(16 << 20));
        let embedded = self.embedded.byte_len();
        let processed = self
            .processed
            .set_budget(budgets.images.saturating_sub(embedded));
        embedded.saturating_add(processed)
    }

    pub fn new(renderer: Arc<PreviewRenderer>, developments: source_loading::SourceLoader) -> Self {
        Self::with_gpu(
            renderer,
            disk::DiskCache::default_location(),
            developments.provider(None),
        )
    }

    #[cfg(test)]
    pub(super) fn without_disk_for_source(services: &super::source::Services) -> Self {
        let mut state = Self::with_gpu(services.display.clone(), None, services.provider(None));
        state.test_evaluation = Some(services.evaluation.clone());
        state.set_limits(state.default_limits());
        state
    }

    #[cfg(test)]
    fn with_disk(
        device: wgpu::Device,
        queue: crate::gpu::submission::Queue,
        renderers: Arc<crate::editor::display::DisplayFixture>,
        disk: Option<disk::DiskCache>,
    ) -> Self {
        Self::with_developments(
            device,
            queue,
            renderers,
            disk,
            source_loading::SourceLoader::new(),
        )
    }

    #[cfg(test)]
    fn with_developments(
        device: wgpu::Device,
        queue: Queue,
        renderers: Arc<crate::editor::display::DisplayFixture>,
        disk: Option<disk::DiskCache>,
        developments: source_loading::SourceLoader,
    ) -> Self {
        Self::with_provider(
            &device,
            &queue,
            &renderers,
            disk,
            developments.provider(None),
        )
    }

    #[cfg(test)]
    fn with_provider(
        device: &wgpu::Device,
        queue: &Queue,
        display: &super::display::DisplayFixture,
        disk: Option<disk::DiskCache>,
        provider: Arc<dyn source_loading::SourceProvider>,
    ) -> Self {
        let mut state = Self::with_gpu(thumbnail_renderer(device, queue, display), disk, provider);
        state.test_evaluation = Some(display.evaluation().clone());
        state.set_limits(state.default_limits());
        state
    }

    fn with_gpu(
        gpu: Arc<PreviewRenderer>,
        disk: Option<disk::DiskCache>,
        backend: Arc<dyn source_loading::SourceProvider>,
    ) -> Self {
        let mut state = Self::default();
        state.processed.gpu = Some(gpu.clone());
        state.embedded = embedded::EmbeddedPreviews::new();
        state.backend = Some(backend);
        state.processed.services = Some(Services::Production(Worker::new(gpu, disk)));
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
                            SourceKey::for_document(
                                source,
                                document.file_key(
                                    &document.source_path(source.id).expect("thumbnail locator"),
                                ),
                                document,
                            ) == key.source
                        })
            })
            .count()
    }

    fn complete(&mut self, outcome: Outcome, document: &Document) -> bool {
        let source_current = document
            .project
            .source(outcome.key.source.id)
            .ok()
            .is_some_and(|source| {
                SourceKey::for_document(
                    source,
                    document.file_key(&document.source_path(source.id).expect("thumbnail locator")),
                    document,
                ) == outcome.key.source
            });
        self.processed
            .complete(outcome, source_current, |key| key.current_recipe(document))
    }
}

impl Editor {
    fn thumbnail_key(&self, source: &Source, path: &std::path::Path) -> ImageKey {
        let development = self
            .document
            .development_for(source, self.input().interpretation());
        let version = if development.resolved().is_ok() {
            match self.thumbnail_recipe(source.id) {
                Ok(None) => Version::Camera,
                Ok(Some(recipe)) => Version::Graded(recipe),
                Err(reason) => Version::Unavailable(reason),
            }
        } else {
            // Acquire the camera proxy before binding edits to a raster.
            Version::Camera
        };
        ImageKey {
            source: SourceKey {
                id: source.id,
                file: self.document.file_key(path),
                development,
            },
            version,
            target: self.preview_target(),
        }
    }

    fn thumbnail_composition(
        &self,
        source: &Source,
        area: crate::geometry::SourceRegion,
    ) -> Result<Composition, Error> {
        if let Some((_, composition)) = self
            .document
            .thumbnails
            .preview
            .compositions
            .iter()
            .find(|(id, _)| *id == source.id)
        {
            return Ok(*composition);
        }
        self.source_composition(source, area)
    }

    fn thumbnail_recipe(
        &self,
        id: SourceId,
    ) -> Result<Option<Arc<crate::image_recipe::ImageRecipe>>, String> {
        if self.thumbnail_uses_inspection(id) {
            Ok(None)
        } else {
            let source = self
                .document
                .project
                .source(id)
                .map_err(|error| error.to_string())?;
            self.thumbnail_request(source)
                .map(|request| request.recipe().cloned())
        }
    }

    fn thumbnail_uses_inspection(&self, id: SourceId) -> bool {
        !self.input().ready()
            || self
                .document
                .thumbnails
                .preview
                .sources
                .iter()
                .any(|(source, _)| *source == id)
    }

    fn thumbnail_request(&self, source: &Source) -> Result<PhotographRequest, String> {
        if self.thumbnail_uses_inspection(source.id) {
            return self.thumbnail_inspection(source);
        }
        self.positive_recipe_for_source(self.input(), source, self.photo_settings())
            .map(|recipe| PhotographRequest::Recipe(Arc::new(recipe)))
            .map_err(|error| error.to_string())
    }

    fn thumbnail_inspection(&self, source: &Source) -> Result<PhotographRequest, String> {
        if let Some((_, parameters)) = self
            .document
            .thumbnails
            .preview
            .sources
            .iter()
            .find(|(id, _)| *id == source.id)
        {
            return parameters
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|parameters| {
                    PhotographRequest::inspection(*parameters).map_err(|error| error.to_string())
                });
        }
        self.source_parameters_for(source, self.source_exposure)
            .and_then(PhotographRequest::inspection)
            .map_err(|error| error.to_string())
    }
}

pub(super) mod card;

/// Supplies thumbnails to roll views and reports their ordered visible demand
/// to the document's single preview scheduler.
#[derive(Default)]
pub(super) struct ThumbnailProvider {
    wanted: Vec<ImageKey>,
    camera_previews_wanted: Vec<(usize, ImageKey, PathBuf)>,
    awaiting_correction: bool,
    composing: Vec<ResidentCalculation>,
}

/// A resident card can be drawn in more than one roll view. Only visible requests
/// keep their suspended graph, and both the pixels and the edits must still match.
struct ResidentCalculation {
    image: Arc<CameraCalculation>,
    request: PhotographRequest,
    graph: futures_util::future::Shared<
        futures_util::future::LocalBoxFuture<'static, Result<crate::evaluation::Value, Error>>,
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

enum ThumbnailPixels {
    Finished(Arc<DisplayTexture>),
    Camera {
        image: Arc<CameraCalculation>,
        root: crate::evaluation::Value,
    },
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
        let paint = match self.pixels {
            ThumbnailPixels::Finished(texture) => {
                let presentation = self.presentation.as_ref().map_err(ToString::to_string)?;
                ImagePaint::finished_texture(presentation, &texture, mapping)
            }
            ThumbnailPixels::Camera { image, root } => {
                let presentation = self.presentation.as_ref().map_err(ToString::to_string)?;
                ImagePaint::camera_calculation(presentation, image, root, mapping)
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

impl ThumbnailProvider {
    pub(super) fn begin(editor: &mut Editor, preview: Preview, context: &egui::Context) -> Self {
        let thumbnails = &mut editor.document.thumbnails;
        thumbnails.preview = preview;
        thumbnails.repaint.get_or_init(|| context.clone());
        editor.apply_cache_budgets();
        if editor.document.visit.canvas.ready.is_none()
            && editor.document.visit.pending_preview.is_none()
        {
            editor.document.thumbnails.release_selected();
        }
        Self::default()
    }

    fn resident(
        &mut self,
        thumbnails: &Thumbnails,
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
        let mut graph = thumbnails
            .composing
            .iter()
            .find(|pending| Arc::ptr_eq(&pending.image, image) && pending.request == request)
            .map(|pending| Either::Left(pending.graph.clone()))
            .unwrap_or_else(|| {
                let image = image.clone();
                let request = request.clone();
                Either::Right(
                    async move { image.capture_calculation(&request).await }.boxed_local(),
                )
            });
        let wake = Waker::from(Arc::new(Repaint(thumbnails.repaint.clone())));
        match std::pin::Pin::new(&mut graph).poll(&mut Context::from_waker(&wake)) {
            Poll::Ready(result) => Ok(Some(ThumbnailPixels::Camera {
                image: image.clone(),
                root: result.map_err(|error| error.to_string())?,
            })),
            Poll::Pending => {
                self.composing.push(ResidentCalculation {
                    image: image.clone(),
                    request,
                    graph: match graph {
                        Either::Left(shared) => shared,
                        Either::Right(started) => started.shared(),
                    },
                });
                Ok(None)
            }
        }
    }

    pub(super) fn lookup<'a>(
        &mut self,
        editor: &'a Editor,
        source: &Source,
        path: &std::path::Path,
    ) -> CardImage<'a> {
        let key = editor.thumbnail_key(source, path);
        let thumbnails = &editor.document.thumbnails;
        let composition = key.source.development.resolved().and_then(|development| {
            editor.thumbnail_composition(source, development.layout.active_area.into())
        });
        let camera_preview = thumbnails
            .embedded
            .get(&key.source)
            .zip(composition.as_ref().ok())
            .map(|(texture, composition)| CameraPreviewDraw::new(texture, *composition));
        let processed = thumbnails.processed.image(&key);
        let thumbnail = processed.and_then(|result| {
            let result = (|| {
                let thumbnail = result?;
                let pixels = match &*thumbnail.product {
                    Product::Graded(frame) => ThumbnailPixels::Finished(frame.texture().clone()),
                    Product::Camera(image) => {
                        let correction = editor.correction();
                        let request = if thumbnail.current {
                            editor.thumbnail_request(source)?
                        } else {
                            editor.thumbnail_inspection(source)?
                        };
                        if correction.pending() {
                            self.awaiting_correction = true;
                            return Ok(None);
                        }
                        let correction = if correction.error().is_none() {
                            correction.map().cloned()
                        } else {
                            None
                        };
                        let request = request.with_inspection_correction(correction);
                        let Some(pixels) = self.resident(thumbnails, image, request)? else {
                            return Ok(None);
                        };
                        pixels
                    }
                };
                Ok(Some(ThumbnailDraw {
                    pixels,
                    composition: composition.map_err(|error| error.to_string())?,
                    presentation: &editor.presentation,
                }))
            })();
            result.transpose()
        });
        if thumbnail.is_none() {
            self.camera_previews_wanted
                .push((self.wanted.len(), key.clone(), path.to_owned()));
        }
        self.wanted.push(key);
        CardImage {
            thumbnail,
            camera_preview,
        }
    }

    pub(super) fn prioritize(&mut self, photo: SourceId) {
        if let Some(index) = self.wanted.iter().position(|key| key.source.id == photo) {
            self.wanted[..=index].rotate_right(1);
        }
    }

    pub(super) fn append(&mut self, lower_priority: Self) {
        if self.wanted.is_empty() {
            self.wanted = lower_priority.wanted;
        } else if !lower_priority.wanted.is_empty() {
            let mut seen: std::collections::HashSet<_> =
                self.wanted.iter().map(|key| key.source.id).collect();
            self.wanted.extend(
                lower_priority
                    .wanted
                    .into_iter()
                    .filter(|key| seen.insert(key.source.id)),
            );
        }
        self.camera_previews_wanted
            .extend(lower_priority.camera_previews_wanted);
        let mut seen_previews = std::collections::HashSet::new();
        self.camera_previews_wanted
            .retain(|(_, key, _)| seen_previews.insert(key.source.id));
        self.awaiting_correction |= lower_priority.awaiting_correction;
        self.composing.extend(lower_priority.composing);
    }

    pub(super) fn publish_demand(
        self,
        editor: &mut Editor,
        context: &egui::Context,
        cx: &UiContext<'_, Editor>,
    ) {
        let Self {
            wanted,
            camera_previews_wanted,
            awaiting_correction,
            composing,
        } = self;
        editor.document.thumbnails.composing = composing;
        editor.document.thumbnails.processed.touch_visible(&wanted);
        if awaiting_correction {
            editor.document.correction.observe(cx);
        }

        let thumbnails = &mut editor.document.thumbnails;
        thumbnails.repaint.get_or_init(|| context.clone());
        thumbnails.visible = wanted.iter().map(|key| key.source.id).collect();
        thumbnails.embedded.request_visible(&camera_previews_wanted);
        editor.schedule_with_visible_keys(cx, std::time::Instant::now(), false, wanted);
        start_next_embedded_preview(editor, context, cx);
        if editor.document.thumbnails.processed.has_pending()
            || editor.document.thumbnails.embedded.pending()
        {
            context.request_repaint_after(Duration::from_millis(50));
        }
    }
}

fn start_next_embedded_preview(
    editor: &mut Editor,
    context: &egui::Context,
    cx: &UiContext<'_, Editor>,
) {
    let document = &mut editor.document;
    if document.thumbnails.budgets.pressure == memory::Pressure::Critical {
        document.thumbnails.embedded.cancel();
        return;
    }

    let sources = document.thumbnails.source_provider();
    let presentation = context.clone();
    document.thumbnails.embedded.start(
        &document.state,
        sources,
        &document.initialization,
        context,
        cx,
        move |cx, finished| {
            cx.update(|editor| {
                let document = &mut editor.document;
                if document
                    .thumbnails
                    .embedded
                    .complete(finished, &document.state, &presentation)
                {
                    editor.apply_cache_budgets();
                    start_next_embedded_preview(editor, &presentation, &cx);
                }
            });
        },
    );
}

impl Editor {
    fn request_thumbnail(
        &mut self,
        key: ImageKey,
        render: bool,
        priority: source_loading::Priority,
        cx: &UiContext<'_, Self>,
    ) {
        let locator = self
            .document
            .source_path(key.source.id)
            .expect("thumbnail locator");
        let sources = self.document.thumbnails.source_provider();
        let processed = &mut self.document.thumbnails.processed;
        let Some((request, task)) = processed.request(key, locator, render, priority, sources)
        else {
            return;
        };
        let completion = task.id.clone();
        let fallback = task.key.clone();
        let Some(continuation) = cx.spawn(move |cx| async move {
            let result = request.await;
            cx.update(|editor| {
                let Some(pending) = editor.document.thumbnails.work.take(&completion) else {
                    return;
                };
                editor.document.state.capture_initialization(&editor.document.initialization);
                let rendered = match result {
                    Ok(mut outcome) => {
                        if let Some(proxy) = outcome.proxy.take()
                            && let Some(key) = outcome.key.source.store_key()
                            && let Err(error) = editor.document.cache.publish_proxy(key, proxy)
                        {
                            log::warn!(error = error.to_string().as_str(); "thumbnail_proxy_publication_failed");
                        }
                        let current = editor.document.effective_document();
                        editor.document.thumbnails.complete(outcome, &current)
                    }
                    Err(_) => {
                        editor.document.thumbnails.processed.stopped(completion, fallback);
                        false
                    }
                };
                drop(pending);
                editor.apply_cache_budgets();
                editor.schedule_thumbnail(&cx, std::time::Instant::now(), rendered);
            });
        }) else {
            processed.stopped(task.id, task.key);
            return;
        };
        self.document.thumbnails.work.track(task, continuation);
    }

    pub(super) fn advance_thumbnail_demand(&mut self, cx: &UiContext<'_, Self>) {
        self.schedule_thumbnail(cx, std::time::Instant::now(), false);
        if let Some(context) = self.document.thumbnails.repaint.get().cloned() {
            start_next_embedded_preview(self, &context, cx);
        }
    }

    fn schedule_thumbnail(
        &mut self,
        cx: &UiContext<'_, Self>,
        now: std::time::Instant,
        continuing: bool,
    ) {
        let mut protected = Vec::new();
        for id in &self.document.thumbnails.visible {
            if let Ok(source) = self.document.state.project.source(*id)
                && let Ok(path) = self.document.source_path(*id)
            {
                protected.push(self.thumbnail_key(source, &path));
            }
        }
        self.schedule_with_visible_keys(cx, now, continuing, protected);
    }

    fn schedule_with_visible_keys(
        &mut self,
        cx: &UiContext<'_, Self>,
        now: std::time::Instant,
        continuing: bool,
        protected: Vec<ImageKey>,
    ) {
        let visible = self.document.thumbnails.visible.clone();
        let pressure = self.document.thumbnails.budgets.pressure;
        let eager = pressure == memory::Pressure::Normal;
        if let Some(key) = self.document.thumbnails.processed.pending_key() {
            let visible = visible.contains(&key.source.id);
            let current = if visible {
                protected.contains(key)
            } else {
                self.document
                    .project
                    .source(key.source.id)
                    .ok()
                    .zip(self.document.source_path(key.source.id).ok())
                    .map(|(source, path)| self.thumbnail_key(source, &path))
                    .as_ref()
                    == Some(key)
            };
            self.document
                .thumbnails
                .processed
                .reconcile(current, visible, eager, &protected);
        }
        self.document.thumbnails.protect_visible(&protected);
        self.apply_cache_budgets();
        let processed = &mut self.document.thumbnails.processed;
        if processed.mark_unavailable(&protected)
            || pressure == memory::Pressure::Critical
            || processed.has_pending()
        {
            return;
        }
        let project = self.document.state.project.clone();
        let eager_ids = project
            .source_ids()
            .filter(|id| eager && !visible.contains(id));
        let candidates = protected
            .into_iter()
            .map(|key| (key.source.id, Some(key)))
            .chain(eager_ids.map(|id| (id, None)));
        for (id, visible_key) in candidates {
            let visible = visible_key.is_some();
            let key = visible_key.unwrap_or_else(|| {
                let source = self
                    .document
                    .project
                    .source(id)
                    .expect("thumbnail demand source");
                let path = self
                    .document
                    .source_path(id)
                    .expect("thumbnail demand locator");
                self.thumbnail_key(source, &path)
            });
            let thumbnails = &mut self.document.thumbnails;
            let render = match thumbnails.processed.demand(&key, visible) {
                crate::thumbnails::Demand::Skip => continue,
                crate::thumbnails::Demand::Request { render } => render,
            };
            // Keep the accepted card while edits settle. Once the first replacement
            // publishes, completion drains the rest without a delay per card.
            if !continuing
                && render
                && thumbnails
                    .processed
                    .previous_product(&key)
                    .is_some_and(|(_, product)| product.positive().is_some())
                && thumbnails.defer_refresh(&key, now)
            {
                return;
            }
            thumbnails.refresh = None;
            self.request_thumbnail(
                key,
                render,
                if visible {
                    source_loading::Priority::Visible
                } else {
                    source_loading::Priority::Eager
                },
                cx,
            );
            return;
        }
        self.document.thumbnails.refresh = None;
    }
}

impl Thumbnails {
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
