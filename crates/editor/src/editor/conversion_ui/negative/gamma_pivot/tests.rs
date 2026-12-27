use super::*;
use crate::{
    application::test_support::with_application,
    editor::{Editor, history::Direction, tests::fixture},
};

fn gamma(editor: &Editor, value: f64, active: bool) {
    editor.document.interpretation.negative.gamma_control(
        &editor.test_pass(),
        ui::ControlResponse {
            active,
            ..ui::ControlResponse::action(egui::Id::new("gamma"), true)
        },
        |gamma, _| *gamma = value,
    );
}

fn release(editor: &Editor) {
    editor.document.interpretation.negative.gamma_control(
        &editor.test_pass(),
        ui::ControlResponse::action(egui::Id::new("gamma"), false),
        |_, _| unreachable!(),
    );
}

fn balanced() -> Editor {
    let mut editor = fixture();
    editor.set_balance(Balance {
        warmth: 0.28,
        tint: 0.,
    });
    editor
}

#[test]
fn a_common_curve_change_preserves_manual_wb_exactly_at_equal_slopes() {
    let mut editor = fixture();
    let wb = Balance {
        warmth: 0.13,
        tint: -0.07,
    };
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .wb = wb;
    gamma(&editor, 0.8, false);
    assert_eq!(editor.input().gamma(), 0.8);
    assert_eq!(editor.input().film_baseline().wb, wb);
}

#[test]
fn a_rejected_hold_cannot_commit_the_last_valid_preview() {
    let editor = balanced();
    let before = editor.history_snapshot();
    gamma(&editor, 0.8, true);
    assert_ne!(
        editor.input().film_baseline().wb,
        before.input.film_baseline().wb
    );
    assert_eq!(editor.history_snapshot(), before);

    gamma(&editor, 0.1, true);
    release(&editor);
    assert!(
        editor.status.get().starts_with("Edit rejected:"),
        "{}",
        editor.status
    );
    assert_eq!(editor.history_snapshot(), before);
    assert!(!editor.editing());
}

#[test]
fn returning_to_the_start_preserves_redo_and_replay_restores_the_exact_pair() {
    with_application(balanced(), |app| {
        app.enter(|editor, cx| {
            let before = editor.history_snapshot();
            gamma(editor, 0.8, false);
            let after = editor.history_snapshot();
            assert_ne!(
                after.input.film_baseline().wb,
                before.input.film_baseline().wb
            );
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.history_snapshot(), before);

            gamma(editor, 0.9, true);
            gamma(editor, before.input.gamma(), true);
            release(editor);
            assert_eq!(editor.history_snapshot(), before);
            assert_eq!(
                editor.history_label(Direction::Redo),
                Some("Gamma & balance")
            );
            editor.restore_history(Direction::Redo, cx);
            assert_eq!(editor.history_snapshot(), after);
        });
    });
}

#[test]
fn a_later_preview_displaces_gamma_even_if_the_drag_continues() {
    let editor = balanced();
    let before = editor.history_snapshot();
    gamma(&editor, 0.8, true);
    assert_ne!(editor.input(), before.input);
    let mut exposure = editor.edit_project("Exposure").unwrap();
    exposure
        .update(|project| project.grade.exposure = 0.75)
        .unwrap();
    gamma(&editor, 0.85, true);
    gamma(&editor, 0.9, false);
    assert_eq!(editor.history_snapshot(), before);
    let mut expected = before;
    expected.grade.exposure = 0.75;
    assert_eq!(editor.document.project_snapshot(), expected);
    editor.commit_project(exposure).unwrap();
    assert_eq!(editor.history_snapshot(), expected);
}
