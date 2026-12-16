//! Explicit source acquisition and preparation. Each consumer leases immutable
//! development and carries its own correction; no selected-source slot is needed.
use super::{
    ActivityOptions, Document, Editor, NativePhoto, SelectionTiming, UiContext, source_loading,
};
use crate::{Error, scan::DevelopedSource};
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

impl Editor {
    pub(super) fn selected_area(&self) -> Option<crate::raw::Rect> {
        let area = self
            .document
            .visit
            .canvas
            .ready
            .as_ref()
            .map(NativePhoto::area)
            .or_else(|| {
                self.document
                    .source_area(self.document.visit.current_source?)
                    .ok()
            })?;
        self.normal_canvas_composition(area).ok()?;
        Some(area)
    }

    pub(super) fn capture_source_context(
        &self,
    ) -> Result<impl Future<Output = Result<Context, String>> + use<>, String> {
        let correction = self.correction();
        let photo = match &self.active_canvas().input.ready {
            Some(ready) => {
                futures_util::future::Either::Left(std::future::ready(Ok((ready.clone(), None))))
            }
            None => {
                let id = self
                    .document
                    .visit
                    .current_source
                    .ok_or("No selected photo")?;
                let provider = self
                    .source_provider()
                    .ok_or("Source services unavailable")?;
                futures_util::future::Either::Right(
                    acquire(&self.document, id, provider).map_err(|error| error.to_string())?,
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

    pub(super) fn source_provider(&self) -> Option<Arc<dyn crate::source::SourceProvider>> {
        self.source_services
            .as_ref()
            .map(|services| services.provider(Some(self.document.cache.clone())))
            .or_else(|| {
                self.developments
                    .as_ref()
                    .map(|loader| loader.provider(Some(self.document.cache.clone())))
            })
    }

    pub(super) fn source_context(&self) -> Option<Context> {
        let ready = self.document.visit.canvas.ready.as_ref()?;
        let correction = self.correction();
        Some(Context {
            source: ready.developed.clone(),
            reference: ready.reference.clone(),
            correction: if correction.error().is_some() {
                Default::default()
            } else {
                correction
            },
        })
    }
}

impl PartialEq for Context {
    fn eq(&self, other: &Self) -> bool {
        self.source.identity() == other.source.identity()
            && self.reference == other.reference
            && self.correction.map() == other.correction.map()
    }
}

type NativeResult = Result<(NativePhoto, Option<Arc<crate::scan::CameraPixels>>), Error>;

pub(super) fn acquire(
    document: &Document,
    id: crate::project::SourceId,
    provider: Arc<dyn source_loading::SourceProvider>,
) -> Result<impl Future<Output = NativeResult> + use<>, Error> {
    let source = document.project.source(id)?;
    Ok(crate::photo_acquisition::acquire(
        provider,
        document.source_path(id)?,
        document.photo_facts(source),
        &document.project.input,
        source.orientation,
    ))
}

#[derive(Clone)]
pub(super) struct Services {
    pub sources: Arc<dyn crate::source::SourceProvider>,
    pub evaluation: crate::evaluation::Context,
    #[cfg(test)]
    pub looks: Arc<crate::photographic::stages::look::Looks>,
    pub display: Arc<crate::rendering::preview::PreviewRenderer>,
    pub device: wgpu::Device,
    pub queue: crate::gpu::submission::Queue,
}

impl Services {
    #[cfg(test)]
    pub fn fixture(
        developments: source_loading::SourceLoader,
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        resources: &crate::editor::display::DisplayFixture,
    ) -> Self {
        Self::fixture_with_provider(developments.provider(None), device, queue, resources)
    }

    #[cfg(test)]
    pub fn fixture_with_provider(
        sources: Arc<dyn crate::source::SourceProvider>,
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        resources: &crate::editor::display::DisplayFixture,
    ) -> Self {
        Self {
            sources,
            evaluation: resources.evaluation().clone(),
            looks: resources.looks().clone(),
            display: resources.renderer(queue),
            device: device.clone(),
            queue: queue.clone(),
        }
    }

    #[cfg(test)]
    pub fn render_fixture(&self) -> Result<Arc<crate::render_fixture::RenderFixture>, Error> {
        Ok(Arc::new(crate::render_fixture::RenderFixture {
            evaluation: self.evaluation.clone(),
            looks: self.looks.clone(),
            drt: self.display.targets()?,
        }))
    }

    pub fn provider(
        &self,
        cache: Option<Arc<crate::source::SourceCache>>,
    ) -> Arc<dyn crate::source::SourceProvider> {
        match cache {
            Some(cache) => cache.provider(self.sources.clone()),
            None => self.sources.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Demand {
    file: source_loading::FileKey,
    development: source_loading::DevelopmentRequest,
}

#[derive(Default)]
pub(super) struct State {
    // The visit keeps its requested source even when the acquisition fails.
    demand: Option<Demand>,
    task: Option<crate::application::Task<()>>,
}

impl State {
    pub fn pending(&self) -> bool {
        self.task.is_some()
    }

    #[cfg(test)]
    pub(super) fn requested_file(&self) -> Option<&source_loading::FileKey> {
        self.demand.as_ref().map(|demand| &demand.file)
    }
}

impl Editor {
    fn source_demand(&self, id: crate::project::SourceId) -> Option<Demand> {
        let source = self.document.project.source(id).ok()?;
        Some(Demand {
            file: self.document.photo_facts(source).file.clone(),
            development: crate::photo_acquisition::development_request(
                &self.document.project.input,
            ),
        })
    }

    pub(super) fn reconcile_source_visit(
        &mut self,
        selected: Option<crate::project::SourceId>,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.visit.current_source != selected {
            self.activate_photo(selected, cx);
        } else if let Some(id) = selected
            && self.document.visit.source.demand != self.source_demand(id)
        {
            self.reinterpret_photo();
            self.start_source_acquisition(id, cx);
        }
    }

    pub(super) fn activate_photo(
        &mut self,
        selected: Option<crate::project::SourceId>,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.visit.current_source == selected {
            return;
        }
        let Some(selected) = selected else {
            self.set_view_mode(super::viewer_ui::Mode::Photo);
            self.document.visit.working_view.clear();
            self.replace_photo_scope(None);
            self.document
                .roll_selection
                .reconcile(&self.document.state.project, None);
            self.document.thumbnails.release_selected();
            self.document.thumbnails.clear_visible();
            self.document.visit.canvas.viewport.fit();
            self.status = "No photos in this roll. Add scans to continue.".into();
            return;
        };
        self.load_photo(selected, cx);
    }

    pub(super) fn browse_photo(
        &mut self,
        selected: crate::project::SourceId,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.visit.current_source == Some(selected) {
            return;
        }
        self.activate_photo(Some(selected), cx);
        self.document.visit.canvas.viewport.fit();
        self.document.source =
            !self.document.project.input.ready() || self.correction().error().is_some();
    }

    fn load_photo(&mut self, selected: crate::project::SourceId, cx: &UiContext<'_, Self>) {
        let started = std::time::Instant::now();
        self.replace_photo_scope(Some(selected));
        self.document.roll_selection.reconcile(
            &self.document.state.project,
            self.document.visit.current_source,
        );
        self.document.visit.canvas.last_layout = None;
        self.document.export.form = None;
        #[cfg(test)]
        {
            self.document.export.summary = None;
        }
        self.document.visit.return_notice = None;
        self.document.visit.canvas.ready = None;
        self.document.visit.canvas.selection_timing =
            Some(Arc::new(SelectionTiming::new(Some(selected), started)));
        self.status = self
            .document
            .project
            .source(selected)
            .ok()
            .and_then(|source| source.path.file_name())
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());

        self.start_source_acquisition(selected, cx);

        match self
            .document
            .thumbnails
            .selected_preview(&self.document.state, selected)
        {
            Ok(preview) => {
                log::debug!(source_id = selected.0, cache_hit = preview.is_some(), boundary = "admission", elapsed_ms = started.elapsed().as_secs_f64() * 1000.; "selected_switch");
                self.document.visit.pending_preview = preview;
            }
            Err(error) => {
                log::debug!(source_id = selected.0, error = error.to_string().as_str(); "selected_preview_unavailable")
            }
        }
    }

    pub(super) fn start_source_acquisition(
        &mut self,
        source: crate::project::SourceId,
        cx: &UiContext<'_, Self>,
    ) {
        self.document.visit.source.demand = self.source_demand(source);
        let load = self
            .source_provider()
            .ok_or("Source services unavailable".to_owned())
            .and_then(|provider| {
                acquire(&self.document, source, provider).map_err(|error| error.to_string())
            });
        let activity = self
            .activities
            .start(ActivityOptions::new("Loading photo…"));
        let Some(task) = cx.spawn(move |cx| async move {
            let started = std::time::Instant::now();
            let result = match load {
                Ok(load) => load.await.map_err(|error| error.to_string()),
                Err(error) => Err(error),
            };
            log::debug!(
                development_seconds = started.elapsed().as_secs_f64();
                "selected_source"
            );
            drop(activity);
            cx.update(|editor| match result {
                Ok((ready, camera_proxy)) => {
                    if let Some(proxy) = camera_proxy {
                        editor
                            .document
                            .thumbnails
                            .seed_proxy(ready.key.clone(), proxy);
                    }
                    editor.source_result(Ok(ready));
                    editor.prepare_selected_proxy(&cx);
                }
                Err(error) => editor.source_result(Err(error)),
            });
        }) else {
            self.source_result(Err("Application stopped".into()));
            return;
        };
        self.document.visit.source.task = Some(task);
    }

    fn source_result(&mut self, result: Result<NativePhoto, String>) {
        let source = self.document.visit.current_source.map(|source| source.0);
        self.document.visit.source.task = None;

        if result.is_err() {
            self.document.visit.pending_preview = None;
        }
        if let Some(timing) = &self.document.visit.canvas.selection_timing {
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

                self.status = format!(
                    "{} • {} × {}",
                    ready
                        .key
                        .path()
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy(),
                    ready.area().width,
                    ready.area().height
                );
                if let Some(notice) = self.document.visit.return_notice.take() {
                    self.status = notice;
                }
                self.document.visit.canvas.ready = Some(ready);
            }
            Err(error) => {
                log::warn!(
                    source_id = source,
                    error = error.as_str();
                    "source_load_failed"
                );

                self.document.visit.canvas.selection_timing = None;
                self.status = error;
            }
        }
    }
}
