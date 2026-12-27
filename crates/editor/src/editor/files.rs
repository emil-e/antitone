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
    departure: std::rc::Rc<std::cell::RefCell<DepartureState>>,
}

#[derive(Default)]
struct DepartureState {
    open: Option<crate::application::Task<()>>,
    closing: bool,
}

pub(super) struct Departure(std::rc::Weak<std::cell::RefCell<DepartureState>>);

impl Departure {
    pub(super) fn leaving(&self) -> bool {
        self.0.upgrade().is_none_or(|state| {
            let state = state.borrow();
            state.closing || state.open.as_ref().is_some_and(|task| !task.is_finished())
        })
    }
}

struct Pending {
    closing: bool,
    task: crate::application::Task<()>,
}

impl State {
    pub(super) fn departure(&self) -> Departure {
        Departure(std::rc::Rc::downgrade(&self.departure))
    }

    pub(super) fn allow_close(&self) -> bool {
        self.departure.borrow().closing
    }

    pub fn opening(&self) -> bool {
        self.departure
            .borrow()
            .open
            .as_ref()
            .is_some_and(|task| !task.is_finished())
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
            self.status.set("No RAW files were dropped");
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
        let import = match self.document.editing.begin_import() {
            Ok(edit) => edit,
            Err(error) => {
                self.status.set(error.to_string());
                return;
            }
        };

        let activity = self
            .activities
            .start(ActivityOptions::new("Importing RAWs…").modal());
        let progress = activity.reporter();
        self.document.importing = cx.spawn(move |cx| async move {
            let result = import.add(paths, move |done, total| progress.progress(done, total)).await;
            drop(activity);
            cx.update(|editor| {
                editor.document.importing = None;
                match result {
                    Ok(true) => {}
                    Ok(false) | Err(Error::Cancelled) => return,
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
                editor.document.retain_source_evidence();
                editor.document.roll_selection.reconcile(
                    &editor.document.accepted().project,
                    editor.document.view().id(),
                );
                editor.welcome = false;
                editor.status.set("Photos added");
                let load = if editor.document.view().id().is_none() {
                    editor.document.accepted().project.source_ids().next()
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
        self.document
            .presentation
            .inspector_tab
            .set(crate::editor::ui::InspectorTab::Conversion);
        self.preferences
            .sections
            .insert("roll-calibration".into(), true);
    }

    pub(super) fn open_project(&mut self, path: PathBuf, cx: &UiContext<'_, Self>) {
        let activity = self
            .activities
            .start(ActivityOptions::new("Opening project…").modal());
        let block = self.workspace_input.block();
        self.document.files.departure.borrow_mut().open = cx.spawn(move |cx| async move {
            let _workspace = block;
            let read_path = path.clone();
            let result = crate::background::run(move |_| Document::open(&read_path))
                .await
                .unwrap_or_else(|_| {
                    Err(Error::Project("The project reader stopped unexpectedly".into()))
                });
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
            Transition::Close => {
                self.document.files.departure.borrow_mut().closing = true;
            }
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
        let Some(response) = self.start_save(path, policy, cx) else {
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

    fn current_destination(&self) -> Option<Destination> {
        Some(Destination {
            path: self.document.accepted().path.clone()?,
            policy: crate::project::Save::Replace,
            confirm_replace: false,
        })
    }

    fn pick_destination<'s>(
        &mut self,
        cx: &context::Context<'s>,
    ) -> impl Future<Output = Option<Destination>> + use<'s> {
        let document = self.document.accepted();
        let current = document.path.clone();
        let choice = self.file_picker.save_file(
            cx,
            "Save Antitone project",
            "Antitone project",
            &["antitone"],
            project_save_name(current.as_deref()),
            project_save_directory(&document),
        );
        async move {
            let path = choice.await?;
            let exists = path.exists();
            Some(Destination {
                confirm_replace: exists && current.as_ref() != Some(&path),
                policy: if exists {
                    crate::project::Save::Replace
                } else {
                    crate::project::Save::New
                },
                path,
            })
        }
    }

    fn save_dialog(&mut self, save_as: bool, cx: &UiContext<'_, Self>) {
        if !save_as && let Some(destination) = self.current_destination() {
            self.save_destination_action(destination, None, cx);
            return;
        }
        let choice = self.pick_destination(&self.context(cx));
        self.document.files.action = cx
            .spawn(move |cx| async move {
                if let Some(destination) = choice.await {
                    cx.update(|editor| {
                        editor.document.files.action = None;
                        editor.save_destination_action(destination, None, &cx);
                    });
                }
            })
            .map(|task| Pending {
                closing: false,
                task,
            });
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
        !self.workspace_input.is_blocked() && !self.editing() && !self.document.files.allow_close()
    }

    pub(super) fn file_command_available(&self) -> bool {
        !self.document.files.pending() && self.document_command_available()
    }

    pub(super) fn request_open_project(&mut self, path: PathBuf, cx: &UiContext<'_, Self>) {
        if self.file_command_available() {
            self.guard_transition(Transition::Open(path), cx);
        }
    }

    pub(super) fn file_action(&mut self, action: FileAction, cx: &UiContext<'_, Self>) {
        if !self.file_command_available() {
            return;
        }
        match action {
            FileAction::Open => {
                let choice = self.file_picker.pick_file(
                    &self.context(cx),
                    "Open Antitone Project",
                    "Antitone project",
                    &["antitone", "json"],
                );
                self.document.files.action = cx
                    .spawn(move |cx| async move {
                        if let Some(path) = choice.await {
                            cx.update(|editor| {
                                editor.document.files.action = None;
                                editor.request_open_project(path, &cx);
                            });
                        }
                    })
                    .map(|task| Pending {
                        closing: false,
                        task,
                    });
            }
            FileAction::New => self.guard_transition(Transition::New, cx),
            FileAction::Close => self.guard_transition(Transition::Close, cx),
            FileAction::Add => {
                let choice = self.file_picker.pick_files(
                    &self.context(cx),
                    "Add Scans",
                    "RAW files",
                    RAW_EXTENSIONS,
                );
                self.document.importing = cx.spawn(move |cx| async move {
                    let paths = choice.await;
                    cx.update(|editor| {
                        editor.document.importing = None;
                        if let Some(paths) = paths {
                            editor.add_raws(paths, &cx);
                        }
                    });
                });
            }
            FileAction::Save => self.save_dialog(false, cx),
            FileAction::SaveAs => self.save_dialog(true, cx),
        }
    }
}

async fn guarded_transition(cx: &UiContext<'_, Editor>, transition: Transition) {
    let context = cx.read(|editor| editor.context(cx));
    loop {
        let explanation = match &transition {
            Transition::New => {
                "Creating a new project without saving will discard unsaved edits in this project."
            }
            Transition::Open(_) => {
                "Opening another project without saving will discard unsaved edits in this project."
            }
            Transition::Close => {
                "Closing Antitone without saving will discard unsaved edits in this project."
            }
        };
        let response = context.dialog(move |context, dialog, escape| {
            DecisionDialog::new("Save changes to this project?", explanation, "Save changes")
                .detail("Your RAW files are not changed.")
                .destructive_alternative("Discard changes")
                .show(context, dialog, escape)
        });
        match response.await {
            Ok(DialogChoice::Alternative) => {}
            Ok(DialogChoice::Confirm) => {
                let Some(destination) = save_changes_destination(cx, &context).await else {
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

async fn save_changes_destination(
    cx: &UiContext<'_, Editor>,
    context: &context::Context<'_>,
) -> Option<Destination> {
    if let Some(destination) = cx.read(Editor::current_destination) {
        return Some(destination);
    }
    cx.update(|editor| editor.pick_destination(context))?.await
}

async fn finish_transition(cx: &UiContext<'_, Editor>, transition: Transition) {
    let context = cx.read(|editor| editor.context(cx));
    if context.wait_for_dialogs().await.is_some() {
        cx.update(|editor| editor.perform_transition(transition, cx));
    }
}

async fn save_to(cx: &UiContext<'_, Editor>, destination: Destination) -> Option<bool> {
    if destination.confirm_replace {
        let detail = destination.path.display().to_string();
        let context = cx.read(|editor| editor.context(cx));
        let response = context.dialog(move |context, dialog, escape| {
            DecisionDialog::new("Replace this project file?",
                "A project already exists at this location. Replacing it overwrites the saved project, not its RAW files.",
                "Replace project").destructive().detail(&detail).show(context, dialog, escape)
        });
        if response.await != Ok(DialogChoice::Confirm) {
            return None;
        }
    }

    let response = cx
        .update(|editor| editor.start_save(destination.path, destination.policy, cx))
        .flatten()?;
    response.await.ok()
}
