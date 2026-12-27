use super::*;
use canvas::preview::PaintStage;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) struct SelectionTiming {
    pub source: Option<SourceId>,
    pub started: std::time::Instant,
    pending_painted: AtomicBool,
    ready_painted: AtomicBool,
}

impl SelectionTiming {
    #[cfg(test)]
    pub(super) fn pending_was_painted(&self) -> bool {
        self.pending_painted.load(Ordering::Relaxed)
    }

    #[cfg(test)]
    pub(super) fn ready_was_painted(&self) -> bool {
        self.ready_painted.load(Ordering::Relaxed)
    }

    pub fn new(source: Option<SourceId>, started: std::time::Instant) -> Self {
        Self {
            source,
            started,
            pending_painted: AtomicBool::new(false),
            ready_painted: AtomicBool::new(false),
        }
    }

    pub(super) fn painted(&self, stage: PaintStage) {
        let (painted, label) = match stage {
            PaintStage::CachedProxy => (&self.pending_painted, "pending"),
            PaintStage::Ready => (&self.ready_painted, "ready"),
        };
        if !painted.swap(true, Ordering::Relaxed) {
            log::debug!(
                source_id = self.source.map(|source| source.0),
                stage = label,
                boundary = "paint_callback",
                elapsed_ms = self.started.elapsed().as_secs_f64() * 1000.;
                "selected_switch"
            );
        }
    }
}

impl Editor {
    pub(super) fn set_selection_timing(&mut self, timing: Option<Arc<SelectionTiming>>) {
        self.document.view().observe_paint(
            timing
                .clone()
                .map(|timing| move |stage| timing.painted(stage)),
        );
        self.document.visit_mut().selection_timing = timing;
    }
}
