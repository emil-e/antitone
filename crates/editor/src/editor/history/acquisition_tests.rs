use super::*;
use crate::{
    application::test_support::with_application,
    editor::source::provider_fixture::{HeldSources, ProviderFixture},
};

fn held_second_photo() -> (Editor, HeldSources) {
    let mut editor = crate::editor::tests::authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    editor.document.history = History::default();
    editor.document.thumbnails = Thumbnails::default().with_sources(editor.document.cache.clone());
    let services = editor.source_services.as_mut().unwrap();
    let (provider, held) =
        ProviderFixture::holding_after_acquisition(services.provider(None), |key, priority| {
            key.path().ends_with("roll-1.dng") && priority == source_loading::Priority::Foreground
        });
    services.sources = provider;
    (editor, held)
}

#[test]
fn grading_history_preserves_the_pending_visit_and_its_source_request() {
    let (editor, held) = held_second_photo();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            let second = editor.document.project.sources[1].id;
            editor.browse_photo(second, cx);
            let before = editor.history_snapshot();
            editor
                .document
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 0.75;
            editor.record_edit(before, "Roll exposure", None);
            editor.document.visit.canvas.viewport.zoom = Some(1.75);
        });
        let photo = held.wait_in(app, Duration::from_secs(15));
        held.allow_future();
        app.enter(|editor, cx| {
            let view = editor.visit_lifetime();
            let viewport = editor.document.visit.canvas.viewport;
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.document.project.input.film_baseline().exposure, 0.);
            assert!(view.upgrade().is_some());
            assert_eq!(editor.document.visit.canvas.viewport, viewport);
            assert!(editor.document.visit.source.pending());
            assert!(!editor.interaction_blocked());
            assert_eq!(editor.history_label(Direction::Redo), Some("Roll exposure"));
            editor.restore_history(Direction::Redo, cx);
            assert_eq!(editor.document.project.input.film_baseline().exposure, 0.75);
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
                    .canvas
                    .ready
                    .as_ref()
                    .unwrap()
                    .path
                    .ends_with("roll-1.dng")
            );
            assert_eq!(editor.document.project.input.film_baseline().exposure, 0.75);
            assert_eq!(editor.history_label(Direction::Undo), Some("Roll exposure"));
        });
    });
}

#[test]
fn rapid_history_retires_old_photo_presentation_in_both_source_delivery_orders() {
    for complete_first in [false, true] {
        let (mut editor, held) = held_second_photo();
        let ids = editor.document.project.source_ids().collect::<Vec<_>>();
        let original = editor.history_snapshot();
        for (id, value) in [(ids[0], 0.5), (ids[1], 0.75)] {
            let before = editor.history_snapshot();
            editor
                .document
                .project
                .source_mut(id)
                .unwrap()
                .orientation
                .get_or_insert_default()
                .turn_clockwise();
            editor
                .document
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
                assert_eq!(editor.document.project.input.film_baseline().exposure, 0.5);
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
                            .canvas
                            .ready
                            .as_ref()
                            .unwrap()
                            .path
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
                assert_eq!(editor.document.project, original);
                assert_eq!(editor.document.visit.current_source, Some(ids[0]));
                assert_eq!(
                    (
                        editor.document.history.undo.len(),
                        editor.document.history.redo.len()
                    ),
                    (0, 2)
                );
            });
            app.run_until(Duration::from_secs(15), |editor| {
                !editor.document.visit.source.pending()
            });
            app.read(|editor| {
                assert!(
                    editor
                        .document
                        .visit
                        .canvas
                        .ready
                        .as_ref()
                        .unwrap()
                        .path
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
                assert_eq!(editor.document.project, original);
                assert_eq!(editor.document.visit.current_source, Some(ids[0]));
                assert!(
                    editor
                        .document
                        .visit
                        .canvas
                        .ready
                        .as_ref()
                        .unwrap()
                        .path
                        .ends_with("roll-0.dng")
                );
                assert_eq!(
                    (
                        editor.document.history.undo.len(),
                        editor.document.history.redo.len()
                    ),
                    (0, 2)
                );
            });
        });
    }
}
