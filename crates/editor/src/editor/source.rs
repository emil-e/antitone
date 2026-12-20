//! Explicit source acquisition and preparation. Each consumer leases immutable
//! development and carries its own correction; no selected-source slot is needed.
use super::{
    ActivityOptions, Document, Editor, NativePhoto, SelectionTiming, UiContext, source_loading,
};
use crate::{Error, photo_acquisition::Photos, scan::DevelopedSource};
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
    pub source: Arc<DevelopedSource>,
    pub reference: Option<crate::exposure_reference::ReferenceExposure>,
    pub correction: super::correction::Resources,
}

/// Resolve the current photograph and correction together at submission.
/// Only the returned work retains the captured inputs across awaits.
pub(super) struct Capture {
    viewer: super::viewer::Handle,
    reader: super::editing::session::Reader,
    provider: Option<Arc<dyn source_loading::SourceProvider>>,
    correction: super::correction::Handle,
}

impl Capture {
    pub(super) fn capture(
        &self,
    ) -> Result<impl Future<Output = Result<Context, String>> + use<>, String> {
        let project = self.reader.effective().map_err(|error| error.to_string())?;
        let correction = self.correction.resolve(project.input.flat_field())?;
        let photo = match self.viewer.loaded() {
            Some(ready) => {
                futures_util::future::Either::Left(std::future::ready(Ok((ready, None))))
            }
            None => {
                let id = self.viewer.id().ok_or("No selected photo")?;
                let provider = self.provider.clone().ok_or("Source services unavailable")?;
                let document = self.reader.accepted().map_err(|error| error.to_string())?;
                futures_util::future::Either::Right(
                    acquire(&document, id, provider).map_err(|error| error.to_string())?,
                )
            }
        };

        Ok(Box::pin(async move {
            let (photo, _) = photo.await.map_err(|error| error.to_string())?;
            Ok(Context {
                source: photo.developed,
                reference: photo.reference,
                correction: correction.acquire().await?.into(),
            })
        }))
    }
}

impl Editor {
    pub(super) fn source_capture(&self) -> Capture {
        Capture {
            viewer: self.document.viewer.handle(),
            reader: self.document.editing.reader(),
            provider: self.source_provider(),
            correction: self.document.correction.handle(self.correction_cache()),
        }
    }

    pub(super) fn capture_source_context(
        &self,
    ) -> Result<impl Future<Output = Result<Context, String>> + use<>, String> {
        self.source_capture().capture()
    }

    pub(super) fn source_provider(&self) -> Option<Arc<dyn crate::source::SourceProvider>> {
        Some(self.document.cache.provider(self.source_backend.clone()?))
    }

    #[cfg(test)]
    pub(super) fn source_context(&self) -> Option<Context> {
        let ready = self.document.viewer.loaded()?;
        let correction = self.correction();
        Some(Context {
            source: ready.developed,
            reference: ready.reference,
            correction: if correction.error().is_some() {
                Default::default()
            } else {
                correction
            },
        })
    }
}

pub(super) type Completion<'a> =
    Result<(&'a NativePhoto, Option<Arc<crate::scan::CameraPixels>>), String>;
type NativeResult = Result<(NativePhoto, Option<Arc<crate::scan::CameraPixels>>), Error>;

pub(super) fn acquire(
    document: &Document,
    id: crate::project::SourceId,
    sources: Arc<dyn source_loading::SourceProvider>,
) -> Result<impl Future<Output = NativeResult> + use<>, Error> {
    let source = document.project.source(id)?;
    Ok(Photos { sources }.acquire(
        document.source_path(id)?,
        document.photo_facts(source),
        &document.project.input,
        source.orientation,
    ))
}

#[derive(Clone, Debug, PartialEq)]
struct Demand {
    file: source_loading::FileKey,
    development: source_loading::DevelopmentRequest,
}

#[derive(Default)]
pub(super) struct State {
    demand: Option<Demand>,
    task: Option<crate::application::Task<Option<NativePhoto>>>,
}

fn demand(document: &Document, id: super::SourceId) -> Option<Demand> {
    let source = document.project.source(id).ok()?;
    Some(Demand {
        file: document.photo_facts(source).file.clone(),
        development: crate::photo_acquisition::development_request(&document.project.input),
    })
}

impl State {
    pub(super) fn pending(&self) -> bool {
        self.task.as_ref().is_some_and(|task| task.get().is_none())
    }

    pub(super) fn loaded(&self) -> Option<&NativePhoto> {
        self.task.as_ref()?.get()?.as_ref()
    }

    pub(super) fn matches(&self, document: &Document, id: super::SourceId) -> bool {
        self.demand == demand(document, id)
    }

    pub(super) fn start<'scope>(
        document: &Document,
        id: super::SourceId,
        provider: Option<Arc<dyn source_loading::SourceProvider>>,
        executor: &crate::application::Executor<'scope>,
        complete: impl FnOnce(Completion<'_>) + 'scope,
    ) -> Result<Self, Error> {
        let load = provider
            .ok_or_else(|| "Source services unavailable".to_owned())
            .and_then(|provider| {
                acquire(document, id, provider).map_err(|error| error.to_string())
            });
        let repaint = executor.clone();
        let task = executor.spawn(async move {
            let started = std::time::Instant::now();
            let result = match load {
                Ok(load) => load.await.map_err(|error| error.to_string()),
                Err(error) => Err(error),
            };
            log::debug!(development_seconds = started.elapsed().as_secs_f64(); "selected_source");
            let photo = match result {
                Ok((ready, proxy)) => {
                    complete(Ok((&ready, proxy)));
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
            demand: demand(document, id),
            task: Some(task.ok_or(Error::Cancelled)?),
        })
    }
}

#[cfg(test)]
impl State {
    pub(super) fn requested_file(&self) -> Option<&source_loading::FileKey> {
        self.demand.as_ref().map(|demand| &demand.file)
    }

    pub(super) fn install(&mut self, photo: Option<NativePhoto>) {
        self.task = photo.map(|photo| crate::application::Task::completed(Some(photo)));
    }

    pub(super) fn loaded_mut(&mut self) -> Option<&mut NativePhoto> {
        self.task.as_mut()?.get_mut()?.as_mut()
    }

    pub(super) fn take_loaded(&mut self) -> Option<NativePhoto> {
        self.task.take()?.get_mut()?.take()
    }
}

impl Editor {
    pub(super) fn reconcile_source_visit(
        &mut self,
        selected: Option<crate::project::SourceId>,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.viewer.id() != selected {
            self.activate_photo(selected, cx);
        } else if selected.is_some() && !self.document.viewer.matches_source() {
            self.reload_photo(cx);
        }
    }

    pub(super) fn activate_photo(
        &mut self,
        selected: Option<crate::project::SourceId>,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.viewer.id() == selected {
            return;
        }
        let Some(selected) = selected else {
            self.set_view_mode(super::viewer_ui::Mode::Photo);
            self.clear_photo();
            let document = self.document.accepted();
            self.document
                .roll_selection
                .reconcile(&document.project, None);
            self.document.thumbnails.release_selected();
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
        if self.document.viewer.id() == Some(selected) {
            return;
        }
        self.activate_photo(Some(selected), cx);
        self.document.viewer.fit();
        self.document.source =
            !self.document.accepted().project.input.ready() || self.correction().error().is_some();
    }

    fn load_photo(&mut self, selected: crate::project::SourceId, cx: &UiContext<'_, Self>) {
        let started = std::time::Instant::now();
        let viewport = self.document.viewer.viewport();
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
        self.document.viewer.set_viewport(viewport);
        if !self.document.viewer.loading() {
            return;
        }
        self.document.visit.selection_timing =
            Some(Arc::new(SelectionTiming::new(Some(selected), started)));

        log::debug!(
            source_id = selected.0,
            cache_hit = self.document.visit.pending_preview.is_some(),
            boundary = "admission",
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.;
            "selected_switch"
        );
    }

    pub(super) fn reload_photo(&mut self, cx: &UiContext<'_, Self>) {
        if let Some(id) = self.document.viewer.id() {
            self.start_source_acquisition(id, cx);
        } else {
            self.clear_photo();
        }
    }

    fn clear_photo(&mut self) {
        self.document.viewer.reset(None);
        self.begin_visit();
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
        let cache = cx.clone();
        let result = self.document.viewer.select(
            source,
            self.source_provider(),
            &cx.executor(),
            move |result| {
                drop(activity);
                arrival
                    .update(|editor| editor.source_arrived(result))
                    .flatten()
            },
            move |key, pixels| {
                cache.update(|editor| editor.document.thumbnails.seed_proxy(key, pixels));
            },
        );
        self.begin_visit();
        if result.is_ok() {
            self.document.visit.preview_lookup = self.request_selected_preview(source, cx);
        } else {
            self.status.set("Application stopped");
        }
    }

    #[cfg(test)]
    fn source_result(&mut self, result: Result<NativePhoto, String>) {
        self.source_arrived(result.as_ref().map_err(Clone::clone));
        self.document.viewer.set_loaded(result.ok());
    }

    fn source_arrived(
        &mut self,
        result: Result<&NativePhoto, String>,
    ) -> Option<crate::rendering::preview::GpuProxy> {
        let source = self.document.viewer.id().map(|source| source.0);
        self.document.visit.preview_lookup = None;

        if result.is_err() {
            self.document.visit.pending_preview = None;
        }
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
                self.validate_pending_preview();
                self.document
                    .visit
                    .pending_preview
                    .as_ref()
                    .map(|p| p.proxy.clone())
            }
            Err(error) => {
                log::warn!(
                    source_id = source,
                    error = error.as_str();
                    "source_load_failed"
                );

                self.document.visit.selection_timing = None;
                self.status.set(error);
                None
            }
        }
    }
}
