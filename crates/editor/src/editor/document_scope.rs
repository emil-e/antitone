use super::{
    document::Document, history::History, photo_scope::PhotoScope, source_sampling::SamplingInputs,
};
use crate::project::SourceId;
use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod spatial_tests;

/// Accepted document authority, cross-photo tool context and the dependent visit.
/// Captured documents are data snapshots, not histories or continuation owners.
pub(super) struct DocumentScope {
    pub thumbnails: super::Thumbnails,
    pub document_preview: super::editing::Preview<Document>,
    pub project_preview: super::editing::Preview<crate::project::Project>,
    pub gamma_pivot: super::conversion_ui::negative::gamma_pivot::State,

    #[cfg(test)]
    pub auto_crop: super::auto_crop::State,
    pub source: bool,
    pub roll_selection: super::RollSelection,
    pub roll_order: super::roll_order::View,
    pub viewer_mode: super::viewer_ui::Mode,
    pub lightbox: super::lightbox::View,
    pub filmstrip: super::filmstrip::State,

    pub export: super::export::State,
    pub importing: Option<crate::application::Task<()>>,
    pub input_change: Option<crate::application::Task<()>>,
    pub auto_orient: Option<crate::application::Task<()>>,
    pub correction: super::correction::State,
    pub flat_preview_bypass: std::sync::Weak<crate::flat_field::FlatField>,
    pub flat_correction: Option<crate::application::Task<()>>,
    pub tools: super::tool::ToolHost<dyn super::tool::Tool>,
    pub analysis: super::analysis::State,
    pub auto_crop_tool: super::tool::Installation,
    pub flat_tool: super::tool::Installation,
    #[cfg(test)]
    pub flat_fixture: std::rc::Weak<std::cell::RefCell<super::flat::FlatTool>>,
    pub state: Document,
    pub cache: Arc<crate::source::SourceCache>,
    pub spatial: crate::spatial_metadata::Store,
    pub sampling_inputs: SamplingInputs,
    pub photo_analysis: super::photo_analysis::Analysis,

    pub spatial_preparing: Option<super::spatial::Pending>,
    #[cfg(test)]
    pub spatial_reply: Option<
        futures_channel::oneshot::Receiver<
            Result<Option<crate::spatial_metadata::Metadata>, String>,
        >,
    >,
    pub history: History,
    pub visit: PhotoScope,
    pub write: super::save::State,
    pub files: super::files::State,
    pub external_edit: super::external_edit::State,
    pub lut: super::treatments::LutState,
    pub dialog_action: Option<crate::application::Task<()>>,
    pub dust: super::dust::State,
    #[cfg(test)]
    pub analysis_preparation_work:
        Option<super::analysis::testing::Work<Document, super::analysis::Approved>>,
    #[cfg(test)]
    pub analysis_fit_work: Option<
        super::analysis::testing::Work<super::analysis::Request, Box<super::analysis::Outcome>>,
    >,
}

impl DocumentScope {
    pub(super) fn photo_orientation_for(
        &self,
        source: &crate::project::Source,
    ) -> crate::geometry::Orientation {
        source
            .orientation
            .or_else(|| self.photo_facts(source).initial_orientation())
            .unwrap_or_default()
    }

    pub(super) fn active_index(&self) -> Option<usize> {
        let active = self.visit.current_source?;
        self.state.project.source_ids().position(|id| id == active)
    }

    pub fn replacement(&self, state: Document) -> Self {
        let mut next: Self = state.into();
        next.thumbnails = self.thumbnails.for_document(next.cache.clone());
        next.visit.preview = self.visit.preview.for_visit();
        next
    }

    pub(super) fn project_snapshot(&self) -> super::editing::ProjectVersion {
        self.visit
            .project_preview
            .snapshot()
            .or_else(|| self.project_preview.snapshot())
            .map(super::editing::ProjectVersion::from)
            .or_else(|| {
                self.document_preview
                    .snapshot()
                    .map(|document| document.project.clone())
            })
            .unwrap_or_else(|| self.state.project.clone())
    }

    /// Capture the effective project version before a tool applies its private draft.
    pub(super) fn photograph(&self) -> Result<crate::image_recipe::ImageRecipe, crate::Error> {
        let id = self
            .visit
            .current_source
            .ok_or(crate::Error::UnusableSample(
                "no photographic source selected",
            ))?;
        self.photograph_for(id)
    }

    pub(super) fn photograph_for(
        &self,
        id: SourceId,
    ) -> Result<crate::image_recipe::ImageRecipe, crate::Error> {
        if let Some(document) = self.document_preview.snapshot() {
            return document.image_recipe(id);
        }
        self.state.image_recipe_in(&self.project_snapshot(), id)
    }

    pub(super) fn target(&self) -> super::OutputTarget {
        self.project_snapshot().rendering.display_target
    }

    #[cfg(test)]
    pub(super) fn set_target(&mut self, target: super::OutputTarget) {
        self.state.project.rendering.display_target = target;
    }

    pub(super) fn effective_document(&self) -> Document {
        let mut document = self.capture();
        document.project = self.project_snapshot();
        document
    }

    pub fn capture(&self) -> Document {
        let mut document = self.state.clone();
        document.spatial_metadata = self.spatial.ready();

        document
    }

    pub(super) fn source_area(&self, id: SourceId) -> Result<crate::raw::Rect, crate::Error> {
        Ok(self.known_development(id)?.layout.active_area.into())
    }

    pub fn accept_save(&mut self, saved: Document) {
        self.history
            .rebase(self.state.path.as_deref(), saved.path.as_deref());
        self.state.accept_save(saved);
    }

    pub(super) fn retire_edits(&mut self) {
        self.document_preview = Default::default();
        self.project_preview = Default::default();
        self.visit.project_preview = Default::default();
    }

    pub fn install(&mut self, document: Document) {
        self.retire_edits();
        self.state = document;
        self.retain_source_evidence();
    }

    pub(super) fn retain_source_evidence(&self) {
        self.sampling_inputs.retain(&self.state);
        self.photo_analysis.retain(&self.state);
    }

    pub fn source_preview(&self, source: &crate::project::Source) -> crate::raw::SourcePreview {
        let Ok(key) = self.source_key(source.id) else {
            return Default::default();
        };
        self.cache.source_viewing(&key).unwrap_or_default()
    }
}

impl From<Document> for DocumentScope {
    fn from(state: Document) -> Self {
        let cache = Arc::new(crate::source::SourceCache::new(0));
        let tools = super::tool::ToolHost::default();
        let visit = PhotoScope::new(&tools);
        Self {
            thumbnails: super::Thumbnails::for_sources(cache.clone()),
            document_preview: Default::default(),
            project_preview: Default::default(),

            correction: Default::default(),
            flat_preview_bypass: Default::default(),
            flat_correction: None,
            tools,
            analysis: Default::default(),
            auto_crop_tool: Default::default(),
            flat_tool: Default::default(),
            #[cfg(test)]
            flat_fixture: Default::default(),
            roll_selection: super::RollSelection::default(),
            roll_order: Default::default(),
            viewer_mode: Default::default(),
            lightbox: Default::default(),
            filmstrip: Default::default(),

            export: Default::default(),
            importing: None,
            input_change: None,
            auto_orient: None,
            gamma_pivot: Default::default(),

            source: true,
            #[cfg(test)]
            auto_crop: Default::default(),
            spatial: crate::spatial_metadata::Store::restored((*state.spatial_metadata).clone()),
            spatial_preparing: None,
            sampling_inputs: SamplingInputs::for_document(&state),
            photo_analysis: Default::default(),

            #[cfg(test)]
            spatial_reply: None,
            state,
            cache,
            history: History::default(),
            visit,
            write: super::save::State::default(),
            files: super::files::State::default(),
            external_edit: super::external_edit::State::default(),
            lut: Default::default(),
            dialog_action: None,
            dust: super::dust::State::default(),
            #[cfg(test)]
            analysis_preparation_work: None,
            #[cfg(test)]
            analysis_fit_work: None,
        }
    }
}

impl Deref for DocumentScope {
    type Target = Document;
    fn deref(&self) -> &Self::Target {
        &self.state
    }
}

impl DerefMut for DocumentScope {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.state
    }
}
