use super::*;
#[cfg(test)]
use crate::colour_treatments::spektrafilm::Selection;
use crate::colour_treatments::{
    LutAsset, authoring::DEFAULT_GRID, cache::Cache,
    reproduction::Selection as ReproductionSelection,
};
use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    sync::atomic::{AtomicBool, Ordering},
};

mod lut;
mod reproduction;

#[derive(Default)]
pub(super) struct SlotState {
    pub pending: Option<Operation>,
}

#[cfg(test)]
use lut::loaded_lut_labels;

#[cfg(test)]
mod reproduction_tests;
#[cfg(test)]
mod snapshot_tests;
#[cfg(test)]
mod switch_tests;
#[cfg(test)]
pub(super) mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transition_tests;
#[cfg(test)]
mod workflow_tests;

#[derive(Clone)]
pub(super) enum Source {
    Reproduction(ReproductionSelection),
    Imported(PathBuf),
    Loaded(Arc<LutAsset>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Lut,
    Reproduction,
}

impl Source {
    fn slot(&self) -> Slot {
        match self {
            Self::Reproduction(_) => Slot::Reproduction,
            _ => Slot::Lut,
        }
    }
}

impl Slot {
    fn has_value(self, project: &crate::project::Project) -> bool {
        match self {
            Self::Lut => project.rendering.lut.is_some(),
            Self::Reproduction => project.rendering.reproduction.is_some(),
        }
    }

    fn operation_mut(self, document: &mut DocumentScope) -> &mut Option<Operation> {
        match self {
            Self::Lut => &mut document.lut.pending,
            Self::Reproduction => &mut document.reproduction.pending,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Lut => "LUT",
            Self::Reproduction => "Reproduction",
        }
    }
}

#[derive(Default)]
pub(super) struct Session {
    pub services: Option<Services>,
    pub loaded: Vec<Arc<LutAsset>>,
}

pub(super) struct Operation {
    #[cfg(test)]
    pub activity: ActivityReporter,
    pub selection: Option<ReproductionSelection>,
    _task: crate::application::Task<()>,
}

struct CacheOwner {
    value: Option<Cache>,
    limits: wgpu::Limits,
    #[cfg(test)]
    _directory: tempfile::TempDir,
}
#[cfg(test)]
type PreparedObserver = Arc<dyn Fn(bool, crate::cancellation::Cancellation) + Send + Sync>;
#[derive(Clone)]
pub(super) struct Services {
    cache: Arc<CacheOwner>,
    #[cfg(test)]
    prepared: Option<PreparedObserver>,
}
impl Services {
    pub fn new(limits: wgpu::Limits) -> Self {
        #[cfg(test)]
        let directory = tempfile::tempdir().expect("LUT cache fixture directory");
        let value = {
            #[cfg(test)]
            {
                Some(Cache::at(directory.path().into()))
            }
            #[cfg(not(test))]
            {
                Cache::default_location()
            }
        };
        Self {
            cache: Arc::new(CacheOwner {
                value,
                limits,
                #[cfg(test)]
                _directory: directory,
            }),
            #[cfg(test)]
            prepared: None,
        }
    }
    #[cfg(test)]
    pub(super) fn observe_prepared(&mut self, observer: PreparedObserver) {
        self.prepared = Some(observer);
    }
    pub async fn prepare(self, source: Source) -> Result<Option<Arc<LutAsset>>, String> {
        crate::background::run(move |cancelled| {
            let result = prepare_asset(
                source,
                &cancelled.flag(),
                &self.cache.limits,
                self.cache.value.as_ref(),
            );
            #[cfg(test)]
            if let Some(observe) = &self.prepared {
                observe(matches!(&result, Ok(Some(_))), cancelled);
            }
            result
        })
        .await
        .map_err(|_| "LUT preparation worker panicked".to_owned())?
        .map_err(|error| error.to_string())
    }
}

pub(super) async fn restore_reproduction(
    project: &mut super::editing::ProjectVersion,
    services: Option<Services>,
) {
    let Some(record) = project.rendering.reproduction.as_ref() else {
        return;
    };
    let result = match (record.resolve(), services) {
        (Ok(selection), Some(services)) => services
            .prepare(Source::Reproduction(selection))
            .await
            .and_then(|asset| {
                asset.ok_or_else(|| "Reproduction preparation was cancelled.".into())
            }),
        (Ok(_), None) => Err("Reproduction preparation is unavailable.".into()),
        (Err(error), _) => Err(error.to_string()),
    };
    project.record_reproduction(result);
}

pub(super) fn prepare_asset(
    source: Source,
    cancel: &AtomicBool,
    limits: &wgpu::Limits,
    cache: Option<&Cache>,
) -> Result<Option<Arc<LutAsset>>, Error> {
    if cancel.load(Ordering::Relaxed) {
        return Ok(None);
    }
    let asset = match source {
        Source::Loaded(asset) => asset.as_ref().clone(),
        Source::Reproduction(selection) => {
            let result = match cache {
                Some(cache) => cache.prepare(selection, DEFAULT_GRID, cancel),
                None => selection.bake(DEFAULT_GRID, cancel),
            };
            match result {
                Ok(asset) => asset,
                Err(_) if cancel.load(Ordering::Relaxed) => return Ok(None),
                Err(error) => return Err(error),
            }
        }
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
            LutAsset::import_cube(text, name)?
        }
    };
    if cancel.load(Ordering::Relaxed) {
        Ok(None)
    } else {
        crate::photographic::stages::look::Lut::require_limits(limits, asset.lut())?;
        Ok(Some(Arc::new(asset)))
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
        self.reproduction_controls(ui, cx);
    }

    pub(super) fn select_treatment(&mut self, source: Source, cx: &UiContext<'_, Self>) {
        if !self.treatment_request_allowed() {
            return;
        }

        let slot = source.slot();
        *slot.operation_mut(&mut self.document) = None;
        let (cancel_label, cancel_status) = match slot {
            Slot::Lut => ("Cancel LUT preparation", "Cancelling LUT preparation…"),
            Slot::Reproduction => (
                "Cancel Reproduction preparation",
                "Cancelling Reproduction preparation…",
            ),
        };
        let activity = self.activities.start(
            ActivityOptions::new(format!("Preparing {}…", slot.label())).cancellable(
                cancel_label,
                cancel_status,
                crate::cancellation::Cancellation::default(),
            ),
        );
        let selection = match &source {
            Source::Reproduction(selection) => Some(*selection),
            _ => None,
        };
        #[cfg(test)]
        let reporter = activity.reporter();
        let services = self.treatments.services.clone();
        let task = cx.spawn(move |cx| async move {
            let work = async {
                let asset = match services {
                    Some(services) => services.prepare(source).await?,
                    None => return Err("LUT services unavailable".into()),
                };
                Ok(asset)
            };
            let cancel = async {
                activity.cancelled().await;
                Ok(None)
            };
            let result = futures_lite::future::or(cancel, work).await;
            drop(activity);
            cx.update(|editor| {
                *slot.operation_mut(&mut editor.document) = None;
                match result {
                    Ok(Some(asset)) => {
                        let result = (|| -> Result<(), Error> {
                            let mut edit = editor.edit_document(slot.label())?;
                            edit.update(|document| {
                                let project = &mut document.project;
                                if let Some(selection) = selection {
                                    project.set_reproduction(Some((selection.record(), asset)));
                                } else {
                                    project.rendering.lut = Some(asset);
                                }
                            });
                            editor.commit_document(edit)
                        })();
                        if let Err(error) = result {
                            editor.treatment_failed(error.to_string());
                        } else {
                            editor.remember_imported_lut();
                        }
                    }
                    Ok(None) => editor.status = format!("{} preparation cancelled", slot.label()),
                    Err(message) => editor.treatment_failed(message),
                }
            });
        });
        if let Some(task) = task {
            *slot.operation_mut(&mut self.document) = Some(Operation {
                #[cfg(test)]
                activity: reporter,
                selection,
                _task: task,
            });
        } else {
            self.treatment_failed("Application stopped".into());
        }
    }

    fn clear_slot(&mut self, slot: Slot) {
        if self.dialogs.is_open() {
            return;
        }
        *slot.operation_mut(&mut self.document) = None;
        if slot.has_value(&self.document.state.project) {
            let result = (|| -> Result<(), Error> {
                let mut edit = self.edit_document(slot.label())?;
                edit.update(|document| {
                    let project = &mut document.project;
                    match slot {
                        Slot::Lut => project.rendering.lut = None,
                        Slot::Reproduction => project.set_reproduction(None),
                    }
                });
                self.commit_document(edit)
            })();
            if let Err(error) = result {
                self.treatment_failed(error.to_string());
            }
        }
    }

    pub(super) fn clear_reproduction(&mut self) {
        self.clear_slot(Slot::Reproduction);
    }
}

impl Editor {
    pub(super) fn treatment_failed(&mut self, details: String) {
        drop(self.dialogs.report(dialogs::Message {
            severity: super::ui::Severity::Error,
            title: "Could not prepare colour treatment",
            explanation: "Your edits are unchanged. Review the details, then choose another process or LUT file.".into(),
            details,
        }));
    }
}
