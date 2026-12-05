use super::{Ready, document::Document, history::History, photo_scope::PhotoScope};
use crate::{project::SourceId, scan::AnalysisInput, source::SourceKey};
use std::{
    ops::{Deref, DerefMut},
    sync::Arc,
};

#[cfg(test)]
mod tests;

#[cfg(test)]
mod spatial_tests;

#[derive(Clone)]
struct SamplingEntry {
    source: SourceId,
    key: SourceKey,
    input: Arc<AnalysisInput>,
}

/// One retained original-camera raster per source, keyed by its captured development.
#[derive(Clone, Default)]
pub struct SamplingInputs {
    entries: Arc<Vec<SamplingEntry>>,
}

impl SamplingInputs {
    pub async fn acquire(
        &self,
        source: SourceId,
        physical: &crate::source::Input,
        provider: &dyn crate::source::SourceProvider,
        cancelled: &crate::cancellation::Cancellation,
    ) -> Result<Option<crate::source::CameraSamples>, crate::Error> {
        let cached = self
            .entries
            .iter()
            .find(|entry| entry.source == source)
            .map(|entry| (entry.key.clone(), entry.input.clone()));
        physical.camera_samples(provider, cached, cancelled).await
    }

    pub fn contains(&self, source: SourceId, physical: &crate::source::Input) -> bool {
        physical
            .cached_key()
            .is_some_and(|key| self.get(source, &key).is_some())
    }

    pub fn record(&mut self, source: SourceId, camera: &crate::source::CameraSamples) {
        self.insert(source, camera.key().clone(), camera.pixels());
    }

    pub fn get(&self, source: SourceId, key: &SourceKey) -> Option<Arc<AnalysisInput>> {
        self.entries
            .iter()
            .find(|e| e.source == source && &e.key == key)
            .map(|e| e.input.clone())
    }

    pub fn insert(&mut self, source: SourceId, key: SourceKey, input: Arc<AnalysisInput>) {
        let entries = Arc::make_mut(&mut self.entries);
        entries.retain(|e| e.source != source);
        entries.push(SamplingEntry { source, key, input });
    }

    pub fn retain(&mut self, document: &Document, initialization: &crate::source::Initialization) {
        let matches = |e: &SamplingEntry| {
            document
                .source_input(e.source, initialization)
                .ok()
                .and_then(|input| input.cached_key())
                .is_some_and(|key| key == e.key)
        };
        if self.entries.iter().all(&matches) {
            return;
        }
        Arc::make_mut(&mut self.entries).retain(matches);
    }

    /// Owned camera payloads, once per allocation; lookup/Arc/allocator overhead is excluded.
    pub fn retained_bytes(&self) -> u64 {
        let mut seen = std::collections::HashSet::new();
        self.entries
            .iter()
            .filter(|e| seen.insert(Arc::as_ptr(&e.input)))
            .map(|e| e.input.retained_bytes())
            .sum()
    }
}

#[cfg(test)]
mod sampling_tests;

/// Accepted document authority, cross-photo tool context and the dependent visit.
/// Captured documents are data snapshots, not histories or continuation owners.
pub(super) struct DocumentScope {
    pub thumbnails: super::Thumbnails,
    pub document_preview: super::editing::Preview<Document>,
    pub project_preview: super::editing::Preview<crate::project::Project>,
    pub gamma_pivot: super::roll_ui::negative::gamma_pivot::State,

    #[cfg(test)]
    pub auto_crop: super::auto_crop::State,
    pub source: bool,
    pub roll_selection: super::RollSelection,
    pub roll_order: super::roll_order::View,
    pub viewer_mode: super::viewer_ui::Mode,
    pub lightbox: super::lightbox::View,
    pub filmstrip: super::filmstrip::State,

    pub export: super::export::State,
    pub importing: Option<async_executor::Task<()>>,
    pub input_change: Option<async_executor::Task<()>>,
    pub correction: super::correction::State,
    pub flat_preview_bypass: std::sync::Weak<crate::flat_field::FlatField>,
    pub flat_correction: Option<async_executor::Task<()>>,
    pub hosted_tool: super::tool::Slot,
    pub state: Document,
    pub cache: Arc<crate::source::SourceCache>,
    pub initialization: Arc<crate::source::Initialization>,
    pub spatial: crate::spatial_metadata::Store,
    pub sampling_inputs: SamplingInputs,
    pub source_previews: super::viewer_ui::SourcePreviews,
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
    pub lut: super::look::lut::State,
    pub film_and_paper: super::look::film_and_paper::State,
    pub dialog_action: Option<async_executor::Task<()>>,
    pub dust: super::dust::State,
    #[cfg(test)]
    pub analysis_preparation_work:
        Option<super::analysis::testing::Work<super::analysis::Approved>>,
    #[cfg(test)]
    pub analysis_fit_work: Option<super::analysis::testing::Work<Box<super::analysis::Outcome>>>,
}

impl DocumentScope {
    pub(super) fn displayed_order(&self) -> Vec<SourceId> {
        self.roll_order
            .sort
            .ids_by(&self.state.project, |source| self.capture_time(source))
    }

    fn initial_photo(
        &self,
        source: &crate::project::Source,
    ) -> Option<crate::development_metadata::InitialPhoto> {
        if source.white_balance.is_some() {
            return None;
        }
        let origin = self.state.exposure_origin(source.id)?;
        self.initialization
            .developments
            .initial_photo(source.id, &origin)
    }

    pub(super) fn capture_time(
        &self,
        source: &crate::project::Source,
    ) -> Option<crate::project::CaptureTime> {
        source
            .capture_time
            .or_else(|| self.initial_photo(source)?.capture_time)
    }

    pub(super) fn photo_orientation_for(
        &self,
        source: &crate::project::Source,
    ) -> crate::geometry::Orientation {
        source
            .orientation
            .or_else(|| self.initial_photo(source).map(|header| header.orientation))
            .unwrap_or_default()
    }

    pub(super) fn active_index(&self) -> Option<usize> {
        let active = self.visit.current_source?;
        self.state.project.source_ids().position(|id| id == active)
    }

    pub fn replacement(&self, state: Document) -> Self {
        let mut next: Self = state.into();
        next.thumbnails = self.thumbnails.for_document(next.cache.clone());
        next.visit.working_view = self.visit.working_view.for_visit();
        next
    }

    pub(super) fn project_snapshot(&self) -> super::editing::ProjectVersion {
        self.visit
            .project_preview
            .snapshot()
            .or_else(|| self.project_preview.snapshot())
            .map(|project| self.state.project.with_edits(project))
            .or_else(|| {
                self.document_preview
                    .snapshot()
                    .map(|document| document.project.clone())
            })
            .unwrap_or_else(|| self.state.project.clone())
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
        document.capture_initialization(&self.initialization);
        document
    }

    #[cfg(test)]
    pub fn source_key(&self, id: SourceId) -> Result<crate::source::SourceKey, crate::Error> {
        self.state.source_key_with(id, &self.initialization)
    }

    pub fn source_input(&self, id: SourceId) -> Result<crate::source::Input, crate::Error> {
        self.state.source_input(id, &self.initialization)
    }

    pub fn development_for(
        &self,
        source: &crate::project::Source,
        input: crate::processing::InputInterpretation,
    ) -> crate::development_metadata::Capture {
        let origin = self
            .state
            .exposure_origin(source.id)
            .unwrap_or_else(|| source.path.clone());
        self.initialization
            .development(source, &origin, input, &self.state.development_metadata)
    }

    pub(super) fn source_area(
        &self,
        id: crate::project::SourceId,
    ) -> Result<crate::raw::Rect, crate::Error> {
        let source = self.state.project.source(id)?;
        let capture = self.development_for(source, self.state.project.input.interpretation());
        Ok(capture.resolved()?.layout.active_area.into())
    }

    pub fn image_recipe(
        &self,
        id: SourceId,
    ) -> Result<crate::image_recipe::ImageRecipe, crate::Error> {
        let source = self.state.project.source(id)?;
        let development = self.development_for(source, self.state.project.input.interpretation());
        let area = development.resolved()?.layout.active_area.into();
        self.state.project.image_recipe_in(
            source,
            development,
            self.exposure_value(source),
            self.state.project.film_and_paper_asset(),
            area,
        )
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
        self.initialization.developments.restore(
            &document.development_metadata,
            &document.project,
            |id| document.exposure_origin(id),
        );
        self.sampling_inputs.retain(&document, &self.initialization);
        self.initialization
            .exposures
            .restore(&document.exposure_metadata, |id| {
                document.exposure_origin(id)
            });
        self.state = document;
    }

    pub(super) fn exposure_value(
        &self,
        source: &crate::project::Source,
    ) -> Option<crate::exposure_reference::ReferenceExposure> {
        self.state
            .exposure_origin(source.id)
            .and_then(|origin| self.initialization.exposures.get(source.id, &origin))
            .or_else(|| self.state.reference_exposure(source).cloned())
    }

    pub fn source_preview(&self, source: &crate::project::Source) -> crate::raw::SourcePreview {
        let Ok(path) = self.state.source_path(source.id) else {
            return Default::default();
        };
        let capture = self.development_for(source, self.state.project.input.interpretation());
        let Ok(development) = capture.resolved() else {
            return Default::default();
        };
        let key = SourceKey::for_load(&path, self.state.file_key(&path), development);
        capture
            .source_preview()
            .unwrap_or_else(|| self.source_previews.get(&key))
    }

    pub fn cache_ready(&mut self, ready: &Ready) {
        if let (Some(id), Some(reference)) = (self.state.find_source(&ready.path), &ready.reference)
        {
            let _ = self
                .state
                .exposure_slot(&self.initialization, id)
                .set(reference.clone());
        }
        let preview = ready
            .developed
            .metadata()
            .source_preview(ready.developed.white_balance());
        if let Ok(source) = self.state.project.source(ready.record.source.id) {
            let capture = self.development_for(source, self.state.project.input.interpretation());
            if capture.mode() == ready.record.development.mode
                && capture.observe_native(&ready.developed).is_ok()
            {
                capture.observe_preview(preview);
            }
        }
        self.state.capture_initialization(&self.initialization);
        let key = crate::source::SourceKey::for_load(
            &ready.path,
            ready.file.clone(),
            &ready.record.development,
        );
        self.source_previews.insert(key.clone(), preview);
        if let Err(error) = self
            .cache
            .publish_source(key.clone(), ready.developed.clone())
        {
            log::warn!(error = error.to_string().as_str(); "source_cache_publication_failed");
        }
        if let Some((_, proxy)) = &ready.thumbnail
            && let Err(error) = self.cache.publish_proxy(key, proxy.clone())
        {
            log::warn!(error = error.to_string().as_str(); "source_proxy_publication_failed");
        }
    }
}

impl From<Document> for DocumentScope {
    fn from(state: Document) -> Self {
        let cache = Arc::new(crate::source::SourceCache::new(0));
        let initialization = Arc::new(crate::source::Initialization::new(
            crate::exposure_metadata::Store::restored(&state.exposure_metadata, |id| {
                state.exposure_origin(id)
            }),
            crate::development_metadata::Store::restored(
                &state.development_metadata,
                &state.project,
                |id| state.exposure_origin(id),
            ),
        ));
        Self {
            thumbnails: super::Thumbnails::for_sources(cache.clone()),
            document_preview: Default::default(),
            project_preview: Default::default(),

            correction: Default::default(),
            flat_preview_bypass: Default::default(),
            flat_correction: None,
            hosted_tool: Default::default(),
            roll_selection: super::RollSelection::default(),
            roll_order: Default::default(),
            viewer_mode: Default::default(),
            lightbox: Default::default(),
            filmstrip: Default::default(),

            export: Default::default(),
            importing: None,
            input_change: None,
            gamma_pivot: Default::default(),

            source: true,
            #[cfg(test)]
            auto_crop: Default::default(),
            spatial: crate::spatial_metadata::Store::restored((*state.spatial_metadata).clone()),
            spatial_preparing: None,
            sampling_inputs: Default::default(),
            source_previews: Default::default(),
            #[cfg(test)]
            spatial_reply: None,
            state,
            cache,
            initialization,
            history: History::default(),
            visit: PhotoScope::default(),
            write: super::save::State::default(),
            files: super::files::State::default(),
            external_edit: super::external_edit::State::default(),
            lut: Default::default(),
            film_and_paper: Default::default(),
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
