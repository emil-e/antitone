//! Viewer owns roll selection and the current visit. A Viewer handle follows
//! navigation; a PhotoHandle expires on departure, even on a same-photo restart.
use super::{
    Document, Photo, PhotoId,
    canvas::preview::{PaintStage, PhotoPreview, Pixels, Preview},
    editing::session::{PhotoTarget, Reader, Writer},
    photo_scope::PhotoScope,
    source,
};
use crate::{
    Error,
    acquisition::Acquisition,
    application::Executor,
    canvas::Canvas,
    crop::Crop,
    geometry::{Composition, Orientation},
    image_recipe::ImageRecipe,
    raw::Rect,
    rendering::preview::{GpuCaptureProxy, PhotographRequest},
    source_recipe::{LoadedSource, SourceKey},
    viewport::{CanvasLayout, ImageView, Viewport},
};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
};

mod camera;
mod navigation;
mod selection;
pub(super) use navigation::Navigation;
pub(super) use selection::{Gesture, Selection};
mod paint;
pub(super) use paint::{SourceViewing, ViewingSettings};
#[cfg(test)]
mod standalone;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::Browser;

pub(super) struct PhotoView(Rc<State>);

#[derive(Clone, Default)]
pub(super) struct PhotoHandle(Weak<State>);

/// Only the owner can select a new view. Observers resolve it at the point of use.
pub(super) struct Viewer {
    selection: Selection,
    pub visit: PhotoScope,
    writer: Writer,
    measurements: super::measurement::Services,
    shared: Rc<Shared>,
    current: Rc<RefCell<PhotoHandle>>,
}

#[derive(Clone)]
pub(super) struct Handle(Weak<RefCell<PhotoHandle>>);

impl Handle {
    /// A reference tool starts with an empty surface on the viewer's display.
    pub(super) fn reference_view(&self) -> Option<(Option<Acquisition>, PhotoPreview)> {
        let state = self.current().0.upgrade()?;
        let captures = state.shared.acquisition.borrow().clone();
        let view = state.visit.borrow().preview.for_visit();
        Some((captures, view))
    }

    pub(super) fn current(&self) -> PhotoHandle {
        self.0
            .upgrade()
            .map(|slot| slot.borrow().clone())
            .unwrap_or_default()
    }
}

struct Shared {
    reader: Reader,
    correction: super::correction::Failures,
    acquisition: RefCell<Option<Acquisition>>,
    source: Cell<bool>,
    viewing: ViewingSettings,
}

struct State {
    shared: Rc<Shared>,
    visit: RefCell<Visit>,
}

#[derive(Default)]
struct Visit {
    // The edit target borrows this exact selection, not another visit to the same ID.
    id: Option<Rc<PhotoId>>,
    source: source::State,
    camera: camera::Camera,
    viewport: Viewport,
    preview: PhotoPreview,
}

impl Visit {
    fn id(&self) -> Option<PhotoId> {
        self.id.as_deref().copied()
    }
}

/// Effective framing and the native source, if it has arrived, for one selection.
pub(super) struct SelectedPhoto {
    pub id: PhotoId,
    pub effective_crop: Option<Crop>,
    pub orientation: Orientation,
    pub loaded: Option<SourceKey>,
}

impl SelectedPhoto {
    pub(super) fn area(&self, document: &Document) -> Option<Rect> {
        let area = match &self.loaded {
            Some(key) => crate::source_recipe::SourceRecipe::from_key(key).area(),
            None => document.uncorrected_source(self.id).ok()?.area(),
        };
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
    photo: &Photo,
    area: Rect,
) -> Result<Composition, Error> {
    let (orientation, crop) = match selected.filter(|active| active.id == photo.id) {
        Some(photo) => (photo.orientation, photo.effective_crop),
        None => (document.photo_orientation_for(photo), photo.crop),
    };
    Composition::with_crop(
        area,
        document.project.input.scan_orientation(),
        orientation,
        crop,
    )
}

impl Viewer {
    pub(super) fn new(
        writer: Writer,
        preview: PhotoPreview,
        acquisition: Option<Acquisition>,
        correction: super::correction::Failures,
        tools: &super::tool::ToolHost,
        measurements: super::measurement::Services,
    ) -> Self {
        let reader = writer.reader();
        let source = !reader
            .effective()
            .is_ok_and(|project| project.input.ready());
        let shared = Rc::new(Shared {
            reader,
            correction,
            acquisition: RefCell::new(acquisition),
            source: Cell::new(source),
            viewing: Default::default(),
        });
        let view = PhotoView::new(shared.clone(), None, preview);
        let current = Rc::new(RefCell::new(view.handle()));
        Self {
            selection: Selection::default(),
            visit: PhotoScope::new(tools, view, writer.clone(), measurements.clone()),
            writer,
            measurements,
            shared,
            current,
        }
    }

    pub(super) fn handle(&self) -> Handle {
        Handle(Rc::downgrade(&self.current))
    }

    pub(super) fn roll(&self) -> Option<Arc<Document>> {
        self.shared.reader.accepted().ok()
    }

    pub(super) fn selection(&self) -> &Selection {
        &self.selection
    }

    pub(super) fn view(&self) -> &PhotoView {
        self.visit.view()
    }

    fn replace_visit(&mut self) -> PhotoScope {
        let view = PhotoView::new(
            self.shared.clone(),
            self.selection.active(),
            self.view().fresh_preview(),
        );
        self.current.replace(view.handle());
        let next = PhotoScope::new(
            &self.visit.tools,
            view,
            self.writer.clone(),
            self.measurements.clone(),
        );
        std::mem::replace(&mut self.visit, next)
    }

    #[cfg(test)]
    pub(super) fn reset(&mut self, id: Option<PhotoId>) {
        if self.selection.active() != id {
            self.selection.only(id);
        }
        self.replace_visit();
    }

    pub(super) fn set_acquisition(&self, acquisition: Option<Acquisition>) {
        self.shared.acquisition.replace(acquisition);
    }
}

impl PhotoView {
    fn new(shared: Rc<Shared>, id: Option<PhotoId>, preview: PhotoPreview) -> Self {
        Self(Rc::new(State {
            shared,
            visit: RefCell::new(Visit {
                id: id.map(Rc::new),
                preview,
                ..Visit::default()
            }),
        }))
    }

    pub(super) fn handle(&self) -> PhotoHandle {
        PhotoHandle(Rc::downgrade(&self.0))
    }

    pub(super) fn id(&self) -> Option<PhotoId> {
        self.0.visit.borrow().id()
    }

    pub(super) fn edit_target(&self) -> PhotoTarget {
        self.0
            .visit
            .borrow()
            .id
            .as_ref()
            .map(PhotoTarget::new)
            .unwrap_or_default()
    }

    fn start<'scope>(
        &self,
        previous: &PhotoView,
        executor: &Executor<'scope>,
        arrived: impl FnOnce(&PhotoView, source::Completion<'_>) + 'scope,
    ) -> Result<(), Error> {
        let id = self.id().expect("acquisition requires an active photo");
        let document = self.0.shared.reader.accepted()?;
        let handle = self.handle();
        let worker = executor.clone();
        let acquisition = self.0.shared.acquisition.borrow().clone();
        let provider = acquisition.as_ref().map(|p| p.photos.captures.clone());
        let previous = previous.0.visit.borrow();
        let prior = (previous.id() == Some(id)).then_some(&previous.source);
        let source = source::State::start(
            prior,
            &document,
            id,
            provider,
            handle.gpu(),
            executor,
            move |result| {
                let Some(state) = handle.0.upgrade() else {
                    return;
                };
                state
                    .visit
                    .borrow_mut()
                    .native_arrived(result.as_ref().ok().copied(), &worker);
                arrived(&PhotoView(state), result);
            },
        )?;
        self.0.visit.borrow_mut().source = source;
        if let Some(acquisition) = acquisition {
            let renderer = self.0.visit.borrow().preview.renderer();
            let camera = camera::Camera::start(&document, id, acquisition, renderer, executor);
            self.0.visit.borrow_mut().camera = camera;
        }
        Ok(())
    }

    pub(super) fn loaded(&self) -> Option<Arc<LoadedSource>> {
        self.0.visit.borrow().source.loaded().cloned()
    }

    pub(super) fn loading(&self) -> bool {
        self.0.visit.borrow().source.pending()
    }

    fn matches_source(&self) -> bool {
        let visit = self.0.visit.borrow();
        visit.id().is_some_and(|id| {
            self.0
                .shared
                .reader
                .accepted()
                .is_ok_and(|doc| visit.source.matches(&doc, id))
        })
    }

    pub(super) fn photograph(&self) -> Result<ImageRecipe, Error> {
        let id = self
            .id()
            .ok_or(Error::UnusableSample("no photographic source selected"))?;
        self.0.shared.reader.photograph(id)
    }

    /// Registered geometry can be usable before the native pixels arrive.
    pub(super) fn composition(&self) -> Option<Composition> {
        let area = self.native_area().or_else(|| {
            let document = self.0.shared.reader.accepted().ok()?;
            Some(document.uncorrected_source(self.id()?).ok()?.area())
        })?;
        self.framing(area).ok()
    }

    pub(super) fn area(&self) -> Option<Rect> {
        self.composition().map(|composition| composition.area())
    }

    pub(super) fn drawable_composition(&self) -> Result<Option<Composition>, Error> {
        self.drawable_area()
            .map(|area| self.framing(area))
            .transpose()
    }

    fn native_area(&self) -> Option<Rect> {
        self.0
            .visit
            .borrow()
            .source
            .loaded()
            .map(|source| source.area())
    }

    pub(super) fn framing(&self, area: Rect) -> Result<Composition, Error> {
        let project = self.0.shared.reader.effective()?;
        let photo = self.id().map(|id| project.photo(id)).transpose()?;
        let document = self.0.shared.reader.accepted()?;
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
        canvas: &Canvas<'_>,
        view: ImageView,
        capture: PhotographRequest,
        executor: &Executor<'_>,
    ) -> Result<Preview, Error> {
        let mut visit = self.0.visit.borrow_mut();
        let id = visit.id();
        let Visit {
            source,
            preview,
            camera,
            ..
        } = &mut *visit;
        let pixels = Pixels {
            native: source.loaded(),
            cached: camera.current(&self.0.shared.reader, id).map(|p| &p.proxy),
        };
        let image = preview.image(canvas, view, pixels, capture, executor)?;
        if image
            .drawable
            .as_ref()
            .is_some_and(|image| image.stage == PaintStage::Ready)
        {
            camera.release_upload();
        }
        Ok(image)
    }

    pub(super) fn set_preview(&self, preview: PhotoPreview) {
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

impl PhotoHandle {
    pub(super) fn gpu(&self) -> Option<super::GpuHandles> {
        let renderer = self.0.upgrade()?.visit.borrow().preview.renderer()?;
        Some(super::GpuHandles {
            evaluation: renderer.evaluation().clone(),
            queue: renderer.queue().clone(),
        })
    }

    pub(super) fn same_view(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }

    pub(super) fn is_live(&self) -> bool {
        self.0.strong_count() != 0
    }

    pub(super) fn composition(&self) -> Option<Composition> {
        PhotoView(self.0.upgrade()?).composition()
    }

    pub(super) fn area(&self) -> Option<Rect> {
        PhotoView(self.0.upgrade()?).area()
    }

    pub(super) fn loaded(&self) -> Option<Arc<LoadedSource>> {
        PhotoView(self.0.upgrade()?).loaded()
    }

    pub(super) fn id(&self) -> Option<PhotoId> {
        PhotoView(self.0.upgrade()?).id()
    }

    pub(super) fn viewport(&self) -> Option<Viewport> {
        Some(PhotoView(self.0.upgrade()?).viewport())
    }

    pub(super) fn set_viewport(&self, viewport: Viewport) {
        if let Some(state) = self.0.upgrade() {
            PhotoView(state).set_viewport(viewport);
        }
    }

    pub(super) fn drawable_composition(&self) -> Option<Composition> {
        PhotoView(self.0.upgrade()?)
            .drawable_composition()
            .ok()
            .flatten()
    }

    pub(super) fn selected(&self) -> Option<SelectedPhoto> {
        self.0.upgrade()?.selected()
    }

    pub(super) fn edit_target(&self) -> PhotoTarget {
        self.0
            .upgrade()
            .map(|state| PhotoView(state).edit_target())
            .unwrap_or_default()
    }

    pub(super) fn fit(&self) {
        if let Some(state) = self.0.upgrade() {
            PhotoView(state).fit();
        }
    }

    pub(super) fn navigate(
        &self,
        canvas: &mut Canvas<'_>,
        composition: Composition,
    ) -> Option<CanvasLayout> {
        Some(PhotoView(self.0.upgrade()?).navigate(canvas, composition))
    }

    pub(super) fn photograph(&self) -> Result<ImageRecipe, Error> {
        PhotoView(self.0.upgrade().ok_or(Error::Cancelled)?).photograph()
    }

    pub(super) fn inspection_input(
        &self,
    ) -> Result<(crate::processing::InputSettings, crate::raw::SourcePreview), Error> {
        let state = self.0.upgrade().ok_or(Error::Cancelled)?;
        let input = state.shared.reader.effective()?.input.clone();
        let visit = state.visit.borrow();
        let preview = if let Some(photo) = visit.source.loaded() {
            crate::source_recipe::SourceRecipe::from_key(photo.key())
                .transforms()
                .viewing()
        } else {
            let document = state.shared.reader.accepted()?;
            visit
                .id()
                .and_then(|id| document.project.photo(id).ok())
                .or_else(|| document.project.photos.first())
                .and_then(|photo| document.uncorrected_source(photo.id).ok())
                .map(|source| source.transforms().viewing())
                .unwrap_or_default()
        };
        Ok((input, preview))
    }
}

impl State {
    fn selected(&self) -> Option<SelectedPhoto> {
        let visit = self.visit.borrow();
        let id = visit.id()?;
        let document = self.shared.reader.accepted().ok()?;
        let project = self.shared.reader.effective().ok()?;
        let source = project.photo(id).ok()?;
        Some(SelectedPhoto {
            id,
            effective_crop: source.crop,
            orientation: document.photo_orientation_for(source),
            loaded: visit.source.loaded().map(|ready| ready.key().clone()),
        })
    }
}

#[cfg(test)]
impl PhotoView {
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

    pub(super) fn set_loaded(&self, ready: Option<Arc<LoadedSource>>) {
        if ready.is_none() {
            self.0.visit.borrow_mut().camera.release_upload();
        }
        self.acquisition_mut().install(ready);
    }

    pub(super) fn supply_camera_proxy(&self) {
        if self.preview().developed_proxy().is_some() {
            return;
        }
        let photo = self.loaded().expect("acquired photo");
        let renderer = self.preview().renderer().unwrap();
        let proxy = super::tests::fixture_proxy(
            &renderer,
            Arc::new(super::tests::camera_proxy(&photo)),
            photo.key(),
        );
        self.preview_mut().set_proxy(proxy);
    }

    pub(super) fn loaded_mut(&self) -> Option<std::cell::RefMut<'_, Arc<LoadedSource>>> {
        std::cell::RefMut::filter_map(self.acquisition_mut(), |source| source.loaded_mut()).ok()
    }

    pub(super) fn take_loaded(&self) -> Option<Arc<LoadedSource>> {
        self.acquisition_mut().take_loaded()
    }
}
