use super::{
    tests::{hold_preparation, unprepared_fixture},
    *,
};
use crate::application::test_support::with_application;
use futures_channel::oneshot;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn retiring_batch_preparation_releases_its_owner_without_retiring_shared_work_or_its_successor() {
    for polled in [false, true] {
        for failed in [false, true] {
            let (editor, _files) = unprepared_fixture();
            let accepted = editor.document.accepted().project.clone();
            with_application(editor, |app| {
                let (reply, metadata, old) = app.enter(|editor, cx| {
                    let (reply, metadata) = hold_preparation(editor);
                    start_review(
                        editor,
                        editor.document.accepted().project.source_ids().collect(),
                        cx,
                    );
                    assert!(editor.document.auto_crop.active());
                    let state = editor.document.auto_crop.current().unwrap();
                    (reply, metadata, Rc::downgrade(&state))
                });
                if polled {
                    app.pump();
                }
                app.update(Editor::end_tool);
                app.pump();
                assert!(
                    old.upgrade().is_none(),
                    "the preparation continuation must not keep its tool observation alive"
                );
                app.read(|editor| {
                    assert!(
                        editor.document.photos.spatial.preparing(),
                        "shared work has an independent owner"
                    );
                    assert!(!editor.document.auto_crop.active());
                });
                reply
                    .send(if failed {
                        Err("held preparation failure".into())
                    } else {
                        Ok(Some(metadata))
                    })
                    .unwrap();
                app.run_until(LIMIT, |editor| !editor.document.photos.spatial.preparing());
                app.pump();
                let successor = app.update(|editor| {
                    editor.begin_crop();
                    let state = editor.document.crop_state().unwrap();
                    state.borrow_mut().draft.size = [17, 19];
                    state
                });
                app.read(|editor| {
                    assert!(
                        editor.cropping(),
                        "a retired batch cannot finish its successor"
                    );
                    assert!(!editor.document.auto_crop.active());
                    assert_eq!(editor.document.accepted().project, accepted);
                });
                assert_eq!(successor.borrow().draft.size, [17, 19]);

                let (reply, metadata) = app.enter(|editor, cx| {
                    let held = hold_preparation(editor);
                    start_review(
                        editor,
                        editor.document.accepted().project.source_ids().collect(),
                        cx,
                    );
                    held
                });
                reply.send(Ok(Some(metadata))).unwrap();
                app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
                app.update(|editor| editor.finish_auto_crop(true));
                app.read(|editor| {
                    assert!(!editor.document.auto_crop.active());
                    assert!(
                        editor
                            .document
                            .accepted()
                            .project
                            .sources
                            .iter()
                            .all(|source| source.crop.is_some())
                    );
                    assert_eq!(
                        editor.history_label(history::Direction::Undo),
                        Some("Auto-crop")
                    );
                });
            });
        }
    }
}

#[test]
fn replacing_the_document_retires_a_preparing_batch_and_its_publication_rights() {
    for polled in [false, true] {
        let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
        assert!(
            editor.source_backend.is_some(),
            "the replacement must have real preparation services"
        );
        with_application(editor, |app| {
            let (reply, state) = app.enter(|editor, cx| {
                let (reply, receive) = oneshot::channel();
                editor.document.photos.spatial.set_reply(receive);
                start_review(
                    editor,
                    editor.document.accepted().project.source_ids().collect(),
                    cx,
                );
                let state = editor.document.auto_crop.current().unwrap();
                (reply, Rc::downgrade(&state))
            });
            if polled {
                app.pump();
            }
            app.enter(|editor, _| editor.new_project());
            app.run_until(LIMIT, |editor| !editor.interaction_blocked());
            assert!(state.upgrade().is_none());
            app.pump();
            assert!(reply.send(Ok(Some(Default::default()))).is_err());
            app.read(|editor| {
                assert!(!editor.document.auto_crop.active());
                assert!(!editor.document.photos.spatial.preparing());
                assert!(editor.document.accepted().project.sources.is_empty());
                assert_eq!(editor.history_label(history::Direction::Undo), None);
            });
        });
    }
}

#[test]
fn captured_loaded_source_keys_accept_locator_aliases_but_reject_foreign_inputs() {
    for foreign in [false, true] {
        let (mut editor, directory) = super::tests::fixture();
        let id = editor.document.view().id().unwrap();
        let path = editor.document.accepted().source_path(id).unwrap();
        let alias = directory.path().join("alias");
        std::fs::create_dir(&alias).unwrap();
        let locator = alias.join("..").join(path.file_name().unwrap());
        std::fs::remove_dir(&alias).unwrap();
        {
            let photo_view = editor.document.view();
            let mut ready = photo_view.loaded_mut().unwrap();
            let file = if foreign {
                thumbnails::FileKey::from_locator(&directory.path().join("foreign.ARW"))
            } else {
                ready.key.file().clone()
            };
            ready.key = crate::source::SourceKey::for_load(&locator, file, ready.key.development());
        }
        let before = editor.document.accepted().project.clone();
        editor.begin_auto_crop_review(vec![id]);
        if foreign {
            assert!(!editor.auto_crop_valid());
            assert!(editor.auto_crop_preview(id).is_none());
            assert!(
                !editor
                    .tool_presentation()
                    .unwrap()
                    .actions
                    .primary()
                    .unwrap()
                    .enabled
            );
            editor.finish_auto_crop(true);
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(history::Direction::Undo), None);
        } else {
            assert!(
                editor.auto_crop_valid(),
                "captured source identity, not a redundant live locator lookup, qualifies the lease"
            );
            assert!(editor.auto_crop_preview(id).is_some());
            editor.finish_auto_crop(true);
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .source(id)
                    .unwrap()
                    .crop
                    .is_some()
            );
            assert!(!editor.document.auto_crop.active());
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Auto-crop")
            );
        }
    }
}
