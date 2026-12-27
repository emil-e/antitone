use super::*;
use crate::repair::SearchOutcome;
use std::time::Duration;

mod departure;
mod history_tests;
mod roll_changes;
mod snapshot_tests;

fn capture(e: &Editor) -> crate::image_recipe::ImageRecipe {
    e.document.repair_preview().unwrap()
}

fn paint(app: &mut TestApplication<'_, Editor>) {
    let ctx = egui::Context::default();
    app.enter(|e, cx| {
        frame(e, &ctx, vec![], cx);
    });
}

fn layout(e: &mut Editor) -> crate::viewport::CanvasLayout {
    let area = e.document.view().loaded().unwrap().area();
    e.document.view().viewport_mut().layout_composition(
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(864., 576.)),
        Composition::new(area, Default::default(), Default::default()).unwrap(),
        1.,
    )
}

#[test]
fn held_drag_completion_is_preview_only_and_release_records_the_accepted_edit() {
    let mut e = editor();
    let source = e.document.view().id().unwrap();
    e.begin_repair();
    let original = e.document.accepted().repairs(source).unwrap().clone();
    let geometry = layout(&mut e);
    e.begin_donor_drag(geometry, screen_source_point(geometry, [81., 51.]));
    e.drag_donor(geometry, screen_source_point(geometry, [91., 56.]));
    let captured = capture(&e);
    assert_eq!(captured.repairs[0].offset, [40, 5]);
    assert_eq!(e.document.accepted().repairs(source), Some(&original));
    e.end_donor_drag();
    assert_eq!(
        e.document.accepted().repairs(source).unwrap().repairs()[0].offset,
        [40, 5]
    );
    assert_eq!(
        e.history_label(history::Direction::Undo),
        Some("Move repair donor")
    );
    assert_eq!(captured.repairs[0].offset, [40, 5]);
}

use super::super::search_testing::Gate;
use crate::application::test_support::{TestApplication, with_application};

fn queue(
    e: &mut Editor,
    origin: [u32; 2],
    cx: &UiContext<'_, Editor>,
) -> super::super::PendingStroke {
    e.begin_repair_mask(None);
    e.repair_session().unwrap().mask_draft_mut().unwrap().pixels = (origin[1]..origin[1] + 3)
        .flat_map(|y| (origin[0]..origin[0] + 3).map(move |x| [x, y]))
        .collect();
    e.commit_repair_mask(cx);
    e.pending_repair_strokes().last().unwrap().clone()
}

fn with_search(e: Editor, test: impl FnOnce(&mut TestApplication<'_, Editor>, &Gate)) {
    let mut e = e;
    let gate = Gate::install(&mut e);
    with_application(e, |app| test(app, &gate));
}

fn settled(app: &mut TestApplication<'_, Editor>) {
    app.run_until(Duration::from_secs(5), |e| !e.donor_search_pending());
}

#[test]
fn pending_stroke_has_no_donor_or_saved_instruction_then_accepts_only_the_search_result() {
    with_search(editor(), |app, gate| {
        let before = app.read(|e| (e.document.accepted().project.clone(), e.document.dirty()));
        let stroke = app.enter(|e, cx| {
            e.begin_repair();
            let stroke = queue(e, [80, 80], cx);
            assert_eq!(e.document.accepted().project, before.0);
            assert_eq!(e.document.dirty(), before.1);
            assert!(e.donor_search_pending());
            assert!(e.donor_regions().is_empty());
            assert!(e.document_command_available());
            assert!(e.history_available());
            assert_eq!(e.history_label(history::Direction::Undo), None);
            stroke
        });
        let call = gate.next(app);
        assert_eq!(call.input.mask, stroke.mask);
        call.complete(Ok(SearchOutcome::Candidate([20, 0])));
        settled(app);
        app.read(|e| {
            let document = e.document.accepted();
            let stored = document
                .repairs(stroke.photo.id)
                .unwrap()
                .repairs()
                .last()
                .unwrap();
            assert_eq!(stored.mask, stroke.mask);
            assert_eq!(stored.offset, [20, 0]);
            let region = &e.donor_regions()[0];
            assert_eq!(region.donor.x as i32 - region.target.x as i32, 20);
            assert!(
                e.document
                    .view()
                    .preview()
                    .working
                    .completed_capture()
                    .is_none(),
                "publication must not wait for a rendered frame"
            );
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Add repair")
            );
        });
    });
}

#[test]
fn failed_heal_keeps_the_completed_search_donor_draggable() {
    with_search(coherent_editor(), |app, gate| {
        let origin = app.read(|e| {
            let a = e.document.view().loaded().unwrap().area();
            [a.x, a.y]
        });
        let stroke = app.enter(|e, cx| queue(e, origin, cx));
        gate.next(app)
            .complete(Ok(SearchOutcome::Candidate([30, 0])));
        settled(app);
        paint(app);
        app.run_until(Duration::from_secs(15), |e| {
            e.repair_render_state() == "Repair failed"
                && e.document
                    .view()
                    .preview()
                    .working
                    .completed_capture()
                    .is_some()
        });
        app.update(|e| {
            assert_eq!(e.repair_render_state(), "Repair failed");
            assert!(e.document.view().preview().working.error().is_none());
            let geometry = layout(e);
            let start =
                screen_source_point(geometry, [origin[0] as f64 + 31., origin[1] as f64 + 1.]);
            assert!(e.donor_at(geometry, start));
            e.begin_donor_drag(geometry, start);
            e.drag_donor(
                geometry,
                screen_source_point(geometry, [origin[0] as f64 + 41., origin[1] as f64 + 6.]),
            );
            e.end_donor_drag();
            assert_eq!(
                e.document
                    .accepted()
                    .repairs(stroke.photo.id)
                    .unwrap()
                    .repairs()
                    .last()
                    .unwrap()
                    .offset,
                [40, 5]
            );
            assert_eq!(
                e.repair_render_state(),
                "Repairs pending",
                "an obsolete failure does not describe the new donor"
            );
        });
    });
}

fn change_support(e: &mut Editor, cx: &UiContext<'_, Editor>) {
    e.begin_repair_mask(Some(RepairId(1)));
    e.repair_session()
        .unwrap()
        .mask_draft_mut()
        .unwrap()
        .pixels
        .insert([53, 50]);
    e.commit_repair_mask(cx);
}

#[test]
fn changed_support_keeps_the_previous_instruction_until_search_finishes() {
    with_search(editor(), |app, gate| {
        let (source, previous) = app.enter(|e, cx| {
            e.begin_repair();
            let source = e.document.view().id().unwrap();
            let previous = e.document.accepted().repairs(source).unwrap().repairs()[0].clone();
            change_support(e, cx);
            assert_eq!(
                e.document.accepted().repairs(source).unwrap().repairs()[0],
                previous
            );
            assert!(e.donor_regions().is_empty());
            (source, previous)
        });
        let call = gate.next(app);
        assert_eq!(call.input.previous_offset, Some(previous.offset));
        call.complete(Ok(SearchOutcome::Candidate([40, 0])));
        settled(app);
        app.read(|e| {
            let document = e.document.accepted();
            let changed = &document.repairs(source).unwrap().repairs()[0];
            assert!(changed.mask.contains([53, 50]));
            assert_eq!(changed.offset, [40, 0]);
            assert_eq!(changed.id, previous.id);
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Edit repair mask")
            );
        });
    });
}

#[test]
fn starting_another_edit_cannot_discard_a_released_pending_mask() {
    with_search(editor(), |app, gate| {
        let source = app.enter(|e, cx| {
            change_support(e, cx);
            e.begin_repair_mask(Some(RepairId(1)));
            assert!(e.repair_session().unwrap().mask_draft().is_none());
            e.cancel_repair_mask();
            assert!(e.donor_search_pending());
            e.document.view().id().unwrap()
        });
        let call = gate.next(app);
        assert!(!call.cancelled.is_cancelled());
        call.complete(Ok(SearchOutcome::Candidate([30, 0])));
        settled(app);
        app.read(|e| {
            assert!(
                e.document.accepted().repairs(source).unwrap().repairs()[0]
                    .mask
                    .contains([53, 50])
            )
        });
    });
}

#[test]
fn deleting_a_repair_retires_its_unfinished_mask_change() {
    with_search(editor(), |app, gate| {
        let source = app.enter(|e, cx| {
            change_support(e, cx);
            e.document.view().id().unwrap()
        });
        let call = gate.next(app);
        let before = app.update(|e| {
            e.delete_selected_repair();
            assert!(!e.donor_search_pending());
            assert!(e.document.accepted().repairs(source).is_none());
            e.history_snapshot()
        });
        app.run_until(Duration::from_secs(5), |_| call.cancelled.is_cancelled());
        call.complete(Ok(SearchOutcome::Candidate([30, 0])));
        app.pump();
        app.read(|e| assert_eq!(e.document.accepted().project, before));
    });
}

#[test]
fn reset_cancels_pending_search_and_ignores_its_late_success() {
    with_search(editor(), |app, gate| {
        let stroke = app.enter(|e, cx| queue(e, [80, 80], cx));
        let call = gate.next(app);
        let before = app.update(|e| {
            e.reset_repairs(stroke.photo.id);
            assert!(!e.donor_search_pending());
            e.history_snapshot()
        });
        app.run_until(Duration::from_secs(5), |_| call.cancelled.is_cancelled());
        call.complete(Ok(SearchOutcome::Candidate([20, 0])));
        app.pump();
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(e.document.accepted().repairs(stroke.photo.id).is_none());
        });
    });
}

#[test]
fn retiring_the_document_cancels_its_search_without_publishing_into_the_replacement() {
    with_search(editor(), |app, gate| {
        app.enter(|e, cx| {
            queue(e, [80, 80], cx);
        });
        let call = gate.next(app);
        app.update(|e| e.document = e.replacement(Document::default()));
        app.run_until(Duration::from_secs(5), |_| call.cancelled.is_cancelled());
        call.complete(Ok(SearchOutcome::Candidate([20, 0])));
        app.pump();
        app.read(|e| {
            assert!(!e.donor_search_pending());
            assert!(e.document.accepted().project.sources.is_empty());
            assert_eq!(e.history_label(history::Direction::Undo), None);
        });
    });
}

#[test]
fn retirement_before_the_first_poll_never_dispatches_a_search() {
    with_search(editor(), |app, gate| {
        app.enter(|e, cx| {
            let stroke = queue(e, [80, 80], cx);
            e.reset_repairs(stroke.photo.id);
        });
        app.pump();
        assert!(gate.is_empty());
        app.read(|e| assert!(!e.donor_search_pending()));
    });
}

#[test]
fn stopped_execution_leaves_no_pending_stroke_or_accepted_edit() {
    with_search(editor(), |app, gate| {
        let before = app.read(|e| e.document.accepted().project.clone());
        app.close_execution();
        app.enter(|e, cx| {
            e.begin_repair_mask(None);
            e.repair_session()
                .unwrap()
                .mask_draft_mut()
                .unwrap()
                .pixels
                .insert([80, 80]);
            e.commit_repair_mask(cx);
            assert!(!e.donor_search_pending());
            assert_eq!(e.document.accepted().project, before);
            assert!(e.status.get().contains("stopped"));
        });
        assert!(gate.is_empty());
    });
}

#[test]
fn failed_cancelled_impossible_and_invalid_choices_leave_no_provisional_repair_or_history() {
    let outcomes = [
        Err("authored search failure".into()),
        Ok(SearchOutcome::Cancelled),
        Ok(SearchOutcome::Impossible),
        Ok(SearchOutcome::Candidate([0, 0])),
        Ok(SearchOutcome::Candidate([i32::MAX, 0])),
    ];
    for outcome in outcomes {
        with_search(editor(), |app, gate| {
            let before = app.read(|e| e.document.accepted().project.clone());
            app.enter(|e, cx| {
                queue(e, [80, 80], cx);
            });
            gate.next(app).complete(outcome);
            settled(app);
            app.read(|e| {
                assert_eq!(e.document.accepted().project, before);
                assert_eq!(e.history_label(history::Direction::Undo), None);
            });
        });
    }
}

#[test]
fn impossible_stroke_is_rejected_whole_without_changing_existing_repairs() {
    with_search(editor(), |app, gate| {
        let before = app.enter(|e, cx| {
            let active = SourceRegion {
                x: 12,
                y: 7,
                width: 96,
                height: 96,
            };
            let photo_view = e.document.view();
            let mut ready = photo_view.loaded_mut().unwrap();
            let mut development = ready.key.development().clone();
            development.layout.active_area = [active.x, active.y, active.width, active.height];
            ready.key = crate::source::SourceKey::new(ready.key.path(), &development);
            drop(ready);
            drop(photo_view);

            let before = e.history_snapshot();
            e.begin_repair_mask(None);
            e.repair_session().unwrap().mask_draft_mut().unwrap().pixels = (active.y
                ..active.y + active.height)
                .flat_map(|y| (active.x..active.x + active.width).map(move |x| [x, y]))
                .collect();
            e.commit_repair_mask(cx);
            assert_eq!(e.document.accepted().project, before);
            before
        });
        gate.next(app).complete(Ok(SearchOutcome::Impossible));
        settled(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(e.status.get().contains("no clean donor"), "{}", e.status);
            assert_eq!(e.history_label(history::Direction::Undo), None);
        });
    });
}

#[test]
fn pending_strokes_complete_independently_without_overriding_manual_selection() {
    with_search(editor(), |app, gate| {
        let a = app.enter(|e, cx| queue(e, [80, 80], cx));
        let first = gate.next(app);
        let b = app.enter(|e, cx| queue(e, [100, 100], cx));
        let second = gate.next(app);
        app.update(|e| e.select_repair(RepairId(1)));
        second.complete(Ok(SearchOutcome::Candidate([20, 0])));
        app.run_until(Duration::from_secs(5), |e| {
            e.pending_repair_strokes().len() == 1
        });
        first.complete(Ok(SearchOutcome::Candidate([20, 0])));
        settled(app);
        app.read(|e| {
            assert_eq!(e.selected_repair(), Some(RepairId(1)));
            let document = e.document.accepted();
            let repairs = document.repairs(a.photo.id).unwrap().repairs();
            assert_eq!(repairs.len(), 3);
            assert!(repairs.iter().any(|r| r.mask == a.mask));
            assert!(repairs.iter().any(|r| r.mask == b.mask));
        });
    });
}

#[test]
fn both_searches_publish_in_either_order_and_the_newer_stroke_keeps_selection() {
    for newest_first in [true, false] {
        with_search(editor(), |app, gate| {
            let a = app.enter(|e, cx| queue(e, [80, 80], cx));
            let first = gate.next(app);
            let b = app.enter(|e, cx| queue(e, [100, 100], cx));
            let second = gate.next(app);
            let (early, late) = if newest_first {
                (second, first)
            } else {
                (first, second)
            };
            early.complete(Ok(SearchOutcome::Candidate([20, 0])));
            app.run_until(Duration::from_secs(5), |e| {
                e.pending_repair_strokes().len() == 1
            });
            let selected = app.read(Editor::selected_repair);
            late.complete(Ok(SearchOutcome::Candidate([20, 0])));
            settled(app);
            app.read(|e| {
                let document = e.document.accepted();
                let repairs = document.repairs(a.photo.id).unwrap().repairs();
                assert_eq!(repairs.len(), 3);
                assert!(repairs.iter().any(|r| r.mask == a.mask));
                if newest_first {
                    assert_eq!(e.selected_repair(), selected);
                }
                let newest = repairs.iter().find(|r| r.mask == b.mask).unwrap();
                assert_eq!(e.selected_repair(), Some(newest.id));
            });
        });
    }
}

#[test]
fn retirement_drops_search_owner_without_borrowing_captured_edits() {
    for replace in [false, true] {
        for polled in [false, true] {
            for executing in [false, true] {
                with_search(editor(), |app, gate| {
                    let (source, before, accepted, interaction, edit) = app.enter(|e, cx| {
                        let source = e.document.view().id().unwrap();
                        let before = e.history_snapshot();
                        let accepted = e.effective_repairs(source);
                        queue(e, [80, 80], cx);
                        assert!(e.repairing());
                        assert!(e.mask_preview_geometry().is_none());
                        e.begin_repair_mask(Some(RepairId(1)));
                        e.repair_session()
                            .unwrap()
                            .mask_draft_mut()
                            .unwrap()
                            .pixels
                            .insert([54, 50]);
                        assert_ne!(e.effective_repairs(source), accepted);
                        let state = e.repair_session().unwrap();
                        (
                            source,
                            before,
                            accepted,
                            Rc::downgrade(&state),
                            state.edit.clone(),
                        )
                    });
                    let call = polled.then(|| gate.next(app));
                    app.update(|e| {
                        let retire = |e: &mut Editor| {
                            let _draft = edit.borrow_mut();
                            if replace {
                                e.begin_crop();
                            } else {
                                e.end_tool();
                            }
                            assert!(!e.repairing());
                            assert!(e.repair_session().is_none());
                            assert_eq!(e.document.accepted().project, before);
                            assert_eq!(e.history_label(history::Direction::Undo), None);
                        };
                        if executing {
                            e.during_tool_dispatch(retire).unwrap();
                        } else {
                            retire(e);
                        }
                        assert!(interaction.upgrade().is_none());
                        assert!(!e.repairing());
                        assert!(!e.donor_search_pending());
                        assert!(e.pending_repair_strokes().is_empty());
                        assert_eq!(e.effective_repairs(source), accepted);
                    });
                    if let Some(call) = call {
                        app.run_until(Duration::from_secs(5), |_| call.cancelled.is_cancelled());
                        call.complete(Ok(SearchOutcome::Candidate([30, 0])));
                    }
                    app.pump();
                    assert!(
                        gate.is_empty(),
                        "retired unpolled work must not start a search"
                    );
                    app.read(|e| {
                        assert_eq!(e.document.accepted().project, before);
                        assert_eq!(e.cropping(), replace);
                        assert_eq!(e.has_hosted_tool(), replace);
                        assert_eq!(e.history_label(history::Direction::Undo), None);
                    });
                    drop(edit);
                });
            }
        }
    }
}

#[test]
fn ending_repair_discards_unfinished_strokes_without_changing_accepted_repairs() {
    with_search(editor(), |app, gate| {
        let before = app.read(|e| e.document.accepted().project.clone());
        app.enter(|e, cx| {
            queue(e, [80, 80], cx);
        });
        let call = gate.next(app);
        app.update(|e| {
            e.finish_repair();
            assert!(!e.donor_search_pending());
            assert!(e.pending_repair_strokes().is_empty());
            assert!(!e.repairing());
        });
        app.run_until(Duration::from_secs(5), |_| call.cancelled.is_cancelled());
        call.complete(Ok(SearchOutcome::Candidate([30, 0])));
        app.pump();
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert_eq!(e.history_label(history::Direction::Undo), None);
        });
    });
}

#[test]
fn accepted_graph_work_survives_ending_repair_or_replacing_it_with_crop() {
    for replace in [false, true] {
        let mut e = coherent_editor();
        let source = e.document.view().id().unwrap();
        e.repairs_mut(source)
            .insert(
                RepairMask::new([50, 50], [3, 3], vec![true; 9]).unwrap(),
                RepairOrigin::Manual,
                [30, 0],
            )
            .unwrap();
        let before = e.history_snapshot();
        let history = e.history_label(history::Direction::Undo);
        e.begin_repair();
        let hold = crate::background::testing::pause();
        with_application(e, |app| {
            paint(app);
            app.pump();
            app.update(|e| {
                if replace {
                    e.begin_crop();
                } else {
                    e.end_tool();
                }
                assert!(!e.repairing());
                assert_eq!(e.cropping(), replace);
                assert!(
                    e.document
                        .view()
                        .preview()
                        .working
                        .completed_capture()
                        .is_none()
                );
                assert_eq!(e.document.accepted().project, before);
            });
            drop(hold);
            app.run_until(Duration::from_secs(15), |e| {
                e.document
                    .view()
                    .preview()
                    .working
                    .completed_capture()
                    .is_some()
            });
            app.update(|e| {
                assert_eq!(e.repair_render_state(), "Repairs");
                let completed = e
                    .document
                    .view()
                    .preview()
                    .working
                    .completed_capture()
                    .unwrap()
                    .recipe()
                    .unwrap()
                    .clone();
                assert_eq!(completed.repairs, capture(e).repairs);
                e.end_tool();
                assert_eq!(e.document.accepted().project, before);
                assert_eq!(e.history_label(history::Direction::Undo), history);
                assert_eq!(e.repair_render_state(), "Repairs");
            });
        });
    }
}

pub(super) fn coherent_editor() -> Editor {
    let mut e = super::super::super::tests::authored_fixture(&["patches.dng"]);
    e.set_dmin(Some(DVec3::splat(0.8)));
    e.document.view().set_source(false);
    e
}

#[test]
fn graph_completion_keeps_photo_basis_and_does_not_invalidate_an_independent_reference() {
    let mut e = coherent_editor();
    let source = e.document.view().id().unwrap();
    let document = e.document.accepted();
    let record = document.project.source(source).unwrap();
    let field = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            document.fixture_area(record.id),
            [2, 2],
            vec![DVec3::splat(1.2); 4],
        )
        .unwrap(),
    );
    let settings = crate::flat_field::FlatFieldSettings::new(record.path.clone(), field);
    *e.document.fixture().project.input.flat_field_mut().unwrap() = Some(settings);
    pollster::block_on(e.correction().wait_until_ready()).unwrap();
    for origin in [[50, 50], [100, 80]] {
        e.repairs_mut(source)
            .insert(
                RepairMask::new(origin, [3, 3], vec![true; 9]).unwrap(),
                RepairOrigin::Manual,
                [30, 0],
            )
            .unwrap();
    }
    let recipe = capture(&e);
    let photo = e.source_context().unwrap();
    let scan = photo.source.clone();
    let input = crate::scan::ImageSource::from_recipe(&scan, &recipe.neutral).unwrap();
    let expected = recipe
        .repairs
        .iter()
        .map(|repair| {
            crate::repair_source::evaluate(&input, repair)
                .unwrap()
                .pixels()
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let other = super::super::super::tests::authored_fixture(&["bare-light.dng"]);
    let reference = other.document.view().take_loaded().unwrap();
    let reference_scan = reference.developed.clone();
    let reference_scan_reference = reference.reference.clone();
    assert!(crate::scan::ImageSource::from_recipe(&reference_scan, &recipe.neutral).is_err());
    let wrong_source = crate::scan::ImageSource::new(
        &reference_scan,
        recipe.neutral.input(),
        reference_scan_reference
            .as_ref()
            .map(|reference| reference.ev()),
        None,
    )
    .unwrap();
    let uncorrected = photo.source.clone();
    let uncorrected_reference = photo.reference.clone();
    let wrong_correction = crate::scan::ImageSource::new(
        &uncorrected,
        recipe.neutral.input(),
        uncorrected_reference
            .as_ref()
            .map(|reference| reference.ev()),
        None,
    )
    .unwrap();
    for (repair, expected) in recipe.repairs.iter().zip(&expected) {
        for control in [&wrong_source, &wrong_correction] {
            let wrong = crate::repair_source::evaluate(control, repair).unwrap();
            assert!(
                expected
                    .iter()
                    .zip(wrong.pixels())
                    .any(|((_, a), (_, b))| (0..3).any(|c| (a[c] - b[c]).abs() > 2e-4)),
                "the fixture must distinguish wrong source and omitted correction"
            );
        }
    }
    let gpu = e.gpu.clone().unwrap();
    let field = e.correction().gpu().unwrap();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        paint(app);
        app.pump();
        app.update(|e| super::super::super::tests::paused_reference_fixture(e, reference, None));
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document
                .view()
                .preview()
                .working
                .completed_capture()
                .is_some()
        });
        let completed = app.read(|e| {
            let photo_view = e.document.view();
            let preview = photo_view.preview();
            let completed = preview
                .working
                .completed_capture()
                .unwrap()
                .recipe()
                .unwrap();
            assert_eq!(**completed, recipe);

            assert!(
                e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .test_original()
                    .task
                    .is_none()
            );
            assert!(Arc::ptr_eq(
                &e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .ready
                    .as_ref()
                    .unwrap()
                    .source,
                &reference_scan
            ));
            completed.clone()
        });
        // The completed photo's AP1 basis must survive even while the reference is active.
        for (repair, expected) in completed.repairs.iter().zip(&expected) {
            let actual =
                render_testing::repaired_pixels(&scan, &completed, repair, field.clone(), &gpu);
            assert_eq!(actual.len(), expected.len());
            for (&(point, actual), &(expected_point, expected)) in actual.iter().zip(expected) {
                assert_eq!(point, expected_point);
                for channel in 0..3 {
                    assert!(
                        (actual[channel] - expected[channel]).abs()
                            < 2e-5 * expected[channel].abs().max(1.),
                        "repair {:?} at {point:?}: {actual:?} vs {expected:?}",
                        repair.id
                    );
                }
            }
        }
    });
}

#[test]
fn one_completed_stroke_round_trips_without_a_provisional_entry() {
    let e = coherent_editor();
    with_search(e, |app, gate| {
        let before = app.read(|e| e.document.accepted().project.clone());
        app.enter(|e, cx| {
            queue(e, [50, 50], cx);
            assert_eq!(e.document.accepted().project, before);
        });
        gate.next(app)
            .complete(Ok(SearchOutcome::Candidate([30, 0])));
        settled(app);
        let after = app.read(|e| e.document.accepted().project.clone());
        assert_ne!(before, after);
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        app.run_until(Duration::from_secs(30), |e| {
            !e.interaction_blocked() && !e.document.write.pending()
        });
        app.read(|e| assert_eq!(e.document.accepted().project, before));
        app.enter(|e, cx| e.restore_history(history::Direction::Redo, cx));
        app.run_until(Duration::from_secs(30), |e| {
            !e.interaction_blocked() && !e.document.write.pending()
        });
        app.read(|e| assert_eq!(e.document.accepted().project, after));
    });
}

#[test]
fn navigation_discards_the_unfinished_stroke_and_returning_can_start_a_new_one() {
    let mut e = super::super::super::tests::authored_fixture(&["patches.dng", "roll-0.dng"]);
    e.set_dmin(Some(DVec3::splat(0.8)));
    e.document.view().set_source(false);
    e.document
        .photos
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Photo);
    with_search(e, |app, gate| {
        let old = app.read(|e| e.document.view().id().unwrap());
        let (other, index) = app.read(|e| {
            e.document
                .accepted()
                .project
                .source_ids()
                .enumerate()
                .find(|(_, id)| *id != old)
                .map(|(index, id)| (id, index))
                .unwrap()
        });
        app.enter(|e, cx| {
            queue(e, [50, 50], cx);
        });
        let call = gate.next(app);
        let captured = call.input.context.source.clone();
        app.enter(|e, cx| {
            e.select_roll_photo(index, egui::Modifiers::NONE, cx);
            assert_eq!(e.document.view().id(), Some(other));
            assert!(!e.donor_search_pending());
            assert!(e.pending_repair_strokes().is_empty());
        });
        app.run_until(Duration::from_secs(30), |e| {
            !e.interaction_blocked()
                && !e.document.view().loading()
                && call.cancelled.is_cancelled()
        });
        call.complete(Ok(SearchOutcome::Candidate([30, 0])));
        app.pump();
        app.read(|e| {
            assert!(e.document.accepted().repairs(old).is_none());
            assert!(e.document.accepted().repairs(other).is_none());
            assert!(!Arc::ptr_eq(
                &captured,
                &e.document.view().loaded().unwrap().developed
            ));
        });
        let index = app.read(|e| {
            e.document
                .accepted()
                .project
                .source_ids()
                .position(|id| id == old)
                .unwrap()
        });
        app.enter(|e, cx| e.select_roll_photo(index, egui::Modifiers::NONE, cx));
        app.run_until(Duration::from_secs(30), |e| !e.document.view().loading());
        let stroke = app.enter(|e, cx| queue(e, [50, 50], cx));
        gate.next(app)
            .complete(Ok(SearchOutcome::Candidate([30, 0])));
        settled(app);
        app.read(|e| {
            let document = e.document.accepted();
            let repairs = document.repairs(old).unwrap().repairs();
            assert_eq!(repairs.len(), 1);
            assert_eq!(repairs[0].mask, stroke.mask);
            assert!(e.document.accepted().repairs(other).is_none());
        });
    });
}

#[test]
fn real_search_uses_tool_resources_without_a_source_provider_and_reports_a_nonfatal_failed_heal() {
    let mut e = coherent_editor();
    let sources = e.source_backend.take().unwrap();
    e.begin_repair();
    assert!(e.repairing());
    assert!(e.gpu.take().is_some());
    with_application(e, |app| {
        let stroke = app.enter(|e, cx| {
            let active = e.document.view().loaded().unwrap().area();
            queue(e, [active.x, active.y], cx)
        });
        app.run_until(Duration::from_secs(10), |e| !e.donor_search_pending());
        app.read(|e| {
            assert_eq!(
                e.document
                    .accepted()
                    .repairs(stroke.photo.id)
                    .unwrap()
                    .repairs()
                    .len(),
                1,
                "{}",
                e.status
            );
            assert_eq!(
                e.document
                    .accepted()
                    .repairs(stroke.photo.id)
                    .unwrap()
                    .repairs()[0]
                    .mask,
                stroke.mask
            );
            assert!(!e.donor_regions().is_empty());
        });
        app.update(|e| e.set_source_backend(Some(sources), None));
        paint(app);
        app.run_until(Duration::from_secs(10), |e| {
            e.repair_render_state() == "Repair failed"
                && e.document
                    .view()
                    .preview()
                    .working
                    .completed_capture()
                    .is_some()
        });
        app.read(|e| {
            assert_eq!(e.repair_render_state(), "Repair failed");
            assert!(e.document.view().preview().working.error().is_none());
        });
        app.read(|e| assert!(!e.donor_regions().is_empty()));
    });
}

#[test]
fn rapid_stroke_batches_publish_every_accepted_repair_with_the_latest_grade_after_leaving_repair() {
    let mut e = coherent_editor();
    e.begin_repair();
    let source = e.document.view().id().unwrap();
    let area = e.source_context().unwrap().source.area();
    assert!(
        area.width >= 80 && area.height >= 80,
        "fixture needs room for64 separate masks and valid donor exteriors"
    );
    with_search(e, |app, gate| {
        for batch in 0..8 {
            app.enter(|e, cx| {
                for within in 0..8 {
                    let i = batch * 8 + within;
                    let origin = [
                        area.x + 16 + (i % 8) * (area.width - 40) / 7,
                        area.y + 16 + (i / 8) * (area.height - 40) / 7,
                    ];
                    queue(e, origin, cx);
                }
                assert_eq!(e.pending_repair_strokes().len(), 8);
            });
            for _ in 0..8 {
                gate.next(app)
                    .complete(Ok(SearchOutcome::Candidate([8, 8])));
            }
            settled(app);
            app.read(|e| {
                assert_eq!(
                    e.document
                        .accepted()
                        .repairs(source)
                        .unwrap()
                        .repairs()
                        .len(),
                    (batch + 1) as usize * 8
                );
            });
            // Request the next frame without waiting for the previous frame to finish.
            paint(app);
            app.pump();
        }
        let wanted = app.enter(|e, _| {
            let before = capture(e);
            let exposure = e.photo_settings().exposure;
            e.end_tool();
            assert!(!e.repairing());
            e.set_test_photo_settings(|photo| photo.exposure += 0.5);
            assert_eq!(e.photo_settings().exposure, exposure + 0.5);
            let wanted = capture(e);
            assert_ne!(
                wanted, before,
                "the fixture must request a genuinely new grade"
            );
            wanted
        });
        paint(app);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        app.read(|e| {
            let photo_view = e.document.view();
            let preview = photo_view.preview();
            let completed = preview
                .working
                .completed_capture()
                .unwrap()
                .recipe()
                .unwrap();
            assert_eq!(
                completed.as_ref(),
                &capture(e),
                "an obsolete partial repair list or grade must not replace the latest photograph"
            );
            assert_eq!(completed.as_ref(), &wanted);
            assert_eq!(completed.repairs.len(), 64);
            assert!(
                e.document
                    .accepted()
                    .repairs(source)
                    .unwrap()
                    .repairs()
                    .iter()
                    .all(|r| r.offset == [8, 8])
            );
        });
    });
}

#[test]
fn stroke_tasks_return_their_outcome_and_completion_withdraws_pending_geometry() {
    for choice in [
        Ok(SearchOutcome::Candidate([20, 0])),
        Ok(SearchOutcome::Impossible),
        Err("authored search failure".to_owned()),
    ] {
        let mut editor = crate::editor::tests::fixture();
        crate::editor::tests::add_ready_fixture(&mut editor);
        editor.document.view().set_source(false);
        editor
            .document
            .photos
            .inspector_tab
            .set(crate::editor::ui::InspectorTab::Photo);
        let gate = Gate::install(&mut editor);
        let expected = match &choice {
            Ok(SearchOutcome::Candidate(_)) => Ok(Some(RepairId(1))),
            Ok(_) => Ok(None),
            Err(error) => Err(error.clone()),
        };
        with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.begin_repair_mask(None);
                editor
                    .repair_session()
                    .unwrap()
                    .mask_draft_mut()
                    .unwrap()
                    .pixels = (80..83)
                    .flat_map(|y| (80..83).map(move |x| [x, y]))
                    .collect();
                editor.commit_repair_mask(cx);
                assert!(editor.donor_search_pending());
            });
            gate.next(app).complete(choice);
            app.run_until(Duration::from_secs(5), |editor| {
                !editor.donor_search_pending()
            });
            app.update(|editor| {
                assert!(editor.pending_repair_strokes().is_empty());
                let session = editor.repair_session().unwrap();
                {
                    let searches = session.searches.borrow();
                    assert_eq!(searches.tasks[0].task.get(), Some(&expected));
                }
                let source = editor.document.view().id().unwrap();
                assert_eq!(
                    editor.document.accepted().repairs(source).is_some(),
                    matches!(expected, Ok(Some(_)))
                );
                let mut searches = session.searches.borrow_mut();
                searches.prune();
                assert!(searches.tasks.is_empty());
            });
        });
    }
}
