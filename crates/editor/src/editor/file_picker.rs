use super::{context::Context, dialogs, ui, workspace_input::WorkspaceInput};
use futures_channel::oneshot;
use futures_util::future::LocalBoxFuture;
use rfd::AsyncFileDialog;
use std::{
    path::{Path, PathBuf},
    sync::Weak,
};
use winit::window::Window;

pub(super) type Choice<'s, T> = LocalBoxFuture<'s, Option<T>>;

#[derive(Default)]
pub(super) struct FilePicker {
    pub parent: Weak<Window>,
    input: WorkspaceInput,
    #[cfg(test)]
    pub file: Option<Choice<'static, PathBuf>>,
    #[cfg(test)]
    pub files: Option<Choice<'static, Vec<PathBuf>>>,
    #[cfg(test)]
    pub save: Option<Choice<'static, PathBuf>>,
    #[cfg(test)]
    pub folder: Option<Choice<'static, PathBuf>>,
}

impl FilePicker {
    pub fn new(input: WorkspaceInput) -> Self {
        Self {
            input,
            ..Self::default()
        }
    }

    pub fn pick_file<'s>(
        &mut self,
        cx: &Context<'s>,
        title: &str,
        filter: &str,
        extensions: &[&str],
    ) -> Choice<'s, PathBuf> {
        #[cfg(test)]
        if let Some(panel) = self.file.take() {
            return self.show(cx, panel);
        }
        let dialog = AsyncFileDialog::new()
            .set_title(title)
            .add_filter(filter, extensions);
        self.native(cx, dialog, async |dialog| {
            dialog.pick_file().await.map(PathBuf::from)
        })
    }

    pub fn pick_files<'s>(
        &mut self,
        cx: &Context<'s>,
        title: &str,
        filter: &str,
        extensions: &[&str],
    ) -> Choice<'s, Vec<PathBuf>> {
        #[cfg(test)]
        if let Some(panel) = self.files.take() {
            return self.show(cx, panel);
        }
        let dialog = AsyncFileDialog::new()
            .set_title(title)
            .add_filter(filter, extensions);
        self.native(cx, dialog, async |dialog| {
            let files = dialog.pick_files().await?;
            Some(files.into_iter().map(PathBuf::from).collect())
        })
    }

    pub fn save_file<'s>(
        &mut self,
        cx: &Context<'s>,
        title: &str,
        filter: &str,
        extensions: &[&str],
        name: String,
        directory: Option<PathBuf>,
    ) -> Choice<'s, PathBuf> {
        #[cfg(test)]
        if let Some(panel) = self.save.take() {
            return self.show(cx, panel);
        }
        let mut dialog = AsyncFileDialog::new()
            .set_title(title)
            .add_filter(filter, extensions)
            .set_file_name(name);
        if let Some(directory) = directory {
            dialog = dialog.set_directory(directory);
        }
        self.native(cx, dialog, async |dialog| {
            dialog.save_file().await.map(PathBuf::from)
        })
    }

    pub fn pick_folder<'s>(
        &mut self,
        cx: &Context<'s>,
        title: &str,
        directory: &Path,
    ) -> Choice<'s, PathBuf> {
        #[cfg(test)]
        if let Some(panel) = self.folder.take() {
            return self.show(cx, panel);
        }
        let dialog = AsyncFileDialog::new()
            .set_title(title)
            .set_directory(directory);
        self.native(cx, dialog, async |dialog| {
            dialog.pick_folder().await.map(PathBuf::from)
        })
    }

    fn native<'s, T: 'static>(
        &self,
        cx: &Context<'s>,
        dialog: AsyncFileDialog,
        present: impl AsyncFnOnce(AsyncFileDialog) -> Option<T> + 'static,
    ) -> Choice<'s, T> {
        let parent = self.parent.clone();
        let feedback = cx.clone();
        self.show(cx, async move {
            let Some(window) = parent.upgrade() else {
                feedback.report(dialogs::Message {
                    severity: ui::Severity::Error,
                    title: "Could not open file dialog",
                    explanation: "The editor window is unavailable.".into(),
                    details: "The file picker needs a live parent window.".into(),
                });
                return None;
            };
            // A running AppKit parent makes rfd present a sheet. A blocking
            // panel would pump another event loop inside winit's callback.
            let _native = crate::platform::menu::native_dialog();
            present(dialog.set_parent(&*window)).await
        })
    }

    fn show<'s, T: 'static>(
        &self,
        cx: &Context<'s>,
        panel: impl Future<Output = Option<T>> + 's,
    ) -> Choice<'s, T> {
        // Reserve input before another command can be admitted in this paint.
        let block = self.input.block();
        let executor = cx.executor();
        Box::pin(async move {
            let (send, receive) = oneshot::channel();
            // Dropping an rfd future doesn't dismiss a visible sheet. Only the
            // presentation outlives its requester, never the feature's continuation.
            executor
                .spawn(async move {
                    if !send.is_canceled() {
                        let result = panel.await;
                        let _ = send.send((block, result));
                    }
                })?
                .detach();
            let (_block, result) = receive.await.ok()?;
            result
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application::Application,
        editor::{Activities, status::Status},
    };

    #[test]
    fn only_a_started_panel_retains_input_after_its_requester_leaves() {
        let mut app = Application::new(|| {}, || {});
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let dialogs = dialogs::Dialogs::new(input.clone());
        let status = Status::default();
        let cx = Context::new(app.executor(), &activities, &dialogs, &status);
        let mut picker = FilePicker::new(input.clone());

        picker.file = Some(Box::pin(async {
            panic!("abandoned request opened a panel")
        }));
        let choice = picker.pick_file(&cx, "Open", "RAW", &["dng"]);
        assert!(input.is_blocked());
        drop(choice);
        app.drive();
        assert!(!input.is_blocked());

        let (dismiss, dismissed) = oneshot::channel();
        picker.file = Some(Box::pin(async { dismissed.await.unwrap() }));
        let choice = picker.pick_file(&cx, "Open", "RAW", &["dng"]);
        let task = cx
            .spawn(async move |_| {
                let _ = choice.await;
                panic!("retired workflow resumed");
            })
            .unwrap();
        app.drive();
        drop(task);
        app.drive();
        assert!(input.is_blocked());
        dismiss.send(Some("ignored".into())).unwrap();
        app.drive();
        assert!(!input.is_blocked());
        assert!(!dialogs.is_open());
    }

    #[test]
    fn cancellation_is_silent_but_a_missing_parent_reports_a_failure() {
        let mut app = Application::new(|| {}, || {});
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let mut dialogs = dialogs::Dialogs::new(input.clone());
        let status = Status::default();
        let cx = Context::new(app.executor(), &activities, &dialogs, &status);
        let mut picker = FilePicker::new(input.clone());

        picker.file = Some(Box::pin(async { None }));
        for missing_parent in [false, true] {
            let task = cx
                .executor()
                .spawn(picker.pick_file(&cx, "Open", "RAW", &["dng"]))
                .unwrap();
            app.drive();
            assert_eq!(task.get(), Some(&None));
            assert_eq!(dialogs.is_open(), missing_parent);
            if missing_parent {
                dialogs.answer_for_test("OK");
            }
            assert!(!input.is_blocked());
        }
    }
}
