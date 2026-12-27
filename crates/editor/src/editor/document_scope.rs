use super::{
    document::Document, editing::session::Editing, photo_scope::PhotoScope,
    source_sampling::SamplingInputs,
};
use crate::project::SourceId;
use std::{rc::Rc, sync::Arc};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod spatial_tests;

/// Accepted document authority, cross-photo tool context and the dependent visit.
/// Captured documents are data snapshots, not histories or continuation owners.
pub(super) struct DocumentScope {
    pub thumbnails: super::Thumbnails,
    pub editing: Editing,
    pub negative: super::conversion_ui::Negative,
    pub presentation: Rc<super::workspace::Presentation>,

    pub roll_selection: super::RollSelection,
    pub roll_order: super::roll_order::View,
    pub lightbox: super::lightbox::View,
    pub filmstrip: super::filmstrip::State,

    pub export: super::export::State,
    pub importing: Option<crate::application::Task<()>>,
    pub correction: super::correction::State,

    pub input_change: Option<crate::application::Task<()>>,
    pub tools: super::tool::ToolHost,
    pub _analysis: Rc<super::analysis::Analyze>,
    pub _auto_orient: Rc<super::auto_orient::AutoOrient>,
    pub auto_crop: Rc<super::auto_crop::AutoCrop>,
    pub flat: Rc<super::flat::FlatField>,

    pub cache: Arc<crate::source::PixelCache>,
    pub acquisition: Option<crate::acquisition::Acquisition>,

    pub spatial: super::spatial::Service,
    pub sampling_inputs: SamplingInputs,
    pub photo_analysis: super::photo_analysis::Analysis,

    measurements: super::measurement::Services,
    viewer: super::viewer::Viewer,
    pub visit: PhotoScope,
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
        let sources = acquisition.as_ref().map(|a| a.photos.sources.clone());
        self.spatial.set_sources(sources.clone());
        self.measurements
            .install(self.correction.handle(cache), sources, gpu);
        self.viewer.set_acquisition(acquisition.clone());
        self.acquisition = acquisition;
    }

    pub(super) fn select<'scope>(
        &mut self,
        id: SourceId,
        executor: &crate::application::Executor<'scope>,
        arrived: impl FnOnce(super::source::Completion<'_>) + 'scope,
    ) -> Result<(), crate::Error> {
        let (view, result) = self
            .viewer
            .select(id, self.view().fresh_preview(), executor, arrived);
        self.visit = self.photo_scope(view);
        result
    }

    pub(super) fn reset_view(&mut self, id: Option<SourceId>) {
        let view = self.viewer.visit(id, self.view().fresh_preview());
        self.visit = self.photo_scope(view);
    }

    fn photo_scope(&self, view: super::viewer::PhotoView) -> PhotoScope {
        PhotoScope::new(
            &self.tools,
            view,
            self.editing.writer(),
            self.measurements.clone(),
        )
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
        next.presentation
            .inspector_tab
            .set(self.presentation.inspector_tab.get());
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
        document.spatial_metadata = self.spatial.ready();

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
        let accepted = self.accepted();
        self.sampling_inputs.retain(&accepted);
        self.photo_analysis.retain(&accepted);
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
        let acquisition = backend
            .map(|backend| crate::acquisition::Acquisition::new(backend, cache.clone(), disk));
        let correction = super::correction::State::default();
        let mut viewer = super::viewer::Viewer::new(
            editing.reader(),
            acquisition.clone(),
            correction.failures(),
        );
        let view = viewer.visit(None, preview);
        let sources = acquisition.as_ref().map(|a| a.photos.sources.clone());
        let spatial =
            super::spatial::Service::new(&editing, sampling_inputs.access(), sources.clone());
        let measurements =
            super::measurement::Services::new(correction.handle(corrections), sources, gpu);
        let photo_analysis = super::photo_analysis::Analysis::default();
        let services = super::analysis::Services {
            measurements: measurements.clone(),
            regions: spatial.handle(),
            photo_analysis: photo_analysis.access(),
            sampling_inputs: sampling_inputs.access(),
        };

        let presentation = Rc::new(super::workspace::Presentation::default());
        let files = super::files::State::default();
        let analysis = super::analysis::Analyze::new(
            viewer.handle(),
            editing.writer(),
            tools.handle(),
            services.clone(),
            Rc::downgrade(&presentation),
        );
        let auto_orient = super::auto_orient::AutoOrient::new(
            editing.writer(),
            viewer.handle(),
            tools.handle(),
            files.departure(),
            services,
        );
        let auto_crop = Rc::new(super::auto_crop::AutoCrop::new(
            viewer.handle(),
            editing.writer(),
            tools.handle(),
            spatial.handle(),
            Rc::downgrade(&presentation),
        ));
        let flat = Rc::new(super::flat::FlatField::new(
            viewer.settings(),
            editing.writer(),
            tools.handle(),
            correction.publisher(),
        ));
        let flat_controls =
            super::flat::Controls::new(&flat, viewer.handle(), measurements.clone(), &presentation);
        let negative = super::conversion_ui::Negative::new(
            editing.writer(),
            viewer.handle(),
            tools.handle(),
            &analysis,
            &auto_crop,
            &auto_orient,
            flat_controls,
        );
        let visit = PhotoScope::new(&tools, view, editing.writer(), measurements.clone());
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
            input_change: None,
            _auto_orient: auto_orient,
            negative,
            presentation,

            rendering: super::rendering_ui::RenderingPanel::new(editing.writer(), rendering),
            editing,
            viewer,
            visit,
            tools,
            measurements,
            spatial,
            photo_analysis,
            sampling_inputs,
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
