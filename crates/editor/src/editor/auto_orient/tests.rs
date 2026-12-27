use super::*;
use crate::{
    application::test_support::{TestApplication, with_application},
    editor::{
        Editor, analysis::testing::AuthoredRebate, history::Direction, tests::authored_fixture,
    },
    geometry::QuarterTurns,
};
use glam::DVec3;
use std::collections::HashMap;

const LIMIT: std::time::Duration = std::time::Duration::from_secs(30);

fn fixture() -> Editor {
    let mut editor = authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    editor.set_dmin(Some(DVec3::splat(3000. / 4031.)));
    AuthoredRebate::Roll.install(&mut editor);
    editor
}

fn clockwise_turns(editor: &Editor) -> Turns {
    let document = editor.document.accepted();
    document
        .project
        .sources
        .iter()
        .map(|source| {
            let mut orientation = document.photo_orientation_for(source);
            orientation.turn_clockwise();
            (source.id, orientation)
        })
        .collect()
}

fn invoke(
    app: &TestApplication<'_, Editor>,
) -> futures_channel::oneshot::Sender<Result<Turns, String>> {
    app.enter(|editor, cx| {
        let reply = editor.program_photo_turns();
        let orient = &editor.document._auto_orient;
        assert!(orient.available(&editor.test_pass()));
        orient.start(editor.analysis_inputs(), &editor.context(cx));
        assert!(orient.running());
        assert!(!orient.available(&editor.test_pass()));
        reply
    })
}

fn start(
    app: &mut TestApplication<'_, Editor>,
) -> futures_channel::oneshot::Sender<Result<Turns, String>> {
    let reply = invoke(app);
    app.run_until(LIMIT, |editor| {
        editor
            .activities
            .any(|activity| activity.cancel_label() == Some("Cancel Auto Orient"))
    });
    reply
}

#[test]
fn a_whole_roll_action_ignores_selection_preserves_mirrors_and_undoes_only_photo_turns() {
    let mut editor = fixture();
    let shown = editor.document.view().id().unwrap();
    let other = editor
        .document
        .accepted()
        .project
        .source_ids()
        .find(|&id| id != shown)
        .unwrap();
    editor.document.roll_selection = Default::default();
    editor
        .document
        .roll_selection
        .reconcile(&editor.document.accepted().project, Some(shown));
    assert!(!editor.document.roll_selection.contains(other));
    let before_turn = Orientation {
        turns: QuarterTurns::Three,
        flip_horizontal: true,
        ..Orientation::default()
    };
    let after_turn = Orientation {
        flip_vertical: true,
        ..Orientation::default()
    };
    let mut manual = editor.edit_project("Manual framing").unwrap();
    manual
        .update(|project| {
            project.source_mut(other).unwrap().orientation = Some(before_turn);
            let source = project.source_mut(shown).unwrap();
            source.orientation = Some(Orientation::default());
            source.crop = Some(crate::crop::Crop::from_region([100, 100, 308, 308].into()));
            project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_counterclockwise();
        })
        .unwrap();
    editor.commit_project(manual).unwrap();
    let before = editor.document.accepted().project.clone();
    let turns = HashMap::from([
        (shown, after_turn), // This proposal would require mirroring.
        (
            other,
            Orientation {
                turns: QuarterTurns::Two,
                flip_horizontal: true,
                ..Orientation::default()
            },
        ),
    ]);
    let mut expected = before.clone();
    expected.source_mut(other).unwrap().orientation = Some(after_turn);
    with_application(editor, |app| {
        let reply = start(app);
        app.read(|editor| assert_eq!(editor.document.accepted().project, before));
        reply.send(Ok(turns.clone())).unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, expected);
            assert_eq!(editor.history_label(Direction::Undo), Some("Auto Orient"));
            assert_eq!(editor.document.view().id(), Some(shown));
            assert!(!editor.has_hosted_tool() && !editor.dialogs.is_open());
        });
        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        app.read(|editor| assert_eq!(editor.document.accepted().project, before));
        app.enter(|editor, cx| editor.restore_history(Direction::Redo, cx));
        app.read(|editor| assert_eq!(editor.document.accepted().project, expected));

        start(app).send(Ok(turns)).unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project,
                expected,
                "the same prediction must not stack turns"
            )
        });
        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project,
                before,
                "a no-op did not add another history entry"
            )
        });
    });
}

#[test]
fn a_roll_prediction_survives_browsing_and_a_crop_draft() {
    let mut editor = fixture();
    let shown = editor.document.view().id().unwrap();
    *editor.photo_orientation_mut() = Orientation::default();
    let (other_index, other) = editor
        .document
        .accepted()
        .project
        .source_ids()
        .enumerate()
        .find(|&(_, id)| id != shown)
        .unwrap();
    let turn = Orientation {
        turns: QuarterTurns::One,
        ..Orientation::default()
    };
    let mut expected = editor.document.accepted().project.clone();
    expected.source_mut(shown).unwrap().orientation = Some(turn);

    with_application(editor, |app| {
        let reply = start(app);
        app.enter(|editor, cx| {
            editor.select_roll_photo(other_index, egui::Modifiers::NONE, cx);
            editor.begin_crop();
            assert_eq!(editor.document.view().id(), Some(other));
            assert!(editor.has_hosted_tool() && !editor.editing());
        });
        let draft = app.read(|editor| editor.document.crop_edit().unwrap().draft);

        reply.send(Ok(HashMap::from([(shown, turn)]))).unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, expected);
            assert_eq!(editor.history_label(Direction::Undo), Some("Auto Orient"));
            assert_eq!(editor.document.view().id(), Some(other));
            assert_eq!(editor.document.crop_edit().unwrap().draft, draft);
        });
    });
}

#[test]
fn a_later_orientation_preview_keeps_its_right_to_commit() {
    let mut editor = fixture();
    let shown = editor.document.view().id().unwrap();
    *editor.photo_orientation_mut() = Orientation::default();
    let before = editor.document.accepted().project.clone();
    let turn = Orientation {
        turns: QuarterTurns::One,
        ..Orientation::default()
    };
    let manual_turn = Orientation {
        turns: QuarterTurns::Two,
        ..Orientation::default()
    };

    with_application(editor, |app| {
        let reply = start(app);
        let mut edit = app.update(|editor| editor.edit_photo("Manual orientation").unwrap());
        edit.update(|project| project.source_mut(shown).unwrap().orientation = Some(manual_turn))
            .unwrap();
        reply.send(Ok(HashMap::from([(shown, turn)]))).unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.photo_orientation(), manual_turn);
            editor.commit_project(edit).unwrap();
            let mut expected = before.clone();
            expected.source_mut(shown).unwrap().orientation = Some(manual_turn);
            assert_eq!(editor.document.accepted().project, expected);
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Manual orientation")
            );
        });
    });
}

#[test]
fn a_pending_open_cannot_gain_an_edit_after_its_departure_check() {
    let mut editor = fixture();
    let shown = editor.document.view().id().unwrap();
    *editor.photo_orientation_mut() = Orientation::default();
    let before = editor.document.accepted().project.clone();
    let prior_undo = editor.history_label(Direction::Undo);
    let directory = tempfile::tempdir().unwrap();
    let turn = Orientation {
        turns: QuarterTurns::One,
        ..Orientation::default()
    };

    with_application(editor, |app| {
        let reply = start(app);
        let hold = crate::background::testing::pause();
        app.enter(|editor, cx| {
            editor.open_project(directory.path().join("missing.antitone"), cx);
            assert!(editor.document.files.opening() && !editor.editing());
        });
        reply.send(Ok(HashMap::from([(shown, turn)]))).unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert!(editor.document.files.opening());
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(Direction::Undo), prior_undo);
            assert!(editor.status.get().contains("leaving this project"));
        });
        drop(hold);
        app.run_until(LIMIT, |editor| !editor.document.files.opening());
        app.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn reopening_the_same_roll_retires_the_original_command() {
    let mut editor = fixture();
    let shown = editor.document.view().id().unwrap();
    *editor.photo_orientation_mut() = Orientation::default();
    let before = editor.document.accepted().project.clone();
    let turn = Orientation {
        turns: QuarterTurns::One,
        ..Orientation::default()
    };

    with_application(editor, |app| {
        let reply = start(app);
        app.update(|editor| {
            reply.send(Ok(HashMap::from([(shown, turn)]))).unwrap();
            let reopened = editor.document.capture();
            editor.document = editor.replacement(reopened);
            editor.status.set("Replacement roll");
        });
        app.pump();
        app.read(|editor| {
            assert!(!editor.document._auto_orient.running());
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(Direction::Undo), None);
            assert_eq!(editor.status.get(), "Replacement roll");
        });
    });
}

#[test]
fn a_retained_command_cannot_report_into_the_replacement_document() {
    let editor = fixture();
    let command = editor.document._auto_orient.clone();
    with_application(editor, |app| {
        let reply = start(app);
        app.update(|editor| {
            editor.document = editor.replacement(editor.document.capture());
            editor.status.set("Replacement roll");
        });
        reply.send(Err("Prediction failed".into())).unwrap();
        app.run_until(LIMIT, |_| !command.running());
        app.read(|editor| {
            assert!(!command.available(&editor.test_pass()));
            assert_eq!(editor.status.get(), "Replacement roll");
        });
    });
}

#[test]
fn one_manual_turn_supersedes_predictions_for_the_whole_roll() {
    let editor = fixture();
    let turns = clockwise_turns(&editor);
    assert_eq!(turns.len(), 2);
    with_application(editor, |app| {
        let reply = start(app);
        let changed = app.update(|editor| {
            editor
                .edit_photo_geometry("Photo orientation", |pose, _| {
                    pose.turn_counterclockwise();
                    Ok(())
                })
                .unwrap();
            editor.document.accepted().project.clone()
        });
        reply.send(Ok(turns.clone())).unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, changed);
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Photo orientation")
            );
        });

        // A fresh invocation can turn both photos, including the manually turned one.
        let mut expected = changed.clone();
        for source in &mut expected.sources {
            source.orientation = Some(turns[&source.id]);
        }
        start(app).send(Ok(turns)).unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| assert_eq!(editor.document.accepted().project, expected));
        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        app.read(|editor| assert_eq!(editor.document.accepted().project, changed));
    });
}

#[test]
fn an_unrelated_edit_supersedes_auto_orient_from_invocation_through_prediction() {
    for predicting in [false, true] {
        let editor = fixture();
        let turns = clockwise_turns(&editor);
        with_application(editor, |app| {
            let reply = if predicting { start(app) } else { invoke(app) };
            let changed = app.read(|editor| {
                editor.commit_project(editor.preview_exposure()).unwrap();
                editor.document.accepted().project.clone()
            });
            reply.send(Ok(turns)).unwrap();
            app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
            app.read(|editor| {
                assert_eq!(editor.document.accepted().project, changed);
                assert_eq!(editor.history_label(Direction::Undo), Some("Exposure"));
            });
        });
    }
}

#[test]
fn undo_supersedes_pending_turns_and_preserves_redo() {
    let editor = fixture();
    let before = editor.document.accepted().project.clone();
    editor.commit_project(editor.preview_exposure()).unwrap();
    let turns = clockwise_turns(&editor);
    with_application(editor, |app| {
        let reply = start(app);
        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        reply.send(Ok(turns)).unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(Direction::Redo), Some("Exposure"));
        });
    });
}

#[test]
fn cancellation_wins_even_if_predictions_are_ready() {
    let editor = fixture();
    let turns = clockwise_turns(&editor);
    let before = editor.document.accepted().project.clone();
    let prior_undo = editor.history_label(Direction::Undo);
    with_application(editor, |app| {
        let reply = start(app);
        reply.send(Ok(turns)).unwrap();
        app.read(|editor| {
            let activity = editor.activities.view().unwrap();
            assert_eq!(activity.cancel_label(), Some("Cancel Auto Orient"));
            activity.request_cancel();
        });
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(Direction::Undo), prior_undo);
            assert!(editor.status.get().contains("cancelled"));
        });
    });
}

#[test]
fn replacing_installed_dmin_rejects_pending_photo_turns() {
    let mut editor = fixture();
    let shown = editor.document.view().id().unwrap();
    *editor.photo_orientation_mut() = Orientation::default();
    let before = editor.document.accepted().project.clone();
    let new_dmin = DVec3::new(0.7, 0.65, 0.6);
    let turn = Orientation {
        turns: QuarterTurns::One,
        ..Orientation::default()
    };

    with_application(editor, |app| {
        let reply = start(app);
        let changed = app.update(|editor| {
            crate::editor::calibration::set_dmin(editor, new_dmin).unwrap();
            assert_eq!(editor.calibration().unwrap().dmin, new_dmin);
            editor.document.accepted().project.clone()
        });
        reply.send(Ok(HashMap::from([(shown, turn)]))).unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, changed);
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Calibration pick")
            );
        });
        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        app.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn failed_analysis_does_not_accept_an_orientation_edit() {
    let editor = fixture();
    let before = editor.document.accepted().project.clone();
    let prior_undo = editor.history_label(Direction::Undo);
    with_application(editor, |app| {
        start(app)
            .send(Err("Photo prediction failed".into()))
            .unwrap();
        app.run_until(LIMIT, |editor| !editor.document._auto_orient.running());
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(Direction::Undo), prior_undo);
            assert!(editor.status.get().contains("Photo prediction failed"));
        });
    });
}
