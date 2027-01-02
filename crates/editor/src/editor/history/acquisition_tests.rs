use super::*;
use crate::{
    application::test_support::with_application,
    editor::source::provider_fixture::{HeldCaptures, ProviderFixture},
};

fn held_second_photo() -> (Editor, HeldCaptures) {
    let mut editor = crate::editor::tests::authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    *editor.document.editing.history_mut() = History::default();
    editor.disable_thumbnails();
    let (provider, held) = ProviderFixture::holding_after_acquisition(
        editor.capture_backend.clone().unwrap(),
        |key, priority| {
            key.path().ends_with("roll-1.dng") && priority == capture_loading::Priority::Foreground
        },
    );
    editor.set_capture_backend(Some(provider), None);
    (editor, held)
}

#[test]
fn grading_history_preserves_the_pending_visit_and_its_source_request() {
    let (editor, held) = held_second_photo();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            let second = editor.document.accepted().project.photos[1].id;
            editor.browse_photo(second, cx);
            let before = editor.history_snapshot();
            editor
                .document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 0.75;
            editor.record_edit(before, "Roll exposure", None);
            editor.document.view().viewport_mut().zoom = Some(1.75);
        });
        let photo = held.wait_in(app, Duration::from_secs(15));
        held.allow_future();
        app.enter(|editor, cx| {
            let view = editor.visit_lifetime();
            let viewport = editor.document.view().viewport();
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .exposure,
                0.
            );
            assert!(view.is_live());
            assert_eq!(editor.document.view().viewport(), viewport);
            assert!(editor.document.view().loading());
            assert!(!editor.interaction_blocked());
            assert_eq!(editor.history_label(Direction::Redo), Some("Roll exposure"));
            editor.restore_history(Direction::Redo, cx);
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .exposure,
                0.75
            );
            assert!(view.is_live());
        });
        assert!(
            photo.resume(),
            "Undo and Redo must keep the original demand live"
        );
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .view()
                    .loaded()
                    .unwrap()
                    .key()
                    .path()
                    .ends_with("roll-1.dng")
            );
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .exposure,
                0.75
            );
            assert_eq!(editor.history_label(Direction::Undo), Some("Roll exposure"));
        });
    });
}

#[test]
fn grading_history_keeps_a_failed_source_visit_without_retrying() {
    let (editor, held) = held_second_photo();
    with_application(editor, |app| {
        let (id, visit) = app.enter(|editor, cx| {
            let id = editor.document.accepted().project.photos[1].id;
            editor.browse_photo(id, cx);
            let before = editor.history_snapshot();
            editor
                .document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 0.75;
            editor.record_edit(before, "Roll exposure", None);
            editor.document.view().viewport_mut().zoom = Some(1.75);
            (id, editor.visit_lifetime())
        });
        let failed = held.wait_in(app, Duration::from_secs(15));
        let error = capture_loading::Error::Unavailable("fixture source delivery failed");
        let message = error.to_string();
        assert!(failed.complete(Err(error)));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        let viewport = app.read(|editor| {
            assert!(editor.status.get().contains(&message), "{}", editor.status);
            assert!(editor.document.view().loaded().is_none());
            editor.document.view().viewport()
        });

        for (direction, exposure) in [(Direction::Undo, 0.), (Direction::Redo, 0.75)] {
            app.enter(|editor, cx| editor.restore_history(direction, cx));
            app.pump();
            app.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .input
                        .film_baseline()
                        .exposure,
                    exposure
                );
                assert_eq!(editor.document.view().id(), Some(id));
                assert!(visit.is_live(), "unchanged source keeps its visit");
                assert_eq!(editor.document.view().viewport(), viewport);
                assert!(!editor.document.view().loading());
                assert!(editor.document.view().loaded().is_none());
            });
            assert!(
                held.take().is_none(),
                "history must not request the RAW again"
            );
        }
    });
}

#[test]
fn undoing_the_input_mode_retires_the_visit_but_shares_the_pending_capture() {
    let (editor, held) = held_second_photo();
    with_application(editor, |app| {
        let (id, visit) = app.enter(|editor, cx| {
            editor.apply_input(crate::processing::InputSettings::Digital {}, cx);
            let id = editor.document.accepted().project.photos[1].id;
            editor.browse_photo(id, cx);
            (id, editor.visit_lifetime())
        });
        let digital = held.wait_in(app, Duration::from_secs(15));
        let expected = crate::source_recipe::SourceKey::from(digital.key.clone());

        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        assert!(!visit.is_live());
        let film = held
            .take()
            .expect("Film joins before the Digital visit retires");
        assert!(
            digital
                .acquired
                .as_ref()
                .unwrap()
                .ptr_eq(film.acquired.as_ref().unwrap())
        );
        assert!(film.resume());
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            assert_eq!(editor.document.view().id(), Some(id));
            assert!(editor.document.accepted().project.input.is_negative());
            let ready = editor.document.view().loaded().unwrap();
            assert_eq!(ready.key(), &expected);
            assert!(digital.is_retired());
            assert!(
                editor.document.accepted().exposure_slot(id).get().is_none(),
                "Film did not meter a Digital reference"
            );
            assert!(held.take().is_none());
        });
    });
}

#[test]
fn history_replaces_the_visit_when_the_same_photo_points_to_another_file() {
    let (editor, held) = held_second_photo();
    let directory = tempfile::tempdir().unwrap();
    let copy = directory.path().join("copy.dng");
    let id = editor.document.accepted().project.photos[1].id;
    let original = editor.document.accepted().capture_path(id).unwrap();
    std::fs::copy(&original, &copy).unwrap();

    with_application(editor, |app| {
        let visit = app.enter(|editor, cx| {
            let before = editor.history_snapshot();
            editor
                .document
                .fixture()
                .project
                .photo_mut(id)
                .unwrap()
                .source = crate::project::Source::capture(copy.clone());
            editor.record_edit(before, "Change source file", None);
            editor.browse_photo(id, cx);
            editor.visit_lifetime()
        });
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.view().loaded().unwrap().key().path(),
                copy.canonicalize().unwrap()
            )
        });

        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        let restored = held.wait_in(app, Duration::from_secs(15));
        assert_eq!(restored.key.path(), original.canonicalize().unwrap());
        assert!(!visit.is_live());
        assert!(restored.resume());
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            assert_eq!(editor.document.view().id(), Some(id));
            assert_eq!(
                editor.document.view().loaded().unwrap().key().path(),
                original.canonicalize().unwrap()
            );
        });
    });
}

#[test]
fn rapid_history_retires_old_photo_presentation_in_both_source_delivery_orders() {
    for complete_first in [false, true] {
        let (mut editor, held) = held_second_photo();
        let ids = editor
            .document
            .accepted()
            .project
            .photo_ids()
            .collect::<Vec<_>>();
        let original = editor.history_snapshot();
        for (id, value) in [(ids[0], 0.5), (ids[1], 0.75)] {
            let before = editor.history_snapshot();
            editor
                .document
                .fixture()
                .project
                .photo_mut(id)
                .unwrap()
                .orientation
                .get_or_insert_default()
                .turn_clockwise();
            editor
                .document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = value;
            editor.record_edit(before, "Photo orientation", Some(id));
        }
        with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.restore_history(Direction::Undo, cx);
                assert_eq!(editor.document.view().id(), Some(ids[1]));
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .input
                        .film_baseline()
                        .exposure,
                    0.5
                );
            });
            let mut photo = Some(held.wait_in(app, Duration::from_secs(15)));
            held.allow_future();
            if complete_first {
                assert!(photo.take().unwrap().resume());
                app.run_until(Duration::from_secs(15), |editor| {
                    !editor.document.view().loading()
                });
                app.read(|editor| {
                    assert!(
                        editor
                            .document
                            .view()
                            .loaded()
                            .unwrap()
                            .key()
                            .path()
                            .ends_with("roll-1.dng")
                    )
                });
            }
            app.enter(|editor, cx| {
                for direction in [
                    Direction::Undo,
                    Direction::Redo,
                    Direction::Redo,
                    Direction::Undo,
                    Direction::Undo,
                ] {
                    editor.restore_history(direction, cx);
                    assert!(!editor.interaction_blocked());
                }
                assert_eq!(editor.document.accepted().project, original);
                assert_eq!(editor.document.view().id(), Some(ids[0]));
                assert_eq!(editor.document.editing.history().depths(), (0, 2));
            });
            app.run_until(Duration::from_secs(15), |editor| {
                !editor.document.view().loading()
            });
            app.read(|editor| {
                assert!(
                    editor
                        .document
                        .view()
                        .loaded()
                        .unwrap()
                        .key()
                        .path()
                        .ends_with("roll-0.dng")
                )
            });
            if let Some(photo) = photo {
                assert!(
                    photo.is_retired(),
                    "history has withdrawn the old photo demand"
                );
                assert!(
                    !photo.resume(),
                    "late source delivery must have no observer"
                );
            }
            app.pump();
            app.read(|editor| {
                assert_eq!(editor.document.accepted().project, original);
                assert_eq!(editor.document.view().id(), Some(ids[0]));
                assert!(
                    editor
                        .document
                        .view()
                        .loaded()
                        .unwrap()
                        .key()
                        .path()
                        .ends_with("roll-0.dng")
                );
                assert_eq!(editor.document.editing.history().depths(), (0, 2));
            });
        });
    }
}
