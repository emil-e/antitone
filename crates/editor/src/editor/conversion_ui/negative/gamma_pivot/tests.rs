use super::*;
use crate::{application::test_support::with_application, processing::Calibration};
use crate::{
    editor::{Document, auto_crop, history::Direction, photo_toolbar},
    project_fixtures::ProjectFixture,
};
use std::time::Duration;

type App<'a> = crate::application::test_support::TestApplication<'a, Editor>;

fn propose(app: &App<'_>, value: f64, active: bool) {
    app.enter(|editor, cx| {
        editor.gamma_control(
            ControlResponse {
                active,
                ..ControlResponse::action(egui::Id::new("test-document-field"), true)
            },
            cx,
            |gamma, _| *gamma = value,
        );
    });
}

fn release(app: &App<'_>) {
    app.enter(|editor, cx| {
        editor.gamma_control(
            ControlResponse::action(egui::Id::new("test-document-field"), false),
            cx,
            |_, _| {},
        );
    });
}

fn settle(app: &mut App<'_>) {
    app.run_until(Duration::from_secs(10), |editor| {
        !editor.document.gamma_pivot.calculating()
    });
}

fn setup() -> (crate::fixture_path::FixturePath, Editor) {
    let file = crate::raw_fixture::bayer_dng_with_rgb([16000, 20000, 24000]);
    let mut editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
    editor.document.fixture().project.input = Calibration {
        dmin: glam::DVec3::splat(0.8),
    }
    .into();

    (file, editor)
}

#[test]
fn automatic_reference_prefers_crop_then_detected_picture_and_falls_back_after_open() {
    let (_file, mut editor) = setup();
    let id = editor.document.view().id().unwrap();
    let [x, y, width, height] = editor.document.accepted().fixture_area(id);
    let [dx, dy] = [width / 20, height / 20];
    let fallback = Coverage::rectangle([x + dx, y + dy, width - 2 * dx, height - 2 * dy].into());
    assert_eq!(automatic_reference(&editor).unwrap(), None);
    assert_eq!(inset_reference([x, y, width, height].into()), fallback);
    assert!(!editor.document.spatial.preparing());

    let geometry = crate::scan_regions::PictureGeometry {
        size: [width, height],
        angle: 0.,
        sides: [Some(8.), Some(52.), Some(10.), Some(48.)],
    };
    let document = editor.document.accepted();
    let detected = auto_crop::declared_picture_regions(&document, &geometry);
    let inputs = document.spatial_inputs();
    let request = editor.document.spatial.store().begin().unwrap();
    assert!(
        editor
            .document
            .spatial
            .store()
            .publish(request, detected, &document.project, &inputs)
            .unwrap()
    );
    assert_eq!(
        automatic_reference(&editor).unwrap(),
        Some(Coverage::rectangle([x + 8, y + 10, 44, 38].into()))
    );

    let mut peer = editor
        .document
        .accepted()
        .project
        .source(id)
        .unwrap()
        .clone();
    peer.path = peer.path.with_file_name("new-photo.dng");
    let new_id = editor.document.fixture().project.add_source(peer).unwrap();
    assert_eq!(automatic_reference(&editor).unwrap(), None);
    assert!(!editor.document.spatial.preparing());
    editor
        .document
        .fixture()
        .project
        .remove_from_filmstrip(new_id)
        .unwrap();
    assert!(automatic_reference(&editor).unwrap().is_some());

    let original = std::mem::replace(
        &mut editor
            .document
            .fixture()
            .project
            .source_mut(id)
            .unwrap()
            .path,
        "another-photo.dng".into(),
    );
    assert_eq!(automatic_reference(&editor).unwrap(), None);
    assert!(!editor.document.spatial.preparing());
    editor
        .document
        .fixture()
        .project
        .source_mut(id)
        .unwrap()
        .path = original;

    let crop = crate::crop::Crop::from_region([x + 10, y + 12, 24, 18].into());
    editor
        .document
        .fixture()
        .project
        .source_mut(id)
        .unwrap()
        .crop = Some(crop);
    assert_eq!(
        automatic_reference(&editor).unwrap(),
        Some(crop.coverage().unwrap())
    );
    editor
        .document
        .fixture()
        .project
        .source_mut(id)
        .unwrap()
        .crop = None;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    editor
        .document
        .capture()
        .save(&path, crate::project::Save::New)
        .unwrap();
    editor.document = editor.replacement(Document::open(&path).unwrap());
    editor.document.view().set_id(Some(id));
    assert_eq!(automatic_reference(&editor).unwrap(), None);
    assert!(!editor.document.spatial.preparing());
}

#[test]
fn a_gesture_keeps_its_photo_but_the_next_uses_the_new_selection() {
    let mut editor =
        crate::editor::tests::authored_fixture(&["patches.dng", "illuminated-patches.dng"]);
    editor.set_dmin(Some(glam::DVec3::splat(3000. / 4031.)));
    editor.set_gamma(0.75);
    with_application(editor, |app| {
        let expected = |app: &App<'_>, gamma| {
            let (source, input, wb, gpu) = app.read(|editor| {
                let project = &editor.document.accepted().project;
                let gpu = editor.gpu.clone().unwrap();
                (
                    capture_reference(editor, project.input.interpretation(), Some(gpu.clone()))
                        .unwrap(),
                    project.input.negative_input().unwrap(),
                    project.input.film_baseline().wb,
                    gpu,
                )
            });
            let reference = pollster::block_on(source).unwrap();
            let mut proposed = input;
            proposed.characteristic.gamma = gamma;
            reference
                .compensate(&gpu, input, proposed, wb, &|| false)
                .unwrap()
        };
        let start_source = app.read(|editor| editor.document.view().id().unwrap());
        let expected_first = expected(app, 0.9);
        let gate = measurement::testing::Gate::default();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        propose(app, 0.85, true);
        let first = gate.next(app);
        app.enter(|editor, cx| {
            let other = editor
                .document
                .accepted()
                .project
                .source_ids()
                .position(|id| id != start_source)
                .unwrap();
            editor.select_roll_photo(other, egui::Modifiers::NONE, cx);
        });
        app.run_until(Duration::from_secs(10), |editor| {
            editor.document.view().id() != Some(start_source)
                && editor.document.view().loaded().is_some()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.75);
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                Balance::default()
            );
        });
        let wrong_photo = expected(app, 0.9);
        assert!(
            (wrong_photo.warmth - expected_first.warmth).abs() > 0.005
                || (wrong_photo.tint - expected_first.tint).abs() > 0.005
        );
        propose(app, 0.9, true);
        let second = gate.next(app);
        assert!(first.cancelled.is_cancelled());
        first.run();
        second.run();
        settle(app);
        app.read(|editor| {
            assert_eq!(
                editor.document.project_snapshot().input.film_baseline().wb,
                expected_first
            );
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.75);
        });
        release(app);
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                expected_first
            );
            assert!(editor.document.gamma_pivot.active.upgrade().is_none());
        });

        let expected_second = expected(app, 0.8);
        app.update(|editor| editor.document.gamma_pivot.edit_gate = None);
        propose(app, 0.8, false);
        settle(app);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.8);
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                expected_second
            );
            assert!(editor.document.gamma_pivot.active.upgrade().is_none());
        });
    });
}

#[test]
fn repeated_held_input_keeps_the_same_gamma_calculation() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let gate = measurement::testing::Gate::default();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        propose(app, 0.9, true);
        let solve = gate.next(app);
        propose(app, 0.9, true);
        app.pump();
        assert!(
            !solve.cancelled.is_cancelled(),
            "a stationary control must not restart identical work"
        );
        solve.run();
        settle(app);
        propose(app, 0.9, true);
        app.pump();
        app.read(|editor| {
            assert!(
                !editor.document.gamma_pivot.calculating(),
                "a completed identical value must not restart work"
            )
        });
        release(app);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.9);
            assert!(!editor.editing());
        });
    });
}

#[test]
fn releasing_a_newer_pending_gamma_discards_the_earlier_preview_even_on_failure() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let before = app.read(|editor| editor.history_snapshot());
        let prior_undo = app.read(|editor| editor.history_label(Direction::Undo));
        propose(app, 0.85, true);
        settle(app);
        let gate = measurement::testing::Gate::default();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        propose(app, 0.9, true);
        let last = gate.next(app);
        app.read(|editor| {
            assert_eq!(editor.document.project_snapshot().input.gamma(), 0.85);
            assert_eq!(editor.history_snapshot(), before);
            assert!(editor.editing());
        });
        release(app);
        app.read(|editor| {
            assert!(!editor.editing());
            assert_eq!(editor.document.project_snapshot(), before);
            assert!(editor.document.gamma_pivot.calculating());
        });
        last.panic();
        settle(app);
        app.read(|editor| {
            assert!(editor.status.get().starts_with("Edit rejected:"));
            assert_eq!(editor.history_snapshot(), before);
            assert_eq!(editor.history_label(Direction::Undo), prior_undo);
        });
    });
}

#[test]
fn an_unchanged_new_gesture_and_pin_toggle_leave_the_submitted_edit_intact() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let gate = measurement::testing::Gate::default();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        let before = app.read(|editor| editor.document.accepted().project.input.film_baseline().wb);
        propose(app, 0.9, true);
        let solve = gate.next(app);
        release(app);
        app.enter(|editor, cx| {
            editor.gamma_control(
                ControlResponse {
                    active: true,
                    ..ControlResponse::action(egui::Id::new("test-document-field"), false)
                },
                cx,
                |_, _| {},
            );
        });
        release(app);
        app.update(Editor::toggle_gamma_pivot);
        app.pump();
        assert!(!solve.cancelled.is_cancelled());
        solve.run();
        settle(app);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.9);
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                before
            );
            assert!(!editor.document.gamma_pivot.enabled());
        });
    });
}

#[test]
fn gamma_calculation_does_not_reserve_tool_admission() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let gate = measurement::testing::Gate::default();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        propose(app, 0.9, false);
        let solve = gate.next(app);
        app.enter(|editor, cx| {
            assert!(!editor.editing());
            editor.apply_photo_action(photo_toolbar::Action::Crop, cx);
            assert!(
                editor.cropping(),
                "ordinary tool admission remains available"
            );
            assert!(editor.document.gamma_pivot.calculating());
        });
        assert!(!solve.cancelled.is_cancelled());
        solve.run();
        settle(app);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.9);
            assert!(
                editor.cropping(),
                "publication does not end the independent tool"
            );
        });
    });
}

#[test]
fn bypass_is_uncompensated_and_a_locked_gesture_returns_exactly_to_its_start() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let wb = app.read(|editor| editor.document.accepted().project.input.film_baseline().wb);
        app.update(Editor::toggle_gamma_pivot);
        propose(app, 0.7, false);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.7);
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                wb
            );
            assert!(!editor.document.gamma_pivot.calculating());
        });
        app.update(Editor::toggle_gamma_pivot);
        let before = app.enter(|editor, _| editor.history_snapshot());
        let prior_undo = app.read(|editor| editor.history_label(Direction::Undo));

        propose(app, 0.9, true);
        settle(app);
        app.read(|editor| {
            assert_ne!(
                editor.document.project_snapshot().input.film_baseline().wb,
                wb
            );
            assert_eq!(editor.document.project_snapshot().input.gamma(), 0.9);
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(Direction::Undo), prior_undo);
            assert!(editor.editing());
        });
        propose(app, 0.7, true);
        settle(app);
        release(app);
        app.enter(|editor, _| {
            assert_eq!(editor.history_snapshot(), before);
            assert_eq!(editor.history_label(Direction::Undo), prior_undo);
        });
        // A deliberate WB starts a new held colour, not a return to capture-time WB.
        app.update(|editor| {
            editor.film_baseline_control(
                ControlResponse::action(egui::Id::new("manual-roll-wb"), true),
                |roll| {
                    roll.wb = Balance {
                        warmth: 0.25,
                        tint: -0.1,
                    }
                },
            );
        });
        let manual = app.read(|editor| editor.document.accepted().project.input.film_baseline().wb);
        propose(app, 0.8, true);
        settle(app);
        propose(app, 0.7, true);
        settle(app);
        release(app);
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                manual
            )
        });
    });
}

#[test]
fn hiding_a_held_gamma_control_withdraws_its_preview_and_cancels_the_next_solve() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let before = app.read(|editor| editor.history_snapshot());
        propose(app, 0.85, true);
        settle(app);
        let gate = measurement::testing::Gate::after_work();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        propose(app, 0.9, true);
        let solve = gate.next(app);
        app.update(|editor| {
            assert!(editor.editing());
            drop(editor.test_pass());
            assert!(!editor.editing());
            assert!(!editor.document.gamma_pivot.calculating());
            assert_eq!(editor.document.project_snapshot(), before);
        });
        app.pump();
        assert!(solve.cancelled.is_cancelled());
        let completed = solve.completed.clone();
        solve.run();
        completed.wait(app);
        app.pump();
        app.read(|editor| assert_eq!(editor.history_snapshot(), before));
    });
}

#[test]
fn interruption_discards_a_solved_preview_and_does_not_cancel_an_already_submitted_edit() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let before = app.read(|editor| editor.history_snapshot());
        propose(app, 0.9, true);
        settle(app);
        let cancel = |editor: &mut Editor, cx: &UiContext<'_, Editor>| {
            editor.gamma_control(
                ControlResponse {
                    cancelled: true,
                    ..ControlResponse::action(egui::Id::new("test-document-field"), false)
                },
                cx,
                |_, _| panic!("cancelled control"),
            );
        };
        app.enter(|editor, cx| {
            assert!(editor.editing());
            cancel(editor, cx);
            assert!(!editor.editing());
            assert_eq!(editor.document.project_snapshot(), before);
            assert_eq!(editor.history_snapshot(), before);
        });

        let gate = measurement::testing::Gate::default();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        propose(app, 0.8, false);
        let solve = gate.next(app);
        app.enter(cancel);
        assert!(!solve.cancelled.is_cancelled());
        solve.run();
        settle(app);
        app.read(|editor| assert_eq!(editor.document.accepted().project.input.gamma(), 0.8));
    });
}

#[test]
fn stale_gamma_completion_and_invalid_gamma_leave_accepted_state_unchanged() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let before = app.enter(|editor, _| editor.history_snapshot());
        propose(app, 0.01, false);
        settle(app);
        app.enter(|editor, _| {
            assert_eq!(editor.history_snapshot(), before);
            assert!(editor.status.get().starts_with("Edit rejected:"));
            assert!(editor.document.gamma_pivot.enabled());
        });
        let gate = measurement::testing::Gate::default();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        propose(app, 0.9, true);
        let stale = gate.next(app);
        // Returning to accepted gamma before an older solve completes is an exact no-op.
        propose(app, before.input.gamma(), true);
        app.pump();
        assert!(stale.cancelled.is_cancelled());
        let completed = stale.completed.clone();
        stale.run();
        completed.wait(app);
        release(app);
        app.pump();
        app.enter(|editor, _| assert_eq!(editor.history_snapshot(), before));
        let gate = measurement::testing::Gate::after_work();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        propose(app, 0.8, true);
        let stale = gate.next(app);
        app.enter(|editor, cx| {
            editor.gamma_control(
                ControlResponse {
                    cancelled: true,
                    ..ControlResponse::action(egui::Id::new("test-document-field"), false)
                },
                cx,
                |_, _| {},
            );
        });
        app.pump();
        assert!(stale.cancelled.is_cancelled());
        let completed = stale.completed.clone();
        stale.panic();
        completed.wait(app);
        app.pump();
        app.enter(|editor, _| {
            assert_eq!(editor.history_snapshot(), before);
            assert!(editor.document.gamma_pivot.enabled());
            assert!(editor.document.gamma_pivot.active.upgrade().is_none());
        });
    });
}

#[test]
fn completed_gamma_work_cannot_publish_to_a_replacement_document() {
    for held in [true, false] {
        let (_file, editor) = setup();
        with_application(editor, |app| {
            let before = app.enter(|editor, _| editor.history_snapshot());
            let gate = measurement::testing::Gate::after_work();
            app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
            propose(app, 0.9, held);
            let late = gate.next(app);
            app.update(|editor| {
                let saved = editor.document.capture();
                editor.document = editor.replacement(saved);
                editor.status.set("replacement document");
            });
            app.pump();
            assert!(late.cancelled.is_cancelled());
            let completed = late.completed.clone();
            late.run();
            completed.wait(app);
            app.pump();
            if held {
                propose(app, 0.85, true);
                propose(app, 0.8, false);
            }
            app.read(|editor| {
                assert_eq!(editor.document.accepted().project, before);
                assert!(editor.document.gamma_pivot.enabled());
                assert!(editor.document.gamma_pivot.active.upgrade().is_none());
                assert_eq!(editor.status.get(), "replacement document");
            });
        });
    }
}

#[test]
fn leaving_the_input_mode_retires_pending_gamma_even_after_returning() {
    use crate::processing::InputSettings;

    for undo in [false, true] {
        let (_file, editor) = setup();
        with_application(editor, |app| {
            app.enter(|editor, cx| {
                if undo {
                    let film = editor.input();
                    editor.apply_input(InputSettings::Digital {}, cx);
                    editor.apply_input(film, cx);
                }
            });
            let gate = measurement::testing::Gate::after_work();
            app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
            propose(app, 0.9, false);
            let late = gate.next(app);
            let returned = app.enter(|editor, cx| {
                if undo {
                    editor.restore_history(Direction::Undo, cx);
                } else {
                    editor.apply_input(InputSettings::Digital {}, cx);
                }
                assert_eq!(editor.input(), InputSettings::Digital {});
                assert!(!editor.document.gamma_pivot.calculating());
                if undo {
                    editor.restore_history(Direction::Redo, cx);
                } else {
                    editor.apply_input(InputSettings::default(), cx);
                }
                assert!(editor.input().is_negative());
                editor.history_snapshot()
            });
            app.pump();
            assert!(late.cancelled.is_cancelled());
            let completed = late.completed.clone();
            late.run();
            completed.wait(app);
            app.read(|editor| assert_eq!(editor.document.accepted().project, returned));
        });
    }
}

#[test]
fn a_no_net_gamma_gesture_preserves_redo_and_replay_restores_the_exact_pair() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let before = app.enter(|editor, _| editor.history_snapshot());
        propose(app, 0.8, false);
        settle(app);
        let after = app.enter(|editor, cx| {
            let after = editor.history_snapshot();
            editor.restore_history(Direction::Undo, cx);
            after
        });
        app.run_until(Duration::from_secs(10), |editor| {
            !editor.interaction_blocked()
        });

        propose(app, 0.9, true);
        settle(app);
        propose(app, before.input.gamma(), true);
        settle(app);
        app.enter(|editor, cx| {
            editor.gamma_control(
                ControlResponse::action(egui::Id::new("test-document-field"), false),
                cx,
                |_, _| {},
            );
            assert_eq!(editor.history_snapshot(), before);
            assert_eq!(
                editor.history_label(Direction::Redo),
                Some("Gamma & balance")
            );
            editor.restore_history(Direction::Redo, cx);
        });
        app.run_until(Duration::from_secs(10), |editor| {
            !editor.interaction_blocked()
        });
        app.enter(|editor, _| assert_eq!(editor.history_snapshot(), after));
    });
}

#[test]
fn a_released_gamma_result_supersedes_a_live_preview_without_accepting_it() {
    let (_file, editor) = setup();
    with_application(editor, |app| {
        let gate = measurement::testing::Gate::after_work();
        app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        let before = app.read(|editor| editor.history_snapshot());
        propose(app, 0.8, false);
        let solve = gate.next(app);
        let mut exposure = app.read(|editor| editor.edit_project("Exposure").unwrap());
        exposure
            .update(|project| project.grade.exposure = 0.75)
            .unwrap();
        solve.run();
        settle(app);
        app.read(|editor| {
            assert!(editor.commit_project(exposure).is_err());
            let accepted = editor.history_snapshot();
            assert_eq!(accepted.input.gamma(), 0.8);
            assert_eq!(accepted.grade, before.grade);
            assert_eq!(editor.document.project_snapshot(), accepted);
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Gamma & balance")
            );
            editor
                .document
                .editing
                .restore(Direction::Undo)
                .unwrap()
                .unwrap();
            assert_eq!(editor.history_snapshot(), before);
        });
    });
}

#[test]
fn gamma_publication_preserves_independent_calibration_and_response_edits() {
    for field in ["calibration", "response"] {
        let (_file, editor) = setup();
        with_application(editor, |app| {
            let gate = measurement::testing::Gate::after_work();
            app.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
            propose(app, 0.8, false);
            let late = gate.next(app);
            let changed = app.enter(|editor, _| {
                let mut edit = editor.edit_project("Newer control").unwrap();
                edit.update(|project| match field {
                    "calibration" => {
                        project.set_dmin(Some([0.85; 3]));
                    }
                    "response" => {
                        if let Some(FilmInterpretation::Negative { characteristic, .. }) =
                            project.input.film_interpretation_mut()
                        {
                            characteristic.toe = 1.2;
                        }
                    }
                    _ => unreachable!(),
                })
                .unwrap();
                editor.commit_project(edit).unwrap();
                editor.history_snapshot()
            });
            assert!(
                !late.cancelled.is_cancelled(),
                "accepted colour is independent of {field}"
            );
            late.run();
            settle(app);
            app.read(|editor| {
                let mut expected = changed.as_ref().clone();
                expected.set_gamma(0.8);
                expected.input.film_baseline_mut().unwrap().wb =
                    editor.document.accepted().project.input.film_baseline().wb;
                assert_eq!(*editor.document.accepted().project, expected, "{field}");
            });
        });
    }
}
