use super::*;
use std::rc::Weak;

#[test]
fn held_mask_erase_and_donor_gestures_cannot_rebind_after_undo() {
    for (donor, erase) in [(false, false), (false, true), (true, false)] {
        with_search(editor(), |app, gate| {
            let (source, target) = app.enter(|e, cx| {
                let source = e.document.view().id().unwrap();
                let document = e.document.accepted();
                let target = document
                    .ids
                    .repair(document.project.source(source).unwrap())
                    .unwrap();
                let mut edit = e.edit_photo("Repair A").unwrap();
                edit.update(|project| {
                    project
                        .source_mut(source)
                        .unwrap()
                        .repairs
                        .add(crate::repair::Repair {
                            id: target,
                            origin: RepairOrigin::Manual,
                            mask: RepairMask::new([80, 80], [3, 3], vec![true; 9]).unwrap(),
                            offset: [20, 0],
                        })
                        .unwrap();
                })
                .unwrap();
                e.commit_project(edit).unwrap();
                e.begin_repair();
                queue(e, [110, 80], cx);
                e.select_repair(target);
                if donor {
                    let geometry = layout(e);
                    e.begin_donor_drag(geometry, screen_source_point(geometry, [101., 81.]));
                    e.drag_donor(geometry, screen_source_point(geometry, [111., 86.]));
                    assert!(
                        e.repair_session()
                            .unwrap()
                            .edit
                            .borrow()
                            .donor_draft
                            .is_some()
                    );
                } else {
                    e.begin_repair_mask(Some(target));
                    let session = e.repair_session().unwrap();
                    let mut draft = session.mask_draft_mut().unwrap();
                    if erase {
                        draft.pixels.clear();
                    } else {
                        draft.pixels.insert([83, 80]);
                    }
                }
                (source, target)
            });
            let call = gate.next(app);
            app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
            call.complete(Ok(SearchOutcome::Candidate([20, 0])));
            settled(app);
            let replacement = app.read(|e| {
                let document = e.document.accepted();
                let repair = document
                    .repairs(source)
                    .unwrap()
                    .repairs()
                    .iter()
                    .find(|repair| repair.mask.origin() == [110, 80])
                    .unwrap();
                assert!(repair.id.0 > target.0, "Undo must not reissue A's ID");
                assert_eq!(
                    e.effective_repairs(source),
                    e.document.accepted().repairs(source).unwrap().repairs()
                );
                e.document.accepted().project.clone()
            });
            app.enter(|e, cx| {
                if donor {
                    e.end_donor_drag();
                } else {
                    e.commit_repair_mask(cx);
                }
                assert!(
                    !e.donor_search_pending(),
                    "a stale gesture must not start a new search"
                );
                assert_eq!(e.document.accepted().project, replacement);
                assert!(e.repairing());
                let discarded = if donor { "Donor move" } else { "Stroke" };
                assert!(
                    e.status
                        .get()
                        .starts_with(&format!("{discarded} discarded: the repair changed")),
                    "{}",
                    e.status
                );
            });
        });
    }
}

#[test]
fn completed_repair_undo_redo_preserves_the_repair_owner_and_can_continue_drawing() {
    with_search(editor(), |app, gate| {
        let before = app.read(|e| e.document.accepted().project.clone());
        let interaction = app.enter(|e, cx| {
            e.begin_repair();
            e.document.viewer.visit.repair.brush_size().set(17);
            queue(e, [80, 80], cx);
            Rc::downgrade(&e.repair_session().unwrap())
        });
        gate.next(app)
            .complete(Ok(SearchOutcome::Candidate([20, 0])));
        settled(app);
        app.update(|e| e.repair_session().unwrap().edit.borrow_mut().show_masks = false);
        let after = app.read(|e| e.document.accepted().project.clone());
        assert_ne!(before, after);
        for (direction, expected) in [
            (history::Direction::Undo, &before),
            (history::Direction::Redo, &after),
        ] {
            app.enter(|e, cx| e.restore_history(direction, cx));
            app.read(|e| {
                assert_eq!(&e.document.accepted().project, expected);
                assert!(Weak::ptr_eq(
                    &interaction,
                    &Rc::downgrade(&e.repair_session().unwrap())
                ));
                assert_eq!(e.document.viewer.visit.repair.brush_size().get(), 17);
                assert!(!e.repair_outlines());
            });
        }
        app.enter(|e, cx| {
            queue(e, [110, 80], cx);
        });
        gate.next(app)
            .complete(Ok(SearchOutcome::Candidate([20, 0])));
        settled(app);
        app.read(|e| {
            assert_eq!(
                e.document
                    .accepted()
                    .repairs(e.document.view().id().unwrap())
                    .unwrap()
                    .repairs()
                    .len(),
                3
            );
            assert!(Weak::ptr_eq(
                &interaction,
                &Rc::downgrade(&e.repair_session().unwrap())
            ));
        });
    });
}

#[test]
fn pending_search_survives_compatible_history_and_publishes_into_the_restored_grade() {
    with_search(editor(), |app, gate| {
        let before = app.read(|e| e.document.accepted().project.clone());
        let interaction = app.enter(|e, cx| {
            let mut edit = e.edit_project("Exposure").unwrap();
            edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.75)
                .unwrap();
            e.commit_project(edit).unwrap();
            e.begin_repair();
            queue(e, [80, 80], cx);
            Rc::downgrade(&e.repair_session().unwrap())
        });
        let call = gate.next(app);
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(e.donor_search_pending());
            assert!(Weak::ptr_eq(
                &interaction,
                &Rc::downgrade(&e.repair_session().unwrap())
            ));
            assert_eq!(e.history_label(history::Direction::Redo), Some("Exposure"));
        });
        assert!(!call.cancelled.is_cancelled());
        call.complete(Ok(SearchOutcome::Candidate([20, 0])));
        settled(app);
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project.input.film_baseline().exposure,
                before.input.film_baseline().exposure
            );
            assert_eq!(
                e.document
                    .accepted()
                    .repairs(e.document.view().id().unwrap())
                    .unwrap()
                    .repairs()
                    .len(),
                2
            );
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Add repair")
            );
            assert_eq!(e.history_label(history::Direction::Redo), None);
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        app.read(|e| assert_eq!(e.document.accepted().project, before));
    });
}

#[test]
fn pending_search_cannot_publish_after_history_changes_its_neutral_input_or_repair_target() {
    for change_input in [false, true] {
        with_search(editor(), |app, gate| {
            let before = app.read(|e| e.document.accepted().project.clone());
            let interaction = app.enter(|e, cx| {
                let source = e.document.view().id().unwrap();
                let mut edit = e.edit_project("Search basis").unwrap();
                edit.update(|project| {
                    if change_input {
                        project.set_gamma(0.7);
                    } else {
                        project
                            .source_mut(source)
                            .unwrap()
                            .repairs
                            .set_offset(RepairId(1), [40, 0])
                            .unwrap();
                    }
                })
                .unwrap();
                e.commit_project(edit).unwrap();
                e.begin_repair();
                if change_input {
                    queue(e, [80, 80], cx);
                } else {
                    change_support(e, cx);
                }
                Rc::downgrade(&e.repair_session().unwrap())
            });
            let call = gate.next(app);
            app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
            app.read(|e| assert_eq!(e.document.accepted().project, before));
            assert!(!call.cancelled.is_cancelled());
            call.complete(Ok(SearchOutcome::Candidate([20, 0])));
            settled(app);
            app.read(|e| {
                assert_eq!(e.document.accepted().project, before);
                assert_eq!(e.history_label(history::Direction::Undo), None);
                assert_eq!(
                    e.history_label(history::Direction::Redo),
                    Some("Search basis")
                );
                assert!(Weak::ptr_eq(
                    &interaction,
                    &Rc::downgrade(&e.repair_session().unwrap())
                ));
                assert!(
                    e.status.get().contains("changed during donor search"),
                    "{}",
                    e.status
                );
            });
        });
    }
}

#[test]
fn redo_removal_prevents_a_pending_support_change_from_resurrecting_the_repair() {
    with_search(editor(), |app, gate| {
        app.enter(|e, cx| {
            let source = e.document.view().id().unwrap();
            let mut edit = e.edit_photo("Remove repair").unwrap();
            edit.try_update(|project| {
                project
                    .source_mut(source)
                    .unwrap()
                    .repairs
                    .remove(RepairId(1))
            })
            .unwrap();
            e.commit_project(edit).unwrap();
            e.restore_history(history::Direction::Undo, cx);
            e.begin_repair();
            change_support(e, cx);
        });
        let call = gate.next(app);
        app.enter(|e, cx| e.restore_history(history::Direction::Redo, cx));
        let removed = app.read(|e| e.document.accepted().project.clone());
        call.complete(Ok(SearchOutcome::Candidate([20, 0])));
        settled(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project, removed);
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Remove repair")
            );
            assert!(e.repairing());
        });
    });
}
