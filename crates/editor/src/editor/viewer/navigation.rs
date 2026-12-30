use super::{Gesture, PhotoView, SourceId, Viewer, source};
use crate::editor::{ActivityOptions, SelectionTiming, context::Context, status};
use std::{sync::Arc, time::Instant};

pub(in crate::editor) enum Navigation {
    Browse(SourceId),
    Select(usize, Gesture),
    Step(isize),
    AfterRemoval(usize),
    Restore {
        photo: Option<SourceId>,
        previous_index: usize,
        stage_changed: bool,
    },
    #[cfg(test)]
    Clear,
}

impl Viewer {
    pub(in crate::editor) fn select_active_only(&mut self) {
        self.selection.only(self.selection.active());
    }

    /// Returns whether the canvas belongs to a new visit. The visit is in place
    /// on return, even if acquisition could not be scheduled.
    pub(in crate::editor) fn navigate(&mut self, navigation: Navigation, cx: &Context<'_>) -> bool {
        let Ok(document) = self.shared.reader.accepted() else {
            return false;
        };
        let roll = &document.project;
        let before = self.selection.active();
        let restoring = matches!(navigation, Navigation::Restore { .. });
        match navigation {
            Navigation::Browse(id) => self.selection.activate(id),
            Navigation::Select(index, gesture) => self.selection.select(roll, index, gesture),
            Navigation::Step(step) => self.selection.step(roll, step),
            Navigation::AfterRemoval(index) => self.selection.after_removal(roll, index),
            Navigation::Restore {
                photo,
                previous_index,
                stage_changed,
            } => {
                self.selection.restore(roll, photo, previous_index);
                if self.selection.active() == before
                    && before.is_some()
                    && (stage_changed || !self.view().matches_source())
                {
                    self.restart(cx);
                    return true;
                }
            }
            #[cfg(test)]
            Navigation::Clear => self.selection.only(None),
        }
        if self.selection.active() == before {
            return false;
        }

        let started = Instant::now();
        let viewport = self.view().viewport();
        let Some(id) = self.selection.active() else {
            self.replace_visit();
            return true;
        };
        cx.status(
            roll.source(id)
                .ok()
                .and_then(|source| source.path.file_name())
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned()),
        );
        self.restart(cx);
        let view = self.view();
        if view.loading() {
            view.record_switch(id, started);
        }
        view.set_viewport(viewport);
        if !restoring {
            view.fit();
            view.set_source(!roll.input.ready() || self.correction_failed());
        }
        true
    }

    fn correction_failed(&self) -> bool {
        let Ok(project) = self.shared.reader.effective() else {
            return false;
        };
        self.measurements
            .current()
            .correction
            .resolve(project.input.flat_field())
            .is_ok_and(|map| map.error().is_some())
    }

    pub(in crate::editor) fn restart(&mut self, cx: &Context<'_>) {
        // Keep the old lease through admission: releasing it first can evict
        // the next resident hit. A new interpretation can reuse physical work.
        let previous = self.replace_visit();
        if self.selection.active().is_none() {
            return;
        }
        let activity = cx.activity(ActivityOptions::new("Loading photo…"));
        let status = cx.status_handle();
        let result = self
            .view()
            .start(previous.view(), &cx.executor(), move |view, result| {
                drop(activity);
                view.source_arrived(result, &status);
            });
        if result.is_err() {
            cx.status("Application stopped");
        }
    }
}

impl PhotoView {
    fn record_switch(&self, id: SourceId, started: Instant) {
        self.set_selection_timing(Some(Arc::new(SelectionTiming::new(Some(id), started))));
        log::debug!(
            source_id = id.0,
            cache_hit = self.pending_proxy().is_some(),
            boundary = "admission",
            elapsed_ms = started.elapsed().as_secs_f64() * 1000.;
            "selected_switch"
        );
    }

    pub(in crate::editor) fn set_selection_timing(&self, timing: Option<Arc<SelectionTiming>>) {
        self.0.visit.borrow_mut().timing = timing;
    }

    pub(in crate::editor) fn selection_timing(&self) -> Option<Arc<SelectionTiming>> {
        self.0.visit.borrow().timing.clone()
    }

    pub(in crate::editor) fn source_arrived(
        &self,
        result: source::Completion<'_>,
        status: &status::Handle,
    ) {
        let source = self.id().map(|source| source.0);
        if let Some(timing) = self.selection_timing() {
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

                status.set(format!(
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
            }
            Err(error) => {
                log::warn!(
                    source_id = source,
                    error = error.as_str();
                    "source_load_failed"
                );

                self.set_selection_timing(None);
                status.set(error);
            }
        }
    }
}
