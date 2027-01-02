use super::*;
use futures_channel::oneshot;

// Controller fixtures that install a selected source without running acquisition
// still need the visit's file identity.
pub(in crate::editor) fn capture_selected_demand(editor: &mut Editor) {
    let id = editor.document.view().id().expect("selected fixture photo");
    let document = editor.document.accepted();
    editor.document.view().acquisition_mut().registration =
        Some(registration(&document, id).expect("registered fixture photo"));
}

pub(in crate::editor) fn complete(editor: &mut Editor, result: Result<Arc<LoadedSource>, String>) {
    editor.source_result(result);
}

pub(in crate::editor) fn pending(
    editor: &mut Editor,
    cx: &UiContext<'_, Editor>,
) -> oneshot::Sender<Result<Arc<LoadedSource>, String>> {
    let (reply, result) = oneshot::channel();
    editor.document.view().acquisition_mut().task = cx.spawn(move |cx| async move {
        if let Ok(result) = result.await {
            cx.update(|editor| editor.source_result(result));
        }
        None
    });
    reply
}
