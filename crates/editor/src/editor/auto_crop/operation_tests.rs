use super::*;

use super::tests::{hold_preparation, unprepared_fixture};
use crate::application::test_support::{TestApplication, with_application};
use crate::editor::crop_editor::tests::request_auto_crop;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(5);

#[test]
fn photo_proposal_state_is_not_redirected_to_supersession_and_releases_without_cycles() {
    for poll_before_retirement in [false, true] {
        let (editor, _files) = unprepared_fixture();
        let accepted = editor.document.accepted().project.clone();
        with_application(editor, |app| {
            let (reply, metadata, old) = app.enter(|editor, cx| {
                editor.begin_crop();
                let state = editor.document.crop_state().unwrap();
                let (reply, metadata) = hold_preparation(editor);
                request_auto_crop(editor.document.viewer.id().unwrap(), editor, cx);
                assert!(editor.document.crop_auto_crop_pending());
                (reply, metadata, state)
            });
            if poll_before_retirement {
                app.pump();
            }
            app.update(Editor::end_tool);
            app.pump();
            app.read(|editor| assert!(editor.document.spatial.preparing()));
            assert_eq!(
                std::rc::Rc::strong_count(&old),
                1,
                "retired task releases UI state while independent preparation is still waiting"
            );

            old.borrow_mut().draft.size = [23, 29];
            let old_draft = old.borrow().draft;

            reply.send(Ok(Some(metadata))).unwrap();
            app.run_until(LIMIT, |editor| !editor.document.spatial.preparing());
            app.pump();
            let new = app.update(|editor| {
                editor.begin_crop();
                let state = editor.document.crop_state().unwrap();
                state.borrow_mut().draft.size = [17, 19];
                state
            });
            assert!(!std::rc::Rc::ptr_eq(&old, &new));
            let new_draft = new.borrow().draft;
            assert_eq!(
                old.borrow().draft,
                old_draft,
                "retired continuation cannot publish"
            );
            assert_eq!(
                new.borrow().draft,
                new_draft,
                "replacement is a different state target"
            );
            app.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
            let old_weak = std::rc::Rc::downgrade(&old);
            drop(old);
            app.run_until(LIMIT, |_| old_weak.upgrade().is_none());

            // Positive control: the successor can request and accept its own proposal.
            app.enter(|editor, cx| {
                request_auto_crop(editor.document.viewer.id().unwrap(), editor, cx);
                assert!(editor.document.crop_auto_crop_pending());
            });
            app.run_until(LIMIT, |editor| !editor.document.crop_auto_crop_pending());
            assert_ne!(new.borrow().draft, new_draft);
            app.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
            let new_weak = std::rc::Rc::downgrade(&new);
            app.update(Editor::end_tool);
            drop(new);
            app.run_until(LIMIT, |_| new_weak.upgrade().is_none());
        });
    }
}

fn request(app: &mut TestApplication<'_, Editor>) {
    let (send, metadata) = app.enter(|editor, cx| {
        let held = hold_preparation(editor);
        start_review(
            editor,
            editor.document.accepted().project.source_ids().collect(),
            cx,
        );
        assert!(!editor.document.auto_crop.reviewing());
        held
    });
    send.send(Ok(Some(metadata))).unwrap();
    app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
    app.read(|editor| assert!(editor.auto_crop_valid(), "{}", editor.status));
}

#[test]
fn a_one_photo_batch_reviews_the_explicit_photo_instead_of_seeding_manual_crop() {
    let (mut editor, _files) = unprepared_fixture();
    let current = editor.document.viewer.id().unwrap();
    let photo = editor.document.accepted().project.sources[1].id;
    assert_ne!(photo, current);
    let document = editor.document.accepted();
    editor
        .document
        .roll_selection
        .reconcile(&document.project, Some(current));
    assert!(editor.document.roll_selection.contains(current));
    assert!(!editor.document.roll_selection.contains(photo));
    with_application(editor, |app| {
        let (reply, metadata) = app.enter(|editor, cx| {
            let held = hold_preparation(editor);
            start_review(editor, vec![photo], cx);
            held
        });
        reply.send(Ok(Some(metadata))).unwrap();
        app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
        app.update(|editor| {
            assert!(editor.document.crop_edit().is_none());
            assert_eq!(editor.document.viewer.id(), Some(current));
            let review = editor.document.auto_crop.snapshot().unwrap();
            assert_eq!(review.entries.len(), 1);
            assert_eq!(review.entries[0].source, photo);
            assert!(editor.auto_crop_preview(current).is_none());
            assert!(editor.auto_crop_preview(photo).is_some());
            editor.finish_auto_crop(true);
        });
        app.run_until(LIMIT, |editor| !editor.document.auto_crop.active());
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .source(photo)
                    .unwrap()
                    .crop
                    .is_some()
            );
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .sources
                    .iter()
                    .filter(|source| source.id != photo)
                    .all(|source| source.crop.is_none())
            );
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Auto-crop")
            );
            assert!(editor.document.crop_edit().is_none());
        });
    });
}

#[test]
fn a_photo_proposal_only_seeds_its_own_existing_crop_without_accepting_an_edit() {
    let (mut editor, _files) = unprepared_fixture();
    editor.begin_crop();
    let current = editor.document.viewer.id().unwrap();
    let other = editor.document.accepted().project.sources[1].id;
    let before = editor.document.crop_edit().unwrap().draft;
    let accepted = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        let (reply, metadata) = app.enter(|editor, cx| {
            let held = hold_preparation(editor);
            request_auto_crop(other, editor, cx);
            assert!(!editor.document.spatial.preparing());
            assert!(!editor.document.crop_auto_crop_pending());
            assert_eq!(editor.document.crop_edit().unwrap().draft, before);
            request_auto_crop(current, editor, cx);
            held
        });
        reply.send(Ok(Some(metadata))).unwrap();
        app.run_until(LIMIT, |editor| !editor.document.crop_auto_crop_pending());
        app.read(|editor| {
            assert_ne!(editor.document.crop_edit().unwrap().draft, before);
            assert!(!editor.document.auto_crop.reviewing());
            assert!(!editor.document.auto_crop.active());
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(editor.history_label(history::Direction::Undo), None);
        });
    });
}

#[test]
fn apply_accepts_the_current_batch_atomically_and_ends_the_interaction() {
    let (editor, _files) = super::tests::fixture();
    let accepted = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        request(app);
        let expected = app.update(|editor| {
            let expected: Vec<_> = editor
                .document
                .auto_crop
                .snapshot()
                .unwrap()
                .entries
                .iter()
                .map(|entry| (entry.source, entry.draft))
                .collect();
            assert_eq!(
                editor.document.accepted().project,
                accepted,
                "review has not accepted a crop"
            );
            editor.finish_auto_crop(true);
            assert!(
                !editor.document.auto_crop.active(),
                "acceptance and tool completion are one action"
            );
            editor.finish_auto_crop(true);
            expected
        });
        app.read(|editor| {
            assert!(!editor.document.auto_crop.reviewing());
            for (id, crop) in expected {
                assert_eq!(
                    editor.document.accepted().project.source(id).unwrap().crop,
                    crop
                );
            }
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Auto-crop")
            );
        });
    });
}

#[test]
fn a_crop_review_never_waits_for_or_applies_photo_orientation() {
    let (editor, _files) = super::tests::fixture();
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        let pending = app.enter(|editor, cx| {
            let pending = editor.program_photo_turns();
            start_review(editor, before.source_ids().collect(), cx);
            pending
        });
        app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
        app.update(|editor| editor.finish_auto_crop(true));
        app.read(|editor| {
            let mut project = editor.document.accepted().project.clone();
            for id in before.source_ids() {
                assert!(project.source_mut(id).unwrap().crop.take().is_some());
            }
            assert_eq!(project, before);
        });
        drop(pending);
    });
}

#[test]
fn history_retains_batch_proposals_and_apply_validates_the_restored_crops() {
    for changed_crop in [false, true] {
        let (editor, _files) = super::tests::fixture();
        let source = editor.document.accepted().project.sources[0].id;
        let mut edit = editor.edit_project("Before review").unwrap();
        edit.update(|project| {
            if changed_crop {
                project.source_mut(source).unwrap().crop =
                    Some(Crop::from_region([200, 150, 100, 90].into()));
            } else {
                project.rendering.grain.amount = 0.12;
            }
        })
        .unwrap();
        editor.commit_project(edit).unwrap();
        with_application(editor, |app| {
            request(app);
            let review = app.read(|editor| editor.document.auto_crop.current().unwrap());
            let proposals: Vec<_> = review
                .borrow()
                .draft()
                .unwrap()
                .entries
                .iter()
                .map(|entry| entry.draft)
                .collect();
            app.enter(|editor, cx| editor.restore_history(history::Direction::Undo, cx));
            let restored = app.read(|editor| {
                assert!(Rc::ptr_eq(
                    &review,
                    &editor.document.auto_crop.current().unwrap()
                ));
                assert_eq!(editor.auto_crop_valid(), !changed_crop);
                editor.document.accepted().project.clone()
            });
            assert_eq!(
                review
                    .borrow()
                    .draft()
                    .unwrap()
                    .entries
                    .iter()
                    .map(|entry| entry.draft)
                    .collect::<Vec<_>>(),
                proposals
            );
            drop(review);
            app.update(|editor| editor.finish_auto_crop(true));
            app.read(|editor| {
                if changed_crop {
                    assert_eq!(editor.document.accepted().project, restored);
                    assert!(editor.document.auto_crop.reviewing());
                    assert_eq!(
                        editor.history_label(history::Direction::Redo),
                        Some("Before review")
                    );
                } else {
                    assert!(!editor.document.auto_crop.active(), "{}", editor.status);
                    assert_eq!(
                        editor.document.accepted().project.rendering,
                        restored.rendering
                    );
                    assert_eq!(
                        editor.history_label(history::Direction::Undo),
                        Some("Auto-crop")
                    );
                }
            });
        });
    }
}

#[test]
fn apply_respects_a_live_grade_edit_and_preserves_it_after_commit() {
    let (mut editor, _files) = super::tests::fixture();
    let before = editor.document.accepted().project.clone();
    let photo = before.sources[0].id;
    editor.begin_auto_crop_review(vec![photo]);
    let proposal = editor.auto_crop_preview(photo).unwrap().unwrap();
    let mut grade = editor.edit_project("Exposure").unwrap();
    let exposure = before.grade.exposure + 0.5;
    grade
        .update(|project| project.grade.exposure = exposure)
        .unwrap();

    editor.finish_auto_crop(true);
    assert!(editor.document.auto_crop.reviewing());
    assert_eq!(editor.document.accepted().project, before);
    assert_eq!(editor.document.project_snapshot().grade.exposure, exposure);
    assert_eq!(editor.history_label(history::Direction::Undo), None);

    editor.commit_project(grade).unwrap();
    editor.finish_auto_crop(true);
    assert!(!editor.document.auto_crop.active());
    let mut expected = before;
    expected.grade.exposure = exposure;
    expected.source_mut(photo).unwrap().crop = Some(proposal);
    assert_eq!(editor.document.accepted().project, expected);
    assert_eq!(
        editor.history_label(history::Direction::Undo),
        Some("Auto-crop")
    );
}

#[test]
fn rejected_apply_keeps_the_review_without_history_and_a_valid_retry_can_accept() {
    let (editor, _files) = super::tests::fixture();
    with_application(editor, |app| {
        request(app);
        let (id, changed) = app.update(|editor| {
            let id = editor
                .document
                .accepted()
                .project
                .source_ids()
                .next_back()
                .unwrap();
            editor
                .document
                .fixture()
                .project
                .source_mut(id)
                .unwrap()
                .crop = Some(Crop::from_region([200, 150, 100, 90].into()));
            let changed = editor.document.accepted().project.clone();
            editor.finish_auto_crop(true);
            (id, changed)
        });
        app.update(|editor| {
            assert_eq!(
                editor.document.accepted().project,
                changed,
                "reject the whole batch, not a valid prefix"
            );
            assert!(editor.document.auto_crop.reviewing());
            assert_eq!(editor.history_label(history::Direction::Undo), None);
            editor
                .document
                .fixture()
                .project
                .source_mut(id)
                .unwrap()
                .crop = None;
            assert!(editor.auto_crop_valid());
            editor.finish_auto_crop(true);
        });
        app.read(|editor| {
            assert!(!editor.document.auto_crop.active());
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Auto-crop")
            );
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .sources
                    .iter()
                    .all(|source| source.crop.is_some())
            );
        });
    });
}

#[test]
fn cancelling_a_review_discards_its_margin_and_the_next_batch_can_apply() {
    let (editor, _files) = super::tests::fixture();
    let accepted = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        request(app);
        let id = accepted.sources[0].id;
        let initial = app.update(|editor| {
            assert_eq!(editor.auto_crop_margin(), 0.5);
            let initial = editor.auto_crop_preview(id).unwrap().unwrap();
            editor.adjust_auto_crop_margin(1.5);
            assert_ne!(editor.auto_crop_preview(id).unwrap().unwrap(), initial);
            editor.finish_auto_crop(false);
            initial
        });
        app.pump();
        app.read(|editor| {
            assert!(!editor.document.auto_crop.active());
            assert!(!editor.document.auto_crop.reviewing());
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(editor.history_label(history::Direction::Undo), None);
        });
        request(app);
        app.update(|editor| {
            assert_eq!(editor.auto_crop_margin(), framing::DEFAULT_MARGIN_PERCENT);
            assert_eq!(editor.auto_crop_preview(id), Some(Some(initial)));
            editor.finish_auto_crop(true);
        });
        app.run_until(LIMIT, |editor| !editor.document.auto_crop.active());
        app.read(|editor| {
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Auto-crop")
            )
        });
    });
}
