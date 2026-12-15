use super::ui::{DecisionDialog, DialogChoice};
use super::*;

#[cfg(test)]
mod input_tests;
#[cfg(test)]
mod tests;

// File extensions for RAW selection; decoding determines actual compatibility.
pub(super) const RAW_EXTENSIONS: &[&str] = &[
    "3fr", "arw", "bay", "cr2", "cr3", "crw", "dcr", "dng", "erf", "fff", "iiq", "kdc", "mef",
    "mos", "mrw", "nef", "nrw", "orf", "pef", "raf", "raw", "rw2", "rwl", "sr2", "srf", "srw",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum FileAction {
    New,
    Open,
    Add,
    Save,
    SaveAs,
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Transition {
    New,
    Open(PathBuf),
    Close,
}

/// Recognize a candidate RAW path by extension, without inspecting its contents.
pub(super) fn is_raw_path(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|extension| {
        RAW_EXTENSIONS
            .iter()
            .any(|raw| extension.eq_ignore_ascii_case(raw))
    })
}

#[cfg(test)]
type FixturePicker<T> = Option<Box<dyn FnOnce() -> Option<T>>>;

#[cfg(test)]
#[derive(Default)]
pub(super) struct PickerResults {
    pub project: FixturePicker<PathBuf>,
    pub scans: FixturePicker<Vec<PathBuf>>,
}

impl Editor {
    fn pick_project(&mut self) -> Option<PathBuf> {
        #[cfg(test)]
        if let Some(result) = self.picker_results.project.take() {
            return result();
        }
        crate::platform::menu::with_native_dialog(|| {
            rfd::FileDialog::new()
                .set_title("Open Antitone Project")
                .add_filter("Antitone project", &["antitone", "json"])
                .pick_file()
        })
    }

    fn pick_scans(&mut self) -> Option<Vec<PathBuf>> {
        #[cfg(test)]
        if let Some(result) = self.picker_results.scans.take() {
            return result();
        }
        crate::platform::menu::with_native_dialog(|| {
            rfd::FileDialog::new()
                .set_title("Add Scans")
                .add_filter("RAW files", RAW_EXTENSIONS)
                .pick_files()
        })
    }
}

fn project_save_name(path: Option<&std::path::Path>) -> String {
    let mut name = path
        .and_then(|path| path.file_name())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("Untitled"));
    if name
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
    {
        name.set_extension("");
    }
    if !name
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("antitone"))
    {
        name.as_mut_os_string().push(".antitone");
    }
    name.to_string_lossy().into_owned()
}

fn project_save_directory(document: &Document) -> Option<PathBuf> {
    if let Some(path) = &document.path {
        return path.parent().map(PathBuf::from);
    }
    let first = document.project.source_ids().next()?;
    document
        .source_path(first)
        .ok()?
        .parent()
        .map(PathBuf::from)
}

#[derive(Default)]
pub(super) struct State {
    action: Option<Pending>,
    open: Option<crate::application::Task<()>>,
}

struct Pending {
    closing: bool,
    task: crate::application::Task<()>,
}

impl State {
    pub fn opening(&self) -> bool {
        self.open.as_ref().is_some_and(|task| !task.is_finished())
    }

    pub fn pending(&self) -> bool {
        self.opening()
            || self
                .action
                .as_ref()
                .is_some_and(|action| !action.task.is_finished())
    }
    pub fn closing(&self) -> bool {
        self.action
            .as_ref()
            .is_some_and(|action| action.closing && !action.task.is_finished())
    }
}

pub(super) struct Destination {
    pub path: PathBuf,
    pub policy: crate::project::Save,
    pub confirm_replace: bool,
}

impl Editor {
    pub(super) fn take_dropped_scans(&self, context: &egui::Context) -> Option<Vec<PathBuf>> {
        let dropped = context.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
        if dropped.is_empty() || !self.file_command_available() {
            return None;
        }
        Some(
            dropped
                .iter()
                .map(|file| file.path())
                .filter(|path| is_raw_path(path))
                .map(PathBuf::from)
                .collect(),
        )
    }

    pub(super) fn import_dropped_scans(&mut self, paths: Vec<PathBuf>, cx: &UiContext<'_, Self>) {
        if !self.file_command_available() {
            return;
        }
        if paths.is_empty() {
            self.status = "No RAW files were dropped".into();
        } else {
            self.add_raws(paths, cx);
        }
    }

    pub(super) fn scan_drop_hint(&self, context: &egui::Context) -> Option<&'static str> {
        context.input(|input| {
            let hovered = &input.raw.hovered_files;
            if hovered.is_empty() || !self.file_command_available() {
                None
            } else if hovered
                .iter()
                .any(|file| file.path.as_deref().is_some_and(is_raw_path))
            {
                Some("Drop to add scans")
            } else {
                Some("Drop RAW files to add scans")
            }
        })
    }

    pub(super) fn add_raws(&mut self, paths: Vec<PathBuf>, cx: &UiContext<'_, Self>) {
        if paths.is_empty() {
            return;
        }
        let edit = match self.edit_document("Import photos") {
            Ok(edit) => edit,
            Err(error) => {
                self.status = error.to_string();
                return;
            }
        };
        let mut document = edit.initial().as_ref().clone();
        let activity = self
            .activities
            .start(ActivityOptions::new("Importing RAWs…").modal());
        let progress = activity.reporter();
        self.document.importing = cx.spawn(move |cx| async move {
            let result = crate::background::run(move |cancelled| {
                document.import_with_progress(&paths, &cancelled, |done, total| {
                    progress.progress(done, total)
                })?;
                Ok(document)
            })
            .await
            .unwrap_or_else(|_| {
                Err(Error::Project("The import worker stopped unexpectedly".into()))
            });
            drop(activity);
            cx.update(|editor| {
                editor.document.importing = None;
                if !editor.owns_document_edit(&edit) {
                    return;
                }
                let mut document = match result {
                    Ok(result) => result,
                    Err(Error::Cancelled) => return,
                    Err(error) => {
                        drop(editor.dialogs.report(dialogs::Message {
                            severity: ui::Severity::Error,
                            title: "Could not add photos",
                            explanation: "None of the selected photos were added. The current project is unchanged.".into(),
                            details: error.to_string(),
                        }));
                        return;
                    }
                };
                if document.project == editor.document.project {
                    return;
                }
                document.capture_initialization(&editor.document.initialization);
                let mut edit = edit;
                edit.replace_snapshot(Arc::new(document));
                editor.commit_document(edit).expect("current import edit");
                editor.document.roll_selection.reconcile(
                    &editor.document.state.project,
                    editor.document.visit.current_source,
                );
                editor.welcome = false;
                editor.status = "Photos added".into();
                let load = if editor.document.visit.current_source.is_none() {
                    editor.document.project.source_ids().next()
                } else {
                    None
                };
                if let Some(id) = load {
                    editor.browse_photo(id, &cx);
                }
            });
        });
    }

    pub(super) fn new_project(&mut self) {
        self.install_project(Document::default());
        self.inspector_tab = crate::editor::ui::InspectorTab::Conversion;
        self.preferences
            .sections
            .insert("roll-calibration".into(), true);
    }

    pub(super) fn open_project(&mut self, path: PathBuf, cx: &UiContext<'_, Self>) {
        let activity = self
            .activities
            .start(ActivityOptions::new("Opening project…").modal());
        let block = self.workspace_input.block();
        let services = self.treatments.services.clone();
        self.document.files.open = cx.spawn(move |cx| async move {
            let _workspace = block;
            let read_path = path.clone();
            let mut result = crate::background::run(move |_| Document::open(&read_path))
                .await
                .unwrap_or_else(|_| {
                    Err(Error::Project("The project reader stopped unexpectedly".into()))
                });
            if let Ok(document) = &mut result {
                treatments::restore_reproduction(&mut document.project, services).await;
            }
            drop(activity);
            cx.update(|editor| match result {
                Ok(document) => {
                    editor.record_recent_project(document.path.as_deref());
                    editor.activate_project(document, None, &cx);
                }
                Err(error) => {
                    let details = format!("File: {}\n{error}", path.display());
                    let reason = match error {
                        Error::Project(reason) => reason,
                        other => other.to_string(),
                    };
                    drop(editor.dialogs.report(dialogs::Message {
                        severity: ui::Severity::Error,
                        title: "Could not open project",
                        explanation: format!(
                            "The current project and any unsaved edits are unchanged.\n\nReason: {reason}"
                        )
                        .into(),
                        details,
                    }));
                },
            });
        });
    }

    pub(super) fn perform_transition(&mut self, transition: Transition, cx: &UiContext<'_, Self>) {
        match transition {
            Transition::New => self.new_project(),
            Transition::Open(path) => self.open_project(path, cx),
            Transition::Close => self.allow_close = true,
        }
    }

    pub(super) fn guard_transition(&mut self, transition: Transition, cx: &UiContext<'_, Self>) {
        if self.document.files.pending() {
            return;
        }
        if !self.document.dirty() {
            self.perform_transition(transition, cx);
            return;
        }
        let closing = transition == Transition::Close;
        let block = self.workspace_input.block();
        self.document.files.action = cx
            .spawn(move |cx| async move {
                let _workspace = block;
                guarded_transition(&cx, transition).await;
            })
            .map(|task| Pending { closing, task });
    }

    pub(super) fn save_project(
        &mut self,
        path: PathBuf,
        policy: crate::project::Save,
        after: Option<Transition>,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.files.pending() {
            return;
        }
        let Some(response) = self.start_save(
            save::Write {
                document: self.document.capture(),
                path,
                policy,
            },
            cx,
        ) else {
            return;
        };
        let closing = after == Some(Transition::Close);
        let block = self.workspace_input.block();
        self.document.files.action = cx
            .spawn(move |cx| async move {
                let _workspace = block;
                let Ok(success) = response.await else { return };
                if let Some(transition) = after {
                    if success && cx.read(|editor| !editor.document.dirty()) {
                        finish_transition(&cx, transition).await;
                    } else {
                        guarded_transition(&cx, transition).await;
                    }
                }
            })
            .map(|task| Pending { closing, task });
    }

    fn save_destination(&self, save_as: bool) -> Option<Destination> {
        if !save_as && let Some(path) = self.document.path.clone() {
            return Some(Destination {
                path,
                policy: crate::project::Save::Replace,
                confirm_replace: false,
            });
        }
        let name = project_save_name(self.document.path.as_deref());
        let mut dialog = rfd::FileDialog::new()
            .set_title("Save Antitone project")
            .set_file_name(name)
            .add_filter("Antitone project", &["antitone"]);
        if let Some(parent) = project_save_directory(&self.document) {
            dialog = dialog.set_directory(parent);
        }
        let path = crate::platform::menu::with_native_dialog(|| dialog.save_file())?;
        let exists = path.exists();
        Some(Destination {
            confirm_replace: exists && self.document.path.as_ref() != Some(&path),
            policy: if exists {
                crate::project::Save::Replace
            } else {
                crate::project::Save::New
            },
            path,
        })
    }

    fn save_dialog(&mut self, save_as: bool, cx: &UiContext<'_, Self>) {
        let Some(destination) = self.save_destination(save_as) else {
            return;
        };
        self.save_destination_action(destination, None, cx);
    }

    pub(super) fn save_destination_action(
        &mut self,
        destination: Destination,
        after: Option<Transition>,
        cx: &UiContext<'_, Self>,
    ) {
        if self.document.files.pending() {
            return;
        }
        if !destination.confirm_replace {
            self.save_project(destination.path, destination.policy, after, cx);
            return;
        }

        let closing = after == Some(Transition::Close);
        let block = self.workspace_input.block();
        self.document.files.action = cx
            .spawn(move |cx| async move {
                let _workspace = block;
                match save_to(&cx, destination).await {
                    Some(true) => {
                        if let Some(transition) = after {
                            if cx.read(|editor| editor.document.dirty()) {
                                guarded_transition(&cx, transition).await;
                            } else {
                                finish_transition(&cx, transition).await;
                            }
                        }
                    }
                    Some(false) => {
                        if let Some(transition) = after {
                            guarded_transition(&cx, transition).await;
                        }
                    }
                    None => {}
                }
            })
            .map(|task| Pending { closing, task });
    }

    pub(super) fn document_command_available(&self) -> bool {
        !self.workspace_input.is_blocked() && !self.editing() && !self.allow_close
    }

    pub(super) fn file_command_available(&self) -> bool {
        !self.document.files.pending() && self.document_command_available()
    }

    pub(super) fn request_open_project(
        &mut self,
        path: Option<PathBuf>,
        context: &egui::Context,
        cx: &UiContext<'_, Self>,
    ) {
        if !self.file_command_available() {
            return;
        }

        // A cancelled picker releases input synchronously. Don't open it again
        // for a competing Open request already dispatched in this frame.
        let frame = context.cumulative_frame_nr();
        let id = egui::Id::new(("open-project-request", context.viewport_id()));
        let claimed = context.data_mut(|data| {
            if data.get_temp::<u64>(id) == Some(frame) {
                return false;
            }
            data.insert_temp(id, frame);
            true
        });
        if claimed && let Some(path) = path.or_else(|| self.pick_project()) {
            self.guard_transition(Transition::Open(path), cx);
        }
    }

    pub(super) fn file_action(
        &mut self,
        action: FileAction,
        context: &egui::Context,
        cx: &UiContext<'_, Self>,
    ) {
        match action {
            FileAction::Open => self.request_open_project(None, context, cx),
            _ if !self.file_command_available() => {}
            FileAction::New => self.guard_transition(Transition::New, cx),
            FileAction::Close => self.guard_transition(Transition::Close, cx),
            FileAction::Add => {
                if let Some(paths) = self.pick_scans() {
                    self.add_raws(paths, cx);
                }
            }
            FileAction::Save => self.save_dialog(false, cx),
            FileAction::SaveAs => self.save_dialog(true, cx),
        }
    }
}

async fn guarded_transition(cx: &UiContext<'_, Editor>, transition: Transition) {
    loop {
        let response = cx.update(|editor| {
            let explanation = match &transition {
                Transition::New => "Creating a new project without saving will discard unsaved edits in this project.",
                Transition::Open(_) => "Opening another project without saving will discard unsaved edits in this project.",
                Transition::Close => "Closing Antitone without saving will discard unsaved edits in this project.",
            };
            editor.dialogs.show(move |context, dialog, escape| {
                DecisionDialog::new("Save changes to this project?", explanation, "Save changes")
                    .detail("Your RAW files are not changed.").destructive_alternative("Discard changes")
                    .show(context, dialog, escape)
            })
        });
        let Some(response) = response else { return };
        match response.await {
            Ok(DialogChoice::Alternative) => {}
            Ok(DialogChoice::Confirm) => {
                let destination = cx.update(|editor| editor.save_destination(false)).flatten();
                let Some(destination) = destination else {
                    return;
                };
                match save_to(cx, destination).await {
                    Some(true) if cx.read(|editor| !editor.document.dirty()) => {}
                    Some(true) | Some(false) => continue,
                    None => return,
                }
            }
            _ => return,
        }
        finish_transition(cx, transition).await;
        return;
    }
}

async fn finish_transition(cx: &UiContext<'_, Editor>, transition: Transition) {
    let changes = cx.read(|editor| editor.dialogs.changes());
    loop {
        let changed = changes.listen();
        if !cx.read(|editor| editor.dialogs.is_open()) {
            break;
        }
        changed.await;
    }
    cx.update(|editor| editor.perform_transition(transition, cx));
}

async fn save_to(cx: &UiContext<'_, Editor>, destination: Destination) -> Option<bool> {
    if destination.confirm_replace {
        let detail = destination.path.display().to_string();
        let response = cx.update(|editor| editor.dialogs.show(move |context, dialog, escape| {
            DecisionDialog::new("Replace this project file?",
                "A project already exists at this location. Replacing it overwrites the saved project, not its RAW files.",
                "Replace project").destructive().detail(&detail).show(context, dialog, escape)
        }))?;
        if response.await != Ok(DialogChoice::Confirm) {
            return None;
        }
    }

    let response = cx
        .update(|editor| {
            editor.start_save(
                save::Write {
                    document: editor.document.capture(),
                    path: destination.path,
                    policy: destination.policy,
                },
                cx,
            )
        })
        .flatten()?;
    response.await.ok()
}
