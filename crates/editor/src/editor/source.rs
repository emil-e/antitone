//! Explicit source acquisition and preparation. Each consumer leases immutable
//! capture and carries its own correction; no selected-source slot is needed.
use super::{
    ActivityOptions, Document, Editor, NativePhoto, SelectionTiming, UiContext, source_loading,
};
use crate::{Error, photo_acquisition::Photos, scan::CapturedSource};
use futures_util::{
    FutureExt,
    future::{LocalBoxFuture, Shared},
};
#[cfg(test)]
use std::path::PathBuf;
use std::sync::Arc;

#[cfg(test)]
pub(crate) mod provider_fixture;
#[cfg(test)]
pub(super) mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod workflow_tests;

#[derive(Clone)]
pub(super) struct Context {
    pub source: Arc<CapturedSource>,
    pub reference: Option<crate::exposure_reference::ReferenceExposure>,
    pub correction: super::correction::Resources,
}

impl Context {
    /// Manual strokes and checked suggestions both search the unrepaired photograph.
    pub(super) fn repair_source<'a>(
        &self,
        gpu: &'a super::GpuHandles,
        recipe: &crate::image_recipe::ImageRecipe,
    ) -> Result<crate::repair::image_source::Source<'a>, Error> {
        let recipe = recipe.with_acquired_reference(&self.source, self.reference.as_ref())?;
        crate::repair::image_source::Source::from_recipe(
            self.correction.gpu()?,
            &gpu.evaluation,
            &gpu.queue,
            &self.source,
            &recipe,
        )
    }
}

/// Resolve this visit's photograph and the current correction when measurement begins.
/// Only the returned work retains the captured inputs across awaits.
pub(super) struct Capture {
    viewer: super::viewer::PhotoHandle,
    reader: super::editing::session::Reader,
    provider: Option<Arc<dyn source_loading::SourceProvider>>,
    correction: super::correction::Handle,
}

impl Capture {
    pub(super) fn new(
        viewer: super::viewer::PhotoHandle,
        reader: super::editing::session::Reader,
        provider: Option<Arc<dyn source_loading::SourceProvider>>,
        correction: super::correction::Handle,
    ) -> Self {
        Self {
            viewer,
            reader,
            provider,
            correction,
        }
    }

    pub(super) fn capture(
        &self,
    ) -> Result<impl Future<Output = Result<Context, String>> + use<>, String> {
        let project = self.reader.effective().map_err(|error| error.to_string())?;
        let correction = self.correction.resolve(project.input.flat_field())?;
        let photo = match self.viewer.loaded() {
            Some(ready) => futures_util::future::Either::Left(std::future::ready(Ok(ready))),
            None => {
                let id = self.viewer.id().ok_or("No selected photo")?;
                let provider = self.provider.clone().ok_or("Source services unavailable")?;
                let document = self.reader.accepted().map_err(|error| error.to_string())?;
                futures_util::future::Either::Right(
                    Request::new(&document, id, provider, None)
                        .map_err(|error| error.to_string())?
                        .prepare(self.viewer.gpu()),
                )
            }
        };

        Ok(Box::pin(async move {
            let photo = photo.await.map_err(|error| error.to_string())?;
            Ok(Context {
                source: photo.capture,
                reference: photo.reference,
                correction: correction.acquire().await?.into(),
            })
        }))
    }
}

impl Editor {
    pub(super) fn source_capture(&self) -> Capture {
        Capture::new(
            self.document.view().handle(),
            self.document.editing.reader(),
            self.source_provider(),
            self.document.correction.handle(self.correction_cache()),
        )
    }

    #[cfg(test)]
    pub(super) fn capture_source_context(
        &self,
    ) -> Result<impl Future<Output = Result<Context, String>> + use<>, String> {
        self.source_capture().capture()
    }

    pub(super) fn source_provider(&self) -> Option<Arc<dyn crate::source::SourceProvider>> {
        Some(self.document.acquisition.as_ref()?.photos.sources.clone())
    }

    #[cfg(test)]
    pub(super) fn source_context(&self) -> Option<Context> {
        let ready = self.document.view().loaded()?;
        let correction = self.correction();
        Some(Context {
            source: ready.capture,
            reference: ready.reference,
            correction: if correction.error().is_some() {
                Default::default()
            } else {
                correction
            },
        })
    }
}

pub(super) type Completion<'a> = Result<&'a NativePhoto, String>;

#[cfg(test)]
pub(super) fn acquire(
    document: &Document,
    id: crate::project::SourceId,
    sources: Arc<dyn source_loading::SourceProvider>,
) -> Result<impl Future<Output = Result<NativePhoto, Error>> + use<>, Error> {
    let source = document.project.source(id)?;
    Ok(Photos { sources }.acquire(
        document.source_path(id)?,
        document.photo_facts(source),
        &document.project.input,
        source.orientation,
        super::tests::fixture_evaluation(),
        &super::tests::fixture_gpu().1,
    ))
}

// Interpretation changes retire the view, not the physical request. Only an
// interested visit drives this future; abandoning the last one withdraws it.
type Physical = Shared<LocalBoxFuture<'static, Result<NativePhoto, Error>>>;

struct Request {
    physical: Physical,
    photos: Photos,
    facts: Arc<crate::photo_acquisition::PhotoFacts>,
    digital: bool,
}

impl Request {
    fn new(
        document: &Document,
        id: super::SourceId,
        sources: Arc<dyn source_loading::SourceProvider>,
        previous: Option<&State>,
    ) -> Result<Self, Error> {
        let source = document.project.source(id)?;
        let facts = document.photo_facts(source);
        let photos = Photos { sources };
        let physical = match previous.and_then(|state| state.reuse(&facts.file)) {
            Some(physical) => physical,
            None => photos
                .capture(document.source_path(id)?, facts.clone(), source.orientation)
                .boxed_local()
                .shared(),
        };
        Ok(Self {
            physical,
            photos,
            facts,
            digital: !document.project.input.is_negative(),
        })
    }

    async fn prepare(self, gpu: Option<super::GpuHandles>) -> Result<NativePhoto, Error> {
        let mut photo = self.physical.await?;
        // A retained capture may predate metering by this or another consumer.
        photo.reference = self.facts.reference.get().cloned();
        if self.digital && photo.reference.is_none() {
            let gpu =
                gpu.ok_or_else(|| Error::Gpu("Digital exposure services unavailable".into()))?;
            photo
                .ensure_reference(&self.photos, self.facts, &gpu.evaluation, &gpu.queue)
                .await?;
        }
        Ok(photo)
    }
}

#[derive(Default)]
pub(super) struct State {
    file: Option<source_loading::FileKey>,
    physical: Option<Physical>,
    task: Option<crate::application::Task<Option<NativePhoto>>>,
}

fn registered_file(document: &Document, id: super::SourceId) -> Option<source_loading::FileKey> {
    let source = document.project.source(id).ok()?;
    Some(document.photo_facts(source).file.clone())
}

impl State {
    pub(super) fn pending(&self) -> bool {
        self.task.as_ref().is_some_and(|task| task.get().is_none())
    }

    pub(super) fn loaded(&self) -> Option<&NativePhoto> {
        self.task.as_ref()?.get()?.as_ref()
    }

    pub(super) fn matches(&self, document: &Document, id: super::SourceId) -> bool {
        self.file == registered_file(document, id)
    }

    fn reuse(&self, file: &source_loading::FileKey) -> Option<Physical> {
        if self.file.as_ref()? != file {
            return None;
        }
        // A failed request holds no lease and must not prevent a later retry.
        self.physical
            .as_ref()
            .filter(|physical| !matches!(physical.peek(), Some(Err(_))))
            .cloned()
    }

    pub(super) fn start<'scope>(
        previous: Option<&Self>,
        document: &Document,
        id: super::SourceId,
        provider: Option<Arc<dyn source_loading::SourceProvider>>,
        gpu: Option<super::GpuHandles>,
        executor: &crate::application::Executor<'scope>,
        complete: impl FnOnce(Completion<'_>) + 'scope,
    ) -> Result<Self, Error> {
        let request = provider
            .ok_or_else(|| "Source services unavailable".to_owned())
            .and_then(|provider| {
                Request::new(document, id, provider, previous).map_err(|error| error.to_string())
            });
        let physical = request
            .as_ref()
            .ok()
            .map(|request| request.physical.clone());
        let repaint = executor.clone();
        let task = executor.spawn(async move {
            let started = std::time::Instant::now();
            let result = match request {
                Ok(request) => request
                    .prepare(gpu)
                    .await
                    .map_err(|error| error.to_string()),
                Err(error) => Err(error),
            };
            log::debug!(acquisition_seconds = started.elapsed().as_secs_f64(); "selected_source");
            let photo = match result {
                Ok(ready) => {
                    complete(Ok(&ready));
                    Some(ready)
                }
                Err(error) => {
                    complete(Err(error));
                    None
                }
            };
            repaint.request_repaint();
            photo
        });
        Ok(Self {
            file: registered_file(document, id),
            physical,
            task: Some(task.ok_or(Error::Cancelled)?),
        })
    }
}

#[cfg(test)]
impl State {
    pub(super) fn requested_file(&self) -> Option<&source_loading::FileKey> {
        self.file.as_ref()
    }

    pub(super) fn install(&mut self, photo: Option<NativePhoto>) {
        self.physical = None;
        self.task = photo.map(|photo| crate::application::Task::completed(Some(photo)));
    }

    pub(super) fn loaded_mut(&mut self) -> Option<&mut NativePhoto> {
        self.task.as_mut()?.get_mut()?.as_mut()
    }

    pub(super) fn take_loaded(&mut self) -> Option<NativePhoto> {
        self.physical = None;
        self.task.take()?.get_mut()?.take()
    }
}

impl Editor {
    pub(super) fn reconcile_source_visit(
        &mut self,
        selected: Option<crate::project::SourceId>,
        stage_changed: bool,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.view().id() != selected {
            self.activate_photo(selected, cx);
        } else if selected.is_some() && (stage_changed || !self.document.view().matches_source()) {
            self.reinterpret_photo_source(cx);
        }
    }

    pub(super) fn activate_photo(
        &mut self,
        selected: Option<crate::project::SourceId>,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.view().id() == selected {
            return;
        }
        let Some(selected) = selected else {
            self.set_view_mode(super::viewer_ui::Mode::Photo);
            self.clear_photo();
            let document = self.document.accepted();
            self.document
                .roll_selection
                .reconcile(&document.project, None);
            self.document.thumbnails.clear_visible();

            self.status
                .set("No photos in this roll. Add scans to continue.");
            return;
        };
        self.load_photo(selected, cx);
    }

    pub(super) fn browse_photo(
        &mut self,
        selected: crate::project::SourceId,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.view().id() == Some(selected) {
            return;
        }
        self.activate_photo(Some(selected), cx);
        self.document.view().fit();
        self.document.view().set_source(
            !self.document.accepted().project.input.ready() || self.correction().error().is_some(),
        );
    }

    fn load_photo(&mut self, selected: crate::project::SourceId, cx: &UiContext<'_, Self>) {
        let started = std::time::Instant::now();
        let viewport = self.document.view().viewport();
        let document = self.document.accepted();
        self.document
            .roll_selection
            .reconcile(&document.project, Some(selected));

        self.status.set(
            document
                .project
                .source(selected)
                .ok()
                .and_then(|source| source.path.file_name())
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        );

        self.start_source_acquisition(selected, cx);
        self.document.view().set_viewport(viewport);
        if !self.document.view().loading() {
            return;
        }
        self.set_selection_timing(Some(Arc::new(SelectionTiming::new(
            Some(selected),
            started,
        ))));

        log::debug!(
            source_id = selected.0,
            cache_hit = self.document.view().pending_proxy().is_some(),
            boundary = "admission",
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.;
            "selected_switch"
        );
    }

    pub(super) fn reinterpret_photo_source(&mut self, cx: &UiContext<'_, Self>) {
        if let Some(id) = self.document.view().id() {
            self.start_source_acquisition(id, cx);
        } else {
            self.clear_photo();
        }
    }

    fn clear_photo(&mut self) {
        self.begin_visit(None);
    }

    pub(super) fn start_source_acquisition(
        &mut self,
        source: crate::project::SourceId,
        cx: &UiContext<'_, Self>,
    ) {
        let activity = self
            .activities
            .start(ActivityOptions::new("Loading photo…"));
        let arrival = cx.clone();
        self.canvas_frame = Default::default();
        let result = self.document.select(source, &cx.executor(), move |result| {
            drop(activity);
            arrival.update(|editor| editor.source_arrived(result));
        });
        if result.is_err() {
            self.status.set("Application stopped");
        }
    }

    #[cfg(test)]
    fn source_result(&mut self, result: Result<NativePhoto, String>) {
        self.source_arrived(result.as_ref().map_err(Clone::clone));
        self.document.view().set_loaded(result.ok());
    }

    fn source_arrived(&mut self, result: Completion<'_>) {
        let source = self.document.view().id().map(|source| source.0);
        if let Some(timing) = &self.document.visit.selection_timing {
            log::debug!(
                source_id = source,
                success = result.is_ok(),
                boundary = "source_ready",
                elapsed_ms = timing.started.elapsed().as_secs_f64() * 1000.;
                "selected_switch"
            );
        }

        match result {
            Ok(ready) => {
                log::info!(
                    source_id = source,
                    width = ready.area().width,
                    height = ready.area().height;
                    "source_ready"
                );

                self.status.set(format!(
                    "{} • {} × {}",
                    ready
                        .key
                        .path()
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    ready.area().width,
                    ready.area().height
                ));
                if let Some(notice) = self.document.visit.return_notice.take() {
                    self.status.set(notice);
                }
            }
            Err(error) => {
                log::warn!(
                    source_id = source,
                    error = error.as_str();
                    "source_load_failed"
                );

                self.set_selection_timing(None);
                self.status.set(error);
            }
        }
    }
}
