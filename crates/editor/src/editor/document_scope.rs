use super::{
    document::Document, editing::session::Editing, photo_scope::PhotoScope,
    source_sampling::SamplingInputs,
};
use crate::project::SourceId;
use std::{cell::RefCell, rc::Rc, sync::Arc};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod spatial_tests;

/// Accepted document authority, cross-photo tool context and the dependent visit.
/// Captured documents are data snapshots, not histories or continuation owners.
pub(super) struct DocumentScope {
    pub thumbnails: super::Thumbnails,
    pub editing: Editing,
    pub interpretation: super::conversion_ui::InterpretationPanel,

    pub roll_selection: super::RollSelection,
    pub roll_order: super::roll_order::View,
    pub lightbox: super::lightbox::View,
    pub filmstrip: super::filmstrip::State,

    pub export: super::export::State,
    pub importing: Option<crate::application::Task<()>>,
    pub correction: super::correction::State,

    pub _analysis: Rc<super::analysis::Analyze>,
    pub _auto_orient: Rc<super::auto_orient::AutoOrient>,
    pub auto_crop: Rc<super::auto_crop::AutoCrop>,
    pub flat: Rc<super::flat::FlatField>,

    pub cache: Arc<crate::source::PixelCache>,
    pub acquisition: Option<crate::acquisition::Acquisition>,

    pub photos: Rc<super::photo_scope::Photos>,
    pub write: super::save::State,
    pub files: super::files::State,
    pub external_edit: super::external_edit::State,
    pub rendering: super::rendering_ui::RenderingPanel,
    pub dialog_action: Option<crate::application::Task<()>>,
    pub repair_selection: super::repair::Selection,
}

impl DocumentScope {
    pub(super) fn set_services(
        &mut self,
        acquisition: Option<crate::acquisition::Acquisition>,
        gpu: Option<super::GpuHandles>,
        cache: Option<Arc<super::correction::Cache>>,
    ) {
        self.photos.measurements.install(
            self.correction.handle(cache),
            acquisition.as_ref().map(|a| a.photos.sources.clone()),
            gpu,
        );
        self.photos
            .viewer
            .borrow()
            .set_acquisition(acquisition.clone());
        self.acquisition = acquisition;
    }

    pub(super) fn active_index(&self) -> Option<usize> {
        let active = self.view().id()?;
        self.accepted()
            .project
            .source_ids()
            .position(|id| id == active)
    }

    pub fn replacement(
        &self,
        state: Document,
        backend: Option<Arc<dyn crate::source::SourceProvider>>,
        gpu: Option<super::GpuHandles>,
        corrections: Option<Arc<super::correction::Cache>>,
    ) -> Self {
        let disk = self
            .acquisition
            .as_ref()
            .and_then(|a| a.proxies.samples().disk())
            .cloned();
        let mut next = Self::new(
            state,
            self.view().fresh_preview(),
            backend,
            disk,
            gpu,
            corrections,
            self.rendering.session.clone(),
        );
        next.photos
            .inspector_tab
            .set(self.photos.inspector_tab.get());
        next.thumbnails = self.thumbnails.for_document(
            #[cfg(test)]
            next.cache.clone(),
            next.acquisition.clone(),
        );
        next
    }

    pub(super) fn project_snapshot(&self) -> super::editing::ProjectVersion {
        self.editing.effective()
    }

    pub(super) fn accepted(&self) -> Arc<Document> {
        self.editing.accepted()
    }

    pub(super) fn dirty(&self) -> bool {
        self.accepted().dirty()
    }

    #[cfg(test)]
    pub(super) fn fixture(&mut self) -> std::cell::RefMut<'_, Document> {
        self.editing.fixture()
    }

    /// Capture the effective project version before a tool applies its private draft.
    #[cfg(test)]
    pub(super) fn photograph(&self) -> Result<crate::image_recipe::ImageRecipe, crate::Error> {
        self.view().photograph()
    }

    pub(super) fn photograph_for(
        &self,
        id: SourceId,
    ) -> Result<crate::image_recipe::ImageRecipe, crate::Error> {
        self.editing.reader().photograph(id)
    }

    pub(super) fn target(&self) -> super::OutputTarget {
        self.project_snapshot().rendering.display_target
    }

    #[cfg(test)]
    pub(super) fn set_target(&mut self, target: super::OutputTarget) {
        self.fixture().project.rendering.display_target = target;
    }

    pub(super) fn effective_document(&self) -> Arc<Document> {
        self.editing.effective_document()
    }

    pub fn capture(&self) -> Document {
        let mut document = (*self.accepted()).clone();
        document.spatial_metadata = self.photos.spatial.ready();

        document
    }

    #[cfg(test)]
    pub(super) fn source_area(&self, id: SourceId) -> Result<crate::raw::Rect, crate::Error> {
        Ok(self
            .accepted()
            .known_development(id)?
            .layout
            .active_area
            .into())
    }

    #[cfg(test)]
    pub fn accept_save(&mut self, saved: Document) {
        self.editing.accept_written(saved);
    }

    #[cfg(test)]
    pub(super) fn retire_edits(&mut self) {
        self.editing.retire_edits();
    }

    #[cfg(test)]
    pub fn install(&mut self, document: Document) {
        self.retire_edits();
        *self.fixture() = document;
        self.retain_source_evidence();
    }

    pub(super) fn retain_source_evidence(&self) {
        self.photos.retain_source_evidence();
    }

    pub fn source_preview(&self, source: &crate::project::Source) -> crate::raw::SourcePreview {
        let Ok(key) = self.accepted().source_key(source.id) else {
            return Default::default();
        };
        self.cache.source_viewing(&key).unwrap_or_default()
    }
}

impl From<Document> for DocumentScope {
    fn from(state: Document) -> Self {
        Self::new(
            state,
            Default::default(),
            None,
            None,
            None,
            None,
            Default::default(),
        )
    }
}

impl DocumentScope {
    fn new(
        state: Document,
        preview: super::canvas::preview::PhotoPreview,
        backend: Option<Arc<dyn crate::source::SourceProvider>>,
        disk: Option<crate::source::source_proxies::disk::DiskCache>,
        gpu: Option<super::GpuHandles>,
        corrections: Option<Arc<super::correction::Cache>>,
        rendering: super::rendering_ui::Session,
    ) -> Self {
        let cache = Arc::new(crate::source::PixelCache::new(0));
        let tools = super::tool::ToolHost::default();

        let sampling_inputs = SamplingInputs::for_document(&state);
        let editing = Editing::new(state).expect("opened or newly created document");
        let spatial = super::spatial::Service::new(&editing, sampling_inputs.access());
        let acquisition = backend
            .map(|backend| crate::acquisition::Acquisition::new(backend, cache.clone(), disk));
        let correction = super::correction::State::default();
        let mut viewer = super::viewer::Viewer::new(
            editing.reader(),
            acquisition.clone(),
            correction.failures(),
        );
        let view = viewer.visit(None, preview);
        let flat = super::flat::FlatField::new(
            viewer.settings(),
            editing.writer(),
            tools.handle(),
            correction.publisher(),
        );
        let analysis =
            super::analysis::Analyze::new(viewer.handle(), editing.writer(), tools.handle());
        let auto_crop =
            super::auto_crop::AutoCrop::new(viewer.handle(), editing.writer(), tools.handle());
        let measurements = super::measurement::Services::new(
            correction.handle(corrections),
            acquisition.as_ref().map(|a| a.photos.sources.clone()),
            gpu,
        );
        let files = super::files::State::default();
        let auto_orient = super::auto_orient::AutoOrient::new(
            editing.writer(),
            viewer.handle(),
            tools.handle(),
            files.departure(),
        );
        let auto_crop = Rc::new(auto_crop);
        let flat = Rc::new(flat);
        let visit = PhotoScope::new(&tools, view, editing.writer(), measurements.clone());
        let photos = Rc::new(super::photo_scope::Photos {
            visit: RefCell::new(visit),
            viewer: RefCell::new(viewer),
            writer: editing.writer(),
            measurements,
            tools,
            spatial,
            sampling_inputs,
            photo_analysis: Default::default(),
            canvas_frame: Default::default(),
            viewer_mode: Default::default(),
            inspector_tab: Default::default(),
        });
        let interpretation = super::conversion_ui::InterpretationPanel::new(
            &photos,
            &analysis,
            &auto_crop,
            &auto_orient,
            &flat,
        );
        Self {
            #[cfg(test)]
            thumbnails: super::Thumbnails::for_sources(cache.clone()),
            #[cfg(not(test))]
            thumbnails: Default::default(),

            correction,
            flat,
            _analysis: analysis,
            auto_crop,

            roll_selection: super::RollSelection::default(),
            roll_order: Default::default(),
            lightbox: Default::default(),
            filmstrip: Default::default(),

            export: Default::default(),
            importing: None,
            _auto_orient: auto_orient,
            interpretation,

            rendering: super::rendering_ui::RenderingPanel::new(editing.writer(), rendering),
            editing,
            photos,
            acquisition,
            cache,
            write: super::save::State::default(),
            files,
            external_edit: super::external_edit::State::default(),
            dialog_action: None,
            repair_selection: Default::default(),
        }
    }
}
