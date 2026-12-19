use super::cache_limits::CacheLimits;
pub(super) use crate::sys::MemoryPressure as Pressure;

pub(super) fn allowance(bytes: usize, pressure: Pressure) -> usize {
    match pressure {
        Pressure::Normal => bytes,
        Pressure::Warning => bytes / 2,
        Pressure::Critical => 0,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CacheBudgets {
    pub sources: usize,
    pub images: usize,
    pub pressure: Pressure,
}

impl CacheBudgets {
    pub fn new(limits: CacheLimits, pressure: Pressure) -> Self {
        let bytes = |limit| allowance(usize::try_from(limit).unwrap_or(usize::MAX), pressure);
        Self {
            sources: bytes(limits.cpu_bytes),
            images: bytes(limits.gpu_bytes),
            pressure,
        }
    }

    #[cfg(test)]
    pub fn for_memory(bytes: u64, pressure: Pressure) -> Self {
        Self::new(
            super::cache_limits::Hardware {
                ram_bytes: Some(bytes),
                gpu: crate::sys::GpuMemory::Unified,
            }
            .defaults(),
            pressure,
        )
    }
}

/// Compose the concrete stores' optional allowances; active consumers keep their leases.
pub(super) fn apply_budgets(
    budgets: CacheBudgets,
    sources: &crate::source::SourceCache,
    thumbnails: &mut super::Thumbnails,
    evaluation: Option<&crate::evaluation::Context>,
) {
    sources.set_budget(budgets.sources as u64);
    thumbnails.apply_pressure(budgets.pressure);
    if let Some(evaluation) = evaluation {
        evaluation.set_retention_limit(budgets.images as u64);
    }
}

impl super::Editor {
    pub(super) fn cache_limits(&self) -> CacheLimits {
        self.preferences
            .cache_limits
            .expect("initialized cache preferences")
    }

    pub(super) fn set_cache_limits(&mut self, limits: CacheLimits) {
        self.preferences.cache_limits = Some(limits);
        self.apply_cache_budgets();
    }

    pub(super) fn cache_budgets(&self) -> CacheBudgets {
        CacheBudgets::new(self.cache_limits(), self.memory_pressure)
    }

    pub(super) fn apply_cache_budgets(&mut self) {
        let budgets = self.cache_budgets();
        if let Some(renderer) = &self.display.renderer {
            renderer.set_look_retention(self.memory_pressure != Pressure::Critical);
        }
        let sources = self.document.cache.clone();
        let evaluation = self.gpu.as_ref().map(|gpu| &gpu.evaluation);
        apply_budgets(budgets, &sources, &mut self.document.thumbnails, evaluation);
    }

    fn apply_memory_pressure(
        &mut self,
        pressure: Pressure,
        cx: &crate::application::UiContext<'_, Self>,
    ) {
        self.memory_pressure = pressure;
        self.apply_cache_budgets();
        self.advance_thumbnail_demand(cx);
    }

    /// Start once at application construction; the task survives document and viewing changes.
    pub fn start_memory_watch(&mut self, cx: &crate::application::UiContext<'_, Self>) {
        if self.memory_watch.is_some() {
            return;
        }
        let (send, receive) = futures_channel::mpsc::unbounded();
        let watch = crate::sys::MemoryPressureWatch::observe(move |pressure| {
            let _ = send.unbounded_send(pressure);
        });
        self.memory_watch = cx.spawn(move |cx| async move {
            let _watch = watch;
            cx.update(|editor| editor.apply_memory_pressure(crate::sys::memory_pressure(), &cx));
            pressure_changes(receive, cx).await;
        });
    }
}

async fn pressure_changes(
    mut receive: futures_channel::mpsc::UnboundedReceiver<Pressure>,
    cx: crate::application::UiContext<'_, super::Editor>,
) {
    use futures_util::StreamExt;
    while let Some(pressure) = receive.next().await {
        if cx
            .update(|editor| editor.apply_memory_pressure(pressure, &cx))
            .is_none()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests;
