#[cfg(test)]
use super::output::filename;
pub(super) use super::output::{Collision, Outcome, Request, Summary};
#[cfg(test)]
use super::output::{Input, Photo, PhotoRequest, destination, numbered, require_safe};
use super::*;
use crate::{
    cancellation::Cancellation,
    export::{FileFormat, FloatPrecision, JpegQuality, Plan, RenderTarget},
};

#[cfg(test)]
use std::{path::Path, sync::atomic::Ordering};

mod form;

#[cfg(test)]
mod batch_tests;
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct State {
    pub operation: Option<Operation>,
    pub form: Option<Form>,
    #[cfg(test)]
    pub summary: Option<Summary>,
    #[cfg(test)]
    pub before_write: Option<Arc<output::BeforeWrite>>,
}

/// The action retains cancellation feedback until its continuation acknowledges.
pub(super) struct Operation {
    #[cfg(test)]
    pub activity: ActivityReporter,
    pub cancelled: Cancellation,
    task: Option<crate::application::Task<()>>,
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.cancelled.cancel();
    }
}

impl Editor {
    pub(super) fn export_photos(&mut self, request: Request, cx: &UiContext<'_, Self>) {
        let cancelled = Cancellation::default();
        let activity =
            self.activities
                .start(ActivityOptions::new("Exporting…").modal().cancellable(
                    "Cancel export",
                    "Cancelling export…",
                    cancelled.clone(),
                ));
        self.document.export.operation = Some(Operation {
            #[cfg(test)]
            activity: activity.reporter(),
            cancelled: cancelled.clone(),
            task: None,
        });
        self.status.set("Exporting…");
        #[cfg(test)]
        {
            self.document.export.summary = None;
        }
        let total = request.photos.len();
        log::info!(total; "export_started");

        let services = self.output_services();
        let retire = cancelled.cancel_on_drop();
        let Some(task) = cx.spawn(move |cx| async move {
            let _retire = retire;
            let summary = match services {
                Some(services) => {
                    services
                        .export_batch(request, cancelled, |completed, total| {
                            activity.progress(completed, total);
                        })
                        .await
                }
                None => Summary {
                    total,
                    stopped: true,
                    outcomes: vec![Outcome::Failed {
                        path: PathBuf::new(),
                        error: "Export services unavailable".into(),
                    }],
                },
            };
            drop(activity);
            cx.update(|editor| {
                log::info!(
                    total = summary.total,
                    exported = summary.exported(),
                    failed = summary.failed(),
                    stopped = summary.stopped;
                    "export_finished"
                );

                for outcome in &summary.outcomes {
                    if let Outcome::Failed { error, .. } = outcome {
                        log::warn!(
                            error = error.as_str();
                            "export_photo_failed"
                        );
                    }
                }
                editor.document.export.operation = None;
                if editor.interaction_blocked() {
                    // A captured batch cannot finish a newer foreground operation.
                    if summary.failed() > 0 {
                        editor.present_export_summary(summary);
                    }
                    return;
                }
                if summary.total == 1 && summary.exported() == 1 {
                    if let Outcome::Exported(path) = &summary.outcomes[0] {
                        editor.status.set(format!("Exported {}", path.display()));
                    }

                    editor.present_export_summary(summary);
                } else if summary.total == 1 && summary.failed() == 1 {
                    if let Outcome::Failed { error, .. } = &summary.outcomes[0] {
                        editor.status.set(error.clone());
                        editor.export_failed(error.clone());
                    }
                } else if summary.stopped && summary.outcomes.is_empty() {
                    editor.status.set("Export cancelled");
                } else {
                    editor.status.set(summary.text());
                    editor.present_export_summary(summary);
                }
            });
        }) else {
            self.document.export.operation = None;
            self.status.set("Export cancelled");
            return;
        };
        self.document.export.operation.as_mut().unwrap().task = Some(task);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Scope {
    Selected,
    All,
}

pub(super) struct Form {
    pub draft: Draft,
    folder_picker: Option<crate::application::Task<Option<PathBuf>>>,
    _workspace: workspace_input::WorkspaceBlock,
}

impl Form {
    pub fn new(draft: Draft, input: &workspace_input::WorkspaceInput) -> Self {
        Self {
            draft,
            folder_picker: None,
            _workspace: input.block(),
        }
    }

    fn choose_destination(
        &mut self,
        picker: &mut file_picker::FilePicker,
        cx: &context::Context<'_>,
    ) {
        let choice = picker.pick_folder(cx, "Export destination", &self.draft.folder);
        self.folder_picker = cx.spawn(async move |cx| {
            let folder = choice.await;
            cx.request_repaint();
            folder
        });
    }

    fn update_folder_picker(&mut self) -> bool {
        let Some(task) = &mut self.folder_picker else {
            return false;
        };
        let Some(choice) = task.get_mut() else {
            return true;
        };
        if let Some(folder) = choice.take() {
            self.draft.folder = folder;
            self.draft.error = None;
        }
        self.folder_picker = None;
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Tiff,
    Jpeg,
    Exr,
}

pub(super) struct Draft {
    pub scope: Scope,
    pub folder: PathBuf,
    pub kind: Kind,
    pub target: OutputTarget,
    pub precision: FloatPrecision,
    pub jpeg_quality: JpegQuality,
    pub suffix: String,
    pub collision: Collision,

    pub error: Option<String>,
}

impl Draft {
    pub fn new(target: OutputTarget, folder: PathBuf) -> Self {
        Self {
            scope: Scope::Selected,
            folder,
            kind: Kind::Tiff,
            target,
            precision: FloatPrecision::Half,
            jpeg_quality: JpegQuality::default(),
            suffix: String::new(),
            collision: Collision::KeepBoth,

            error: None,
        }
    }

    fn render_target(&self) -> RenderTarget {
        match self.kind {
            Kind::Tiff => RenderTarget::Display(self.target),
            Kind::Jpeg => RenderTarget::Display(self.target.sdr_fallback()),
            Kind::Exr => RenderTarget::SceneLinearAp0,
        }
    }

    fn output(&self) -> Result<output::Options, Error> {
        Ok(output::Options {
            folders: output::Folders::One(self.folder.clone()),
            plan: Plan::new(self.render_target(), self.file_format())?,
            suffix: self.suffix.clone(),
            collision: self.collision,
        })
    }

    fn file_format(&self) -> FileFormat {
        match self.kind {
            Kind::Tiff => FileFormat::Tiff,
            Kind::Jpeg => FileFormat::Jpeg(self.jpeg_quality),
            Kind::Exr => FileFormat::Exr(self.precision),
        }
    }
}

impl Editor {
    pub(super) fn export_ids(&self, scope: Scope) -> Vec<SourceId> {
        self.document
            .accepted()
            .project
            .source_ids()
            .filter(|id| scope == Scope::All || self.document.roll_selection.contains(*id))
            .collect()
    }

    pub(super) fn capture_export(&self, draft: &Draft) -> Result<Request, Error> {
        self.capture_output(&draft.output()?, self.export_ids(draft.scope))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FormAction {
    Cancel,
    Export,
}

impl Editor {
    pub(super) fn open_export_dialog(&mut self) {
        if self.workspace_input.is_blocked() {
            return;
        }
        if self.editing() {
            self.status
                .set("Finish or cancel the current edit before exporting");
            return;
        }
        let folder = self.preferences.export_folder.clone().unwrap_or_default();
        self.document.export.form = Some(Form::new(
            Draft::new(self.document.target(), folder),
            &self.workspace_input,
        ));
    }

    pub(super) fn export_dialogs(
        &mut self,
        context: &egui::Context,
        escape: bool,
        cx: &UiContext<'_, Self>,
    ) {
        if let Some(mut modal) = self.document.export.form.take() {
            let choosing = modal.update_folder_picker();
            let draft = &mut modal.draft;
            let selected = self.export_ids(Scope::Selected).len();
            let all = self.export_ids(Scope::All).len();
            let scope = draft.scope;
            let count = if scope == Scope::Selected {
                selected
            } else {
                all
            };
            let export = format!(
                "Export {count} {}",
                if count == 1 { "photo" } else { "photos" }
            );
            let actions = [
                ui::DialogAction::new(FormAction::Cancel, "Cancel", ui::DialogRole::Cancel)
                    .enabled(!choosing),
                ui::DialogAction::new(FormAction::Export, &export, ui::DialogRole::Primary)
                    .enabled(!choosing && count > 0 && !draft.folder.as_os_str().is_empty()),
            ];
            let (choose_folder, action) = ui::Dialog::new(&actions)
                .wide()
                .initial_focus(FormAction::Cancel)
                .escape(escape && !choosing, FormAction::Cancel)
                .show(context, egui::Id::new("export-photos"), |ui| {
                    if choosing {
                        ui.disable();
                    }
                    form::show(ui, draft, selected, all)
                });
            if action == Some(FormAction::Cancel) {
                return;
            }
            let scope_changed = scope != draft.scope;
            if scope_changed {
                // The footer was measured for the scope at the start of this pass.
                context.request_repaint();
            }
            if choose_folder {
                let context = self.context(cx);
                modal.choose_destination(&mut self.file_picker, &context);
            } else if action == Some(FormAction::Export) && !scope_changed {
                if draft.collision == Collision::Replace {
                    self.request_export_replacement(modal, cx);
                } else {
                    self.accept_export(modal, cx);
                }
                return;
            }
            self.document.export.form = Some(modal);
        }
    }

    fn present_export_summary(&mut self, summary: Summary) {
        #[cfg(test)]
        {
            self.document.export.summary = Some(summary.clone());
        }
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        enum Completion {
            Done,
            Reveal,
        }

        drop(self.dialogs.show(move |context, id, escape| {
            let mut actions = vec![ui::DialogAction::new(
                Completion::Done,
                "Done",
                ui::DialogRole::Primary,
            )];
            let reveal = summary.outcomes.iter().find_map(|outcome| match outcome {
                Outcome::Exported(path) if cfg!(target_os = "macos") => Some(path),
                _ => None,
            });
            if reveal.is_some() {
                actions.push(ui::DialogAction::new(
                    Completion::Reveal,
                    "Show in Finder",
                    ui::DialogRole::Secondary,
                ));
            }
            let (_, action) = ui::Dialog::new(&actions)
                .initial_focus(Completion::Done)
                .escape(escape, Completion::Done)
                .show(context, id, |ui| {
                    ui.heading(if summary.stopped {
                        "Export stopped"
                    } else {
                        "Export complete"
                    });
                    ui.label(summary.text());
                    for outcome in &summary.outcomes {
                        match outcome {
                            Outcome::Failed { path, error } => {
                                ui.label(format!("{}: {error}", path.display()));
                            }
                            Outcome::Skipped(path) => {
                                ui.label(format!("Skipped {}", path.display()));
                            }
                            _ => {}
                        }
                    }
                });
            if action == Some(Completion::Reveal)
                && let Some(path) = reveal
            {
                reveal_file(path.clone());
            }
            (action == Some(Completion::Done)).then_some(())
        }));
    }

    pub(super) fn request_export_replacement(&mut self, modal: Form, cx: &UiContext<'_, Self>) {
        let detail = modal.draft.folder.display().to_string();
        let response = self.dialogs.show(move |context, id, escape| {
            ui::DecisionDialog::new("Replace existing exported files?",
                "Existing files with the generated names in the destination folder will be replaced. Completed replacements cannot be undone.",
                "Replace and export").destructive().detail(&detail).show(context, id, escape)
        });
        self.document.dialog_action = cx.spawn(move |cx| async move {
            let Ok(choice) = response.await else { return };
            cx.update(|editor| {
                if choice == ui::DialogChoice::Confirm {
                    editor.accept_export(modal, &cx);
                } else {
                    editor.document.export.form = Some(modal);
                }
            });
        });
    }

    fn accept_export(&mut self, mut modal: Form, cx: &UiContext<'_, Self>) {
        match self.capture_export(&modal.draft) {
            Ok(request) => {
                self.preferences.export_folder = Some(modal.draft.folder);
                self.persist_preferences();
                self.export_photos(request, cx);
            }
            Err(error) => {
                modal.draft.error = Some(error.to_string());
                self.document.export.form = Some(modal);
            }
        }
    }
}

fn reveal_file(path: PathBuf) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("/usr/bin/open")
            .arg("-R")
            .arg(path)
            .spawn();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = path;
    }
}

impl Editor {
    pub(super) fn export_failed(&mut self, details: String) {
        drop(self.dialogs.report(dialogs::Message {
            severity: super::ui::Severity::Error,
            title: "Could not export image",
            explanation: "Nothing was exported. The project and any existing destination file are unchanged. Review the details, then try exporting again.".into(),
            details,
        }));
    }
}
