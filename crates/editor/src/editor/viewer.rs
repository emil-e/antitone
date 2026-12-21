//! A viewer follows browsing. Replacing the visit retires its acquisition,
//! display work and photo-specific editing lifetime together.
use super::{
    Document, NativePhoto, Source, SourceId,
    canvas::preview::{Drawable, Output, PhotoPreview, Pixels},
    editing::session::Reader,
    source,
};
use crate::{
    Error,
    application::Executor,
    canvas::Canvas,
    crop::Crop,
    geometry::{Composition, Orientation},
    image_recipe::ImageRecipe,
    raw::Rect,
    rendering::preview::{GpuProxy, PhotographRequest},
    scan::CameraPixels,
    source::{SourceKey, SourceProvider},
    viewport::{CanvasLayout, ImageView, Viewport},
};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::Arc,
};

#[cfg(test)]
mod tests;

pub(super) struct Viewer(Rc<State>);

#[derive(Clone)]
pub(super) struct Handle(Weak<State>);

struct State {
    reader: Reader,
    visit: RefCell<Visit>,
}

#[derive(Default)]
struct Visit {
    id: Option<SourceId>,
    lifetime: Arc<()>,
    source: source::State,
    viewport: Viewport,
    preview: PhotoPreview,
}

/// Effective framing and the native source, if it has arrived, for one selection.
pub(super) struct SelectedPhoto {
    pub id: SourceId,
    pub effective_crop: Option<Crop>,
    pub orientation: Orientation,
    pub loaded: Option<SourceKey>,
}

impl SelectedPhoto {
    pub(super) fn area(&self, document: &Document) -> Option<Rect> {
        let area = match &self.loaded {
            Some(key) => key.development().layout.active_area,
            None => document.known_development(self.id).ok()?.layout.active_area,
        }
        .into();
        Composition::with_crop(
            area,
            document.project.input.scan_orientation(),
            self.orientation,
            self.effective_crop,
        )
        .ok()?;
        Some(area)
    }
}

pub(super) fn source_composition(
    document: &Document,
    selected: Option<&SelectedPhoto>,
    source: &Source,
    area: Rect,
) -> Result<Composition, Error> {
    let (orientation, crop) = match selected.filter(|photo| photo.id == source.id) {
        Some(photo) => (photo.orientation, photo.effective_crop),
        None => (document.photo_orientation_for(source), source.crop),
    };
    Composition::with_crop(
        area,
        document.project.input.scan_orientation(),
        orientation,
        crop,
    )
}

impl Viewer {
    pub(super) fn new(reader: Reader, preview: PhotoPreview) -> Self {
        Self(Rc::new(State {
            reader,
            visit: RefCell::new(Visit {
                preview,
                ..Visit::default()
            }),
        }))
    }

    pub(super) fn handle(&self) -> Handle {
        Handle(Rc::downgrade(&self.0))
    }

    pub(super) fn id(&self) -> Option<SourceId> {
        self.0.visit.borrow().id
    }

    pub(super) fn lifetime(&self) -> std::sync::Weak<()> {
        Arc::downgrade(&self.0.visit.borrow().lifetime)
    }

    pub(super) fn reset(&mut self, id: Option<SourceId>) {
        let preview = self.fresh_preview();
        self.0.visit.replace(Visit {
            id,
            preview,
            ..Visit::default()
        });
    }

    /// The caller can supply a matching provisional upload on arrival, or
    /// retain camera samples when the viewer has to prepare its own.
    pub(super) fn select<'scope>(
        &mut self,
        id: SourceId,
        provider: Option<Arc<dyn SourceProvider>>,
        executor: &Executor<'scope>,
        arrived: impl FnOnce(Result<&NativePhoto, String>) -> Option<GpuProxy> + 'scope,
        sampled: impl FnOnce(SourceKey, Arc<CameraPixels>) + 'scope,
    ) -> Result<(), Error> {
        self.reset(Some(id));
        let document = self.0.reader.accepted()?;
        let handle = self.handle();
        let visit = self.lifetime();
        let worker = executor.clone();
        let source = source::State::start(&document, id, provider, executor, move |result| {
            let (photo, cached) = match result {
                Ok(pair) => pair,
                Err(error) => {
                    arrived(Err(error));
                    return;
                }
            };
            let upload = arrived(Ok(photo));
            // The arrival callback may itself have selected another photograph.
            let Some(viewer) = handle.0.upgrade() else {
                return;
            };
            let mut current = viewer.visit.borrow_mut();
            if !visit.ptr_eq(&Arc::downgrade(&current.lifetime)) {
                return;
            }
            if let Some(upload) = upload {
                current.preview.set_proxy(upload);
            } else {
                let key = photo.key.clone();
                current.preview.prepare_proxy(
                    photo.developed.clone(),
                    cached,
                    &worker,
                    move |pixels| sampled(key, pixels),
                );
            }
        })?;
        self.0.visit.borrow_mut().source = source;
        Ok(())
    }

    pub(super) fn loaded(&self) -> Option<NativePhoto> {
        self.0.visit.borrow().source.loaded().cloned()
    }

    pub(super) fn loading(&self) -> bool {
        self.0.visit.borrow().source.pending()
    }

    pub(super) fn matches_source(&self) -> bool {
        let visit = self.0.visit.borrow();
        visit.id.is_some_and(|id| {
            self.0
                .reader
                .accepted()
                .is_ok_and(|doc| visit.source.matches(&doc, id))
        })
    }

    pub(super) fn photograph(&self) -> Result<ImageRecipe, Error> {
        self.0.photograph()
    }

    /// Registered geometry can be usable before the native pixels arrive.
    pub(super) fn composition(&self) -> Option<Composition> {
        let area = self.native_area().or_else(|| {
            let document = self.0.reader.accepted().ok()?;
            let development = document.known_development(self.id()?).ok()?;
            Some(development.layout.active_area.into())
        })?;
        self.framing(area).ok()
    }

    pub(super) fn area(&self) -> Option<Rect> {
        self.composition().map(|composition| composition.area())
    }

    pub(super) fn native_area(&self) -> Option<Rect> {
        self.0.visit.borrow().source.loaded().map(NativePhoto::area)
    }

    pub(super) fn framing(&self, area: Rect) -> Result<Composition, Error> {
        let project = self.0.reader.effective()?;
        let photo = self.id().map(|id| project.source(id)).transpose()?;
        let document = self.0.reader.accepted()?;
        Composition::with_crop(
            area,
            project.input.scan_orientation(),
            photo
                .map(|source| document.photo_orientation_for(source))
                .unwrap_or_default(),
            photo.and_then(|source| source.crop),
        )
    }

    pub(super) fn viewport(&self) -> Viewport {
        self.0.visit.borrow().viewport
    }

    pub(super) fn set_viewport(&self, viewport: Viewport) {
        self.0.visit.borrow_mut().viewport = viewport;
    }

    pub(super) fn fit(&self) {
        self.0.visit.borrow_mut().viewport.fit();
    }

    pub(super) fn navigate(
        &self,
        canvas: &mut Canvas<'_>,
        composition: Composition,
    ) -> CanvasLayout {
        let mut viewport = self.viewport();
        let layout = canvas.layout(&mut viewport, composition);
        let layout = canvas.navigate(&mut viewport, layout).0;
        self.set_viewport(viewport);
        layout
    }

    pub(super) fn image(
        &self,
        context: &egui::Context,
        view: ImageView,
        cached: Option<&GpuProxy>,
        capture: PhotographRequest,
        output: Output<'_, '_>,
    ) -> Result<Option<Drawable>, Error> {
        let mut visit = self.0.visit.borrow_mut();
        let Visit {
            source, preview, ..
        } = &mut *visit;
        let pixels = Pixels {
            native: source.loaded().map(|photo| &photo.developed),
            cached,
        };
        preview.image(context, view, pixels, capture, output)
    }

    pub(super) fn set_preview(&mut self, preview: PhotoPreview) {
        self.0.visit.borrow_mut().preview = preview;
    }

    pub(super) fn fresh_preview(&self) -> PhotoPreview {
        self.0.visit.borrow().preview.for_visit()
    }

    pub(super) fn clear(&self) {
        self.0.visit.borrow_mut().preview.clear();
    }

    pub(super) fn updating(&self, displayed: bool) -> bool {
        self.0.visit.borrow().preview.updating(displayed)
    }

    pub(super) fn failure(&self, displayed: bool) -> Option<Error> {
        self.0.visit.borrow().preview.failure(displayed).cloned()
    }

    pub(super) fn revision(&self) -> Option<u64> {
        self.0.visit.borrow().preview.revision()
    }
}

impl Handle {
    pub(super) fn area(&self) -> Option<Rect> {
        Viewer(self.0.upgrade()?).area()
    }

    pub(super) fn loaded(&self) -> Option<NativePhoto> {
        Viewer(self.0.upgrade()?).loaded()
    }

    pub(super) fn id(&self) -> Option<SourceId> {
        Viewer(self.0.upgrade()?).id()
    }

    pub(super) fn viewport(&self) -> Option<Viewport> {
        Some(Viewer(self.0.upgrade()?).viewport())
    }

    pub(super) fn set_viewport(&self, viewport: Viewport) {
        if let Some(state) = self.0.upgrade() {
            Viewer(state).set_viewport(viewport);
        }
    }

    pub(super) fn composition(&self, provisional: Option<Rect>) -> Option<Composition> {
        let viewer = Viewer(self.0.upgrade()?);
        viewer.framing(viewer.native_area().or(provisional)?).ok()
    }

    pub(super) fn selected(&self) -> Option<SelectedPhoto> {
        self.0.upgrade()?.selected()
    }

    pub(super) fn lifetime(&self) -> Option<std::sync::Weak<()>> {
        Some(Viewer(self.0.upgrade()?).lifetime())
    }

    pub(super) fn fit(&self) {
        if let Some(state) = self.0.upgrade() {
            Viewer(state).fit();
        }
    }

    pub(super) fn navigate(
        &self,
        canvas: &mut Canvas<'_>,
        composition: Composition,
    ) -> Option<CanvasLayout> {
        Some(Viewer(self.0.upgrade()?).navigate(canvas, composition))
    }

    pub(super) fn image(
        &self,
        context: &egui::Context,
        view: ImageView,
        cached: Option<&GpuProxy>,
        capture: Result<PhotographRequest, Error>,
        output: Output<'_, '_>,
    ) -> Result<Option<Drawable>, Error> {
        let viewer = Viewer(self.0.upgrade().ok_or(Error::Cancelled)?);
        let capture = capture.inspect_err(|_| viewer.clear())?;
        viewer.image(context, view, cached, capture, output)
    }

    pub(super) fn updating(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|state| Viewer(state).updating(false))
    }

    pub(super) fn photograph(&self) -> Result<ImageRecipe, Error> {
        self.0.upgrade().ok_or(Error::Cancelled)?.photograph()
    }

    pub(super) fn inspection_input(
        &self,
        cache: Option<&crate::source::SourceCache>,
    ) -> Result<(crate::processing::InputSettings, crate::raw::SourcePreview), Error> {
        let state = self.0.upgrade().ok_or(Error::Cancelled)?;
        let input = state.reader.effective()?.input.clone();
        let visit = state.visit.borrow();
        let preview = if let Some(photo) = visit.source.loaded() {
            photo
                .developed
                .metadata()
                .source_preview(photo.developed.white_balance())
        } else if let Some(cache) = cache {
            let document = state.reader.accepted()?;
            visit
                .id
                .and_then(|id| document.project.source(id).ok())
                .or_else(|| document.project.sources.first())
                .and_then(|source| document.source_key(source.id).ok())
                .and_then(|key| cache.source_viewing(&key))
                .unwrap_or_default()
        } else {
            Default::default()
        };
        Ok((input, preview))
    }
}

impl State {
    fn selected(&self) -> Option<SelectedPhoto> {
        let visit = self.visit.borrow();
        let id = visit.id?;
        let document = self.reader.accepted().ok()?;
        let project = self.reader.effective().ok()?;
        let source = project.source(id).ok()?;
        Some(SelectedPhoto {
            id,
            effective_crop: source.crop,
            orientation: document.photo_orientation_for(source),
            loaded: visit.source.loaded().map(|ready| ready.key.clone()),
        })
    }

    fn photograph(&self) -> Result<ImageRecipe, Error> {
        let id = self
            .visit
            .borrow()
            .id
            .ok_or(Error::UnusableSample("no photographic source selected"))?;
        self.reader.photograph(id)
    }
}

#[cfg(test)]
impl Viewer {
    pub(super) fn viewport_mut(&self) -> std::cell::RefMut<'_, Viewport> {
        std::cell::RefMut::map(self.0.visit.borrow_mut(), |v| &mut v.viewport)
    }

    pub(super) fn preview(&self) -> std::cell::Ref<'_, PhotoPreview> {
        std::cell::Ref::map(self.0.visit.borrow(), |v| &v.preview)
    }

    pub(super) fn preview_mut(&self) -> std::cell::RefMut<'_, PhotoPreview> {
        std::cell::RefMut::map(self.0.visit.borrow_mut(), |v| &mut v.preview)
    }

    pub(super) fn acquisition(&self) -> std::cell::Ref<'_, source::State> {
        std::cell::Ref::map(self.0.visit.borrow(), |v| &v.source)
    }

    pub(super) fn acquisition_mut(&self) -> std::cell::RefMut<'_, source::State> {
        std::cell::RefMut::map(self.0.visit.borrow_mut(), |v| &mut v.source)
    }

    pub(super) fn set_id(&mut self, id: Option<SourceId>) {
        self.0.visit.borrow_mut().id = id;
    }

    pub(super) fn set_loaded(&mut self, ready: Option<NativePhoto>) {
        self.acquisition_mut().install(ready);
    }

    pub(super) fn loaded_mut(&mut self) -> Option<std::cell::RefMut<'_, NativePhoto>> {
        std::cell::RefMut::filter_map(self.acquisition_mut(), |source| source.loaded_mut()).ok()
    }

    pub(super) fn take_loaded(&mut self) -> Option<NativePhoto> {
        self.acquisition_mut().take_loaded()
    }
}
