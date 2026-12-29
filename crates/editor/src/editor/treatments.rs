#[cfg(test)]
use super::*;
use super::{
    ActivityOptions, context::Context, dialogs, editing::session::Writer,
    rendering_ui::RenderingPanel, ui,
};
use crate::{Error, colour_treatments::LutAsset};
use std::{
    cell::RefCell,
    collections::HashSet,
    fs::File,
    io::Read,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

mod lut;
mod reproduction;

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

/// Comparison assets outlive individual documents and their preparation tasks.
#[derive(Clone, Default)]
pub(super) struct Library(Rc<RefCell<Vec<Arc<LutAsset>>>>);

impl Library {
    pub(super) fn remember(&self, asset: Arc<LutAsset>) {
        let mut loaded = self.0.borrow_mut();
        if let Some(existing) = loaded.iter_mut().find(|entry| entry.id() == asset.id()) {
            *existing = asset;
        } else {
            loaded.push(asset);
        }
    }
}

pub(super) struct Operation {
    #[cfg(test)]
    pub activity: ActivityReporter,
    task: crate::application::Task<()>,
}

#[cfg(test)]
pub(super) type PreparedObserver =
    Arc<dyn Fn(bool, crate::cancellation::Cancellation) + Send + Sync>;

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

impl RenderingPanel {
    pub(super) fn pending_lut(&self) -> Option<std::cell::Ref<'_, Operation>> {
        std::cell::Ref::filter_map(self.preparation.borrow(), |op| {
            op.as_ref().filter(|op| !op.task.is_finished())
        })
        .ok()
    }

    fn select_treatment(&mut self, source: Source, cx: &Context<'_>) {
        self.lut_request().start(source, cx);
    }

    fn lut_request(&self) -> Request {
        Request {
            preparation: self.preparation.clone(),
            writer: self.writer.clone(),
            library: self.session.library.clone(),
            limits: self
                .session
                .renderer
                .as_ref()
                .map(|renderer| renderer.evaluation().device().limits()),
            #[cfg(test)]
            prepared: self.prepared.clone(),
        }
    }
}

// Cancelling a file chooser leaves the previous preparation running. Only
// a chosen file or a selection from the library replaces it.
struct Request {
    preparation: Rc<RefCell<Option<Operation>>>,
    writer: Writer,
    library: Library,
    limits: Option<wgpu::Limits>,
    #[cfg(test)]
    prepared: Option<PreparedObserver>,
}

impl Request {
    fn start(self, source: Source, cx: &Context<'_>) {
        if !cx.input_available() {
            return;
        }
        self.preparation.take();
        let writer = self.writer;
        let mut edit = match writer.edit("LUT") {
            Ok(edit) => edit,
            Err(error) => {
                cx.report(failure(error.to_string()));
                return;
            }
        };
        let Some(activity) = cx.activity(ActivityOptions::new("Preparing LUT…").cancellable(
            "Cancel LUT preparation",
            "Cancelling LUT preparation…",
            crate::cancellation::Cancellation::default(),
        )) else {
            return;
        };
        let limits = self.limits;
        let library = self.library;
        #[cfg(test)]
        let reporter = activity.reporter();
        #[cfg(test)]
        let prepared = self.prepared;

        let task = cx.spawn(async move |cx| {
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
            match result {
                Ok(None) => cx.status("LUT preparation cancelled"),
                _ if !writer.owns(&edit) => cx.status("LUT selection superseded by another edit"),
                Err(message) => cx.report(failure(message)),
                Ok(Some(asset)) => {
                    let result = edit.update(|project| project.rendering.lut = Some(asset.clone()));
                    if let Err(error) = result.and_then(|()| writer.commit(edit)) {
                        cx.report(failure(error.to_string()));
                        return;
                    }
                    library.remember(asset);
                    cx.request_repaint();
                }
            }
        });
        self.preparation.replace(task.map(|task| Operation {
            #[cfg(test)]
            activity: reporter,
            task,
        }));
    }
}

fn failure(details: String) -> dialogs::Message {
    dialogs::Message {
        severity: ui::Severity::Error,
        title: "Could not prepare colour treatment",
        explanation:
            "Your edits are unchanged. Review the details, then choose another process or LUT file."
                .into(),
        details,
    }
}
