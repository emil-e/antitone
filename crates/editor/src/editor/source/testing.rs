use super::*;
use futures_channel::oneshot;

// Controller fixtures that install a selected source without running acquisition
// still need the visit's captured demand.
pub(in crate::editor) fn capture_selected_demand(editor: &mut Editor) {
    let id = editor.document.viewer.id().expect("selected fixture photo");
    editor.document.viewer.acquisition_mut().demand =
        Some(demand(&editor.document.accepted(), id).expect("registered fixture photo"));
}

pub(in crate::editor) fn complete(editor: &mut Editor, result: Result<NativePhoto, String>) {
    editor.source_result(result);
}

pub(in crate::editor) fn pending(
    editor: &mut Editor,
    cx: &UiContext<'_, Editor>,
) -> oneshot::Sender<Result<NativePhoto, String>> {
    let (reply, result) = oneshot::channel();
    editor.document.viewer.acquisition_mut().task = cx.spawn(move |cx| async move {
        if let Ok(result) = result.await {
            cx.update(|editor| editor.source_result(result));
        }
        None
    });
    reply
}
