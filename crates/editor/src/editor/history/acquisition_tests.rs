use super::*;
use crate::{
    application::test_support::with_application,
    editor::source::provider_fixture::{HeldSources, ProviderFixture},
};

fn held_second_photo() -> (Editor, HeldSources) {
    let mut editor = crate::editor::tests::authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    *editor.document.editing.history_mut() = History::default();
    editor.document.thumbnails = Thumbnails::default().with_sources(editor.document.cache.clone());
    let (provider, held) = ProviderFixture::holding_after_acquisition(
        editor.source_backend.clone().unwrap(),
        |key, priority| {
            key.path().ends_with("roll-1.dng") && priority == source_loading::Priority::Foreground
        },
    );
    editor.source_backend = Some(provider);
    (editor, held)
}

#[test]
fn grading_history_preserves_the_pending_visit_and_its_source_request() {
    let (editor, held) = held_second_photo();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            let second = editor.document.accepted().project.sources[1].id;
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
            editor.document.visit.viewport.zoom = Some(1.75);
        });
        let photo = held.wait_in(app, Duration::from_secs(15));
        held.allow_future();
        app.enter(|editor, cx| {
            let view = editor.visit_lifetime();
            let viewport = editor.document.visit.viewport;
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
            assert!(view.upgrade().is_some());
            assert_eq!(editor.document.visit.viewport, viewport);
            assert!(editor.document.visit.source.pending());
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
            assert!(view.upgrade().is_some());
        });
        assert!(
            photo.resume(),
            "Undo and Redo must keep the original demand live"
        );
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .key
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
            let id = editor.document.accepted().project.sources[1].id;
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
            editor.document.visit.viewport.zoom = Some(1.75);
            (id, editor.visit_lifetime())
        });
        let failed = held.wait_in(app, Duration::from_secs(15));
        let error = source_loading::Error::Unavailable("fixture source delivery failed");
        let message = error.to_string();
        assert!(failed.complete(Err(error)));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        let viewport = app.read(|editor| {
            assert!(editor.status.get().contains(&message), "{}", editor.status);
            assert!(editor.document.visit.source.ready.is_none());
            editor.document.visit.viewport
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
                assert_eq!(editor.document.visit.current_source, Some(id));
                assert!(
                    visit.upgrade().is_some(),
                    "unchanged source keeps its visit"
                );
                assert_eq!(editor.document.visit.viewport, viewport);
                assert!(!editor.document.visit.source.pending());
                assert!(editor.document.visit.source.ready.is_none());
            });
            assert!(
                held.take().is_none(),
                "history must not request the RAW again"
            );
        }
    });
}

#[test]
fn undoing_the_input_mode_requests_a_different_development_for_the_same_photo() {
    use source_loading::DevelopmentWhiteBalance::{AsShot, Unity};

    let (editor, held) = held_second_photo();
    with_application(editor, |app| {
        let (id, visit) = app.enter(|editor, cx| {
            editor.apply_input(crate::processing::InputSettings::Digital {}, cx);
            let id = editor.document.accepted().project.sources[1].id;
            editor.browse_photo(id, cx);
            (id, editor.visit_lifetime())
        });
        let digital = held.wait_in(app, Duration::from_secs(15));
        assert_eq!(digital.key.development().mode, AsShot);

        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        let film = held.wait_in(app, Duration::from_secs(15));
        assert_eq!(film.key.file(), digital.key.file());
        assert_eq!(film.key.development().mode, Unity);
        assert!(visit.upgrade().is_none());
        assert!(digital.is_retired());
        assert!(film.resume());
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert_eq!(editor.document.visit.current_source, Some(id));
            assert!(editor.document.accepted().project.input.is_negative());
            let ready = editor.document.visit.source.ready.as_ref().unwrap();
            assert_eq!(ready.key.development().mode, Unity);
        });
    });
}

#[test]
fn history_replaces_the_visit_when_the_same_photo_points_to_another_file() {
    let (editor, held) = held_second_photo();
    let directory = tempfile::tempdir().unwrap();
    let copy = directory.path().join("copy.dng");
    let id = editor.document.accepted().project.sources[1].id;
    let original = editor.document.accepted().source_path(id).unwrap();
    std::fs::copy(&original, &copy).unwrap();

    with_application(editor, |app| {
        let visit = app.enter(|editor, cx| {
            let before = editor.history_snapshot();
            editor
                .document
                .fixture()
                .project
                .source_mut(id)
                .unwrap()
                .path = copy.clone();
            editor.record_edit(before, "Change source file", None);
            editor.browse_photo(id, cx);
            editor.visit_lifetime()
        });
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .key
                    .path(),
                copy
            )
        });

        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        let restored = held.wait_in(app, Duration::from_secs(15));
        assert_eq!(restored.key.path(), original);
        assert!(visit.upgrade().is_none());
        assert!(restored.resume());
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert_eq!(editor.document.visit.current_source, Some(id));
            assert_eq!(
                editor
                    .document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .key
                    .path(),
                original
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
            .source_ids()
            .collect::<Vec<_>>();
        let original = editor.history_snapshot();
        for (id, value) in [(ids[0], 0.5), (ids[1], 0.75)] {
            let before = editor.history_snapshot();
            editor
                .document
                .fixture()
                .project
                .source_mut(id)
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
                assert_eq!(editor.document.visit.current_source, Some(ids[1]));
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
                    !editor.document.visit.source.pending()
                });
                app.read(|editor| {
                    assert!(
                        editor
                            .document
                            .visit
                            .source
                            .ready
                            .as_ref()
                            .unwrap()
                            .key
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
                assert_eq!(editor.document.visit.current_source, Some(ids[0]));
                assert_eq!(editor.document.editing.history().depths(), (0, 2));
            });
            app.run_until(Duration::from_secs(15), |editor| {
                !editor.document.visit.source.pending()
            });
            app.read(|editor| {
                assert!(
                    editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .unwrap()
                        .key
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
                assert_eq!(editor.document.visit.current_source, Some(ids[0]));
                assert!(
                    editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .unwrap()
                        .key
                        .path()
                        .ends_with("roll-0.dng")
                );
                assert_eq!(editor.document.editing.history().depths(), (0, 2));
            });
        });
    }
}
