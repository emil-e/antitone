#[cfg(test)]
mod publication_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
use super::document::Document;
use super::{ActivityOptions, Editor, UiContext, dialogs};
use std::path::PathBuf;

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum WritePhase {
    BeforeWrite,
    Published,
}

#[cfg(test)]
pub(super) type WriteObserver = dyn Fn(WritePhase) + Send + Sync;

/// The document owns publication of its written baseline independently of a caller's next action.
#[derive(Default)]
pub(super) struct State {
    task: Option<crate::application::Task<()>>,
}

impl State {
    pub fn pending(&self) -> bool {
        self.task.is_some()
    }
}

impl Editor {
    pub(super) fn start_save(
        &mut self,
        path: PathBuf,
        policy: crate::project::Save,
        cx: &UiContext<'_, Self>,
    ) -> Option<futures_channel::oneshot::Receiver<bool>> {
        let (send, receive) = futures_channel::oneshot::channel();

        let save = match self
            .document
            .editing
            .begin_save(self.document.photos.spatial.ready())
        {
            Ok(save) => save,
            Err(_) => {
                self.status
                    .set("Finish or cancel the current edit before saving");
                return None;
            }
        };

        let activity = self
            .activities
            .start(ActivityOptions::new("Saving project…").modal());
        let destination = self.document.external_edit.destination();
        self.document.write.task = cx.spawn(move |cx| async move {
            let result = save
                .write(path, policy, move |saved| {
                    destination.map_or(Ok(()), |host| host.saved(saved))
                })
                .await
                .map_err(|error| error.to_string());
            drop(activity);
            let succeeded = result.is_ok();
            cx.update(|editor| {
                editor.document.write = State::default();
                match result {
                    Ok(notification) => {
                        if editor.document.external_edit.session.is_none() {
                            editor
                                .record_recent_project(editor.document.accepted().path.as_deref());
                        }
                        editor.welcome = false;
                        editor.status.set("Project saved");
                        if let Err(error) = notification {
                            editor.external_failed(format!(
                                "The project was saved, but could not be linked: {error}"
                            ));
                        }
                    }
                    Err(error) => {
                        editor.status.set(format!("Save failed: {error}"));
                        editor.save_failed(error);
                    }
                }
            });
            let _ = send.send(succeeded);
        });
        self.document.write.pending().then_some(receive)
    }

    pub(super) fn save_failed(&mut self, details: String) {
        drop(self.dialogs.report(dialogs::Message {
            severity: super::ui::Severity::Error,
            title: "Could not save project",
            explanation: "Your edits are still in memory and the destination file was not replaced. Review the details, then try saving again.".into(),
            details,
        }));
    }
}
