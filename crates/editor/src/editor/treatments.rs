use super::*;
use crate::colour_treatments::LutAsset;
use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    sync::atomic::{AtomicBool, Ordering},
};

mod lut;
mod reproduction;

#[derive(Default)]
pub(super) struct LutState {
    picker: Option<crate::application::Task<()>>,
    pub pending: Option<Operation>,
}

#[cfg(test)]
use lut::loaded_lut_labels;

#[cfg(test)]
mod reproduction_tests;
#[cfg(test)]
mod snapshot_tests;
#[cfg(test)]
pub(super) mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transition_tests;
#[cfg(test)]
mod workflow_tests;

pub(super) enum Source {
    Imported(PathBuf),
    Loaded(Arc<LutAsset>),
}

#[derive(Default)]
pub(super) struct Session {
    pub loaded: Vec<Arc<LutAsset>>,
    #[cfg(test)]
    prepared: Option<PreparedObserver>,
}

pub(super) struct Operation {
    #[cfg(test)]
    pub activity: ActivityReporter,
    _task: crate::application::Task<()>,
}

#[cfg(test)]
type PreparedObserver = Arc<dyn Fn(bool, crate::cancellation::Cancellation) + Send + Sync>;

fn prepare_asset(
    source: Source,
    cancel: &AtomicBool,
    limits: &wgpu::Limits,
) -> Result<Option<Arc<LutAsset>>, Error> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let asset = match source {
        Source::Loaded(asset) => asset,
        Source::Imported(path) => {
            let file = File::open(&path).map_err(crate::colour_treatments::failure)?;
            let mut bytes = Vec::new();
            file.take(crate::colour_treatments::MAX_IMPORT_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .map_err(crate::colour_treatments::failure)?;
            if bytes.len() > crate::colour_treatments::MAX_IMPORT_BYTES {
                return Err(crate::colour_treatments::failure(
                    "LUT file exceeds the import budget",
                ));
            }
            if cancel.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let text = std::str::from_utf8(&bytes).map_err(crate::colour_treatments::failure)?;
            let name = path
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("Imported LUT");
            Arc::new(LutAsset::import_cube(text, name)?)
        }
    };
    if cancel.load(Ordering::Relaxed) {
        Ok(None)
    } else {
        crate::photographic::stages::look::Lut::require_limits(limits, asset.lut())?;
        Ok(Some(asset))
    }
}

impl Editor {
    fn treatment_request_allowed(&self) -> bool {
        !self.workspace_input.is_blocked()
    }

    pub(super) fn colour_treatment_controls(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        lead: ui::SectionLead,
    ) {
        self.imported_lut_controls(ui, cx, lead);
        self.reproduction_controls(ui);
    }

    pub(super) fn select_treatment(&mut self, source: Source, cx: &UiContext<'_, Self>) {
        if !self.treatment_request_allowed() {
            return;
        }

        self.document.lut.pending = None;
        let activity = self
            .activities
            .start(ActivityOptions::new("Preparing LUT…").cancellable(
                "Cancel LUT preparation",
                "Cancelling LUT preparation…",
                crate::cancellation::Cancellation::default(),
            ));
        let limits = self
            .gpu
            .as_ref()
            .map(|gpu| gpu.evaluation.device().limits());
        #[cfg(test)]
        let reporter = activity.reporter();
        #[cfg(test)]
        let prepared = self.treatments.prepared.clone();

        let task = cx.spawn(move |cx| async move {
            let work = async move {
                let limits = limits.ok_or_else(|| "LUT services unavailable".to_owned())?;
                crate::background::run(move |cancelled| {
                    let result = prepare_asset(source, &cancelled.flag(), &limits);
                    #[cfg(test)]
                    if let Some(observe) = prepared {
                        observe(matches!(&result, Ok(Some(_))), cancelled);
                    }
                    result
                })
                .await
                .map_err(|_| "LUT preparation worker panicked".to_owned())?
                .map_err(|error| error.to_string())
            };
            let cancel = async {
                activity.cancelled().await;
                Ok(None)
            };
            let result = futures_lite::future::or(cancel, work).await;
            drop(activity);
            cx.update(|editor| {
                editor.document.lut.pending = None;
                match result {
                    Ok(Some(asset)) => editor.set_lut(Some(asset)),
                    Ok(None) => editor.status.set("LUT preparation cancelled"),
                    Err(message) => editor.treatment_failed(message),
                }
            });
        });
        if let Some(task) = task {
            self.document.lut.pending = Some(Operation {
                #[cfg(test)]
                activity: reporter,
                _task: task,
            });
        } else {
            self.treatment_failed("Application stopped".into());
        }
    }

    fn set_lut(&mut self, asset: Option<Arc<LutAsset>>) {
        let result = self.edit_project("LUT").and_then(|mut edit| {
            edit.update(|project| project.rendering.lut = asset)?;
            self.commit_project(edit)
        });
        match result {
            Ok(()) => self.remember_imported_lut(),
            Err(error) => self.treatment_failed(error.to_string()),
        }
    }

    pub(super) fn treatment_failed(&mut self, details: String) {
        drop(self.dialogs.report(dialogs::Message {
            severity: super::ui::Severity::Error,
            title: "Could not prepare colour treatment",
            explanation: "Your edits are unchanged. Review the details, then choose another process or LUT file.".into(),
            details,
        }));
    }
}
