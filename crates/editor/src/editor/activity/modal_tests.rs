use super::*;
use crate::{
    application::test_support::with_application,
    editor::{
        Editor,
        tests::{add_ready_fixture, app_frame, fixture, with_document_services},
        ui::test_support::pointer,
    },
};

#[test]
fn a_decision_gets_escape_before_the_activity_underneath_it() {
    use crate::editor::ui::{self, test_support::key};

    with_application(fixture(), |app| {
        let signal = Cancellation::default();
        let (activity, _decision) = app.update(|editor| {
            editor.activities.freeze_time();
            let activity = editor
                .activities
                .start(Options::new("Working").modal().cancellable(
                    "Stop work",
                    "Stopping",
                    signal.clone(),
                ));
            let decision = editor.dialogs.show(|context, id, escape| {
                ui::DecisionDialog::new("Continue?", "Decide before continuing.", "Continue")
                    .show(context, id, escape)
            });
            (activity, decision)
        });
        let context = egui::Context::default();
        app_frame(app, &context, vec![]);
        app_frame(app, &context, vec![]);
        assert!(app.read(|editor| editor.dialogs.is_open()));

        app_frame(app, &context, key(egui::Key::Escape));
        assert!(!app.read(|editor| editor.dialogs.is_open()));
        assert!(!signal.is_cancelled());

        app_frame(app, &context, key(egui::Key::Escape));
        assert!(signal.is_cancelled());
        assert!(app.read(|editor| editor.workspace_input.is_blocked()));
        drop(activity);
    });
}

#[test]
fn slow_measurement_exposes_modal_cancel_without_accepting_a_late_worker_result() {
    let mut editor = with_document_services(fixture());
    add_ready_fixture(&mut editor);
    let before = editor.document.accepted().project.clone();
    let gate = crate::editor::measurement::testing::Gate::install(&mut editor);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.begin_test_picker(crate::editor::PickerCase::Dmin, cx);
        });
        app.pump();
        app.update(|editor| {
            editor.set_test_pick_region(Some(crate::coverage::Coverage::rectangle(
                crate::raw::Rect {
                    x: 40,
                    y: 40,
                    width: 16,
                    height: 16,
                },
            )));
            assert!(editor.submit_test_picker());
            assert!(!editor.picking());
        });
        let worker = gate.next(app);
        app.update(|editor| {
            assert!(!editor.has_hosted_tool());
            editor.activities.elapse(Duration::from_secs(1));
        });

        let context = egui::Context::default();
        app_frame(app, &context, vec![]);
        let labels = app_frame(app, &context, vec![]);
        let cancel = labels
            .iter()
            .find(|(label, _)| label == "Cancel measurement")
            .unwrap()
            .1
            .center();
        for pressed in [true, false] {
            app_frame(app, &context, pointer(cancel, pressed));
        }
        app.run_until(Duration::from_secs(10), |editor| {
            !editor.measurement_pending()
        });
        assert!(worker.cancelled.is_cancelled());
        app.read(|editor| {
            assert!(editor.activities.view().is_none());
            assert_eq!(editor.document.accepted().project, before);
        });
        worker.run();
        app.pump();
        app.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn regions_preparation_owns_modal_feedback_even_after_its_requesting_tool_retires() {
    let mut editor = with_document_services(fixture());
    add_ready_fixture(&mut editor);
    let (reply, receive) = futures_channel::oneshot::channel();
    editor.document.photos.spatial.set_reply(receive);
    let metadata = editor.document.capture().ready_spatial_metadata();
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_analysis(cx));
        app.pump();
        app.update(Editor::end_tool);
        app.pump();
        app.update(|editor| {
            assert!(editor.document.photos.spatial.preparing());
            assert!(editor.workspace_input.is_blocked());
            assert!(editor.interaction_blocked());
            editor.begin_crop();
            assert!(
                !editor.cropping(),
                "the still-running producer owns the modal interaction"
            );
        });
        reply.send(Ok(Some(metadata))).unwrap();
        app.run_until(Duration::from_secs(10), |editor| {
            !editor.document.photos.spatial.preparing()
        });
        app.update(|editor| {
            assert!(!editor.interaction_blocked());
            editor.begin_crop();
            assert!(
                editor.cropping(),
                "completion restores normal tool admission"
            );
        });
    });
}

#[test]
fn regions_sampling_and_fitting_block_unrelated_controls_but_expose_cancellation() {
    for phase in 0..3 {
        let mut editor = with_document_services(fixture());
        add_ready_fixture(&mut editor);

        let before = editor.document.accepted().project.clone();
        let (_reply, receive) = futures_channel::oneshot::channel();
        match phase {
            0 => editor.document.photos.spatial.set_reply(receive),
            1 => {
                *editor.document._analysis.workers.preparation.borrow_mut() =
                    Some(Box::new(|_, cancelled| {
                        Box::pin(async move {
                            cancelled.wait().await;
                            Ok(None)
                        })
                    }))
            }
            _ => {
                *editor.document._analysis.workers.fit.borrow_mut() =
                    Some(Box::new(|_, cancelled| {
                        Box::pin(async move {
                            cancelled.wait().await;
                            Ok(None)
                        })
                    }))
            }
        }
        with_application(editor, |app| {
            app.enter(|editor, cx| {
                match phase {
                    0 => editor.request_analysis(cx),
                    1 => {
                        let request = editor.analysis_request().unwrap();
                        editor.prepare_analysis_review(request, cx);
                    }
                    _ => editor.begin_analysis(cx),
                }
                editor.activities.elapse(Duration::from_secs(1));
            });
            app.pump();
            let context = egui::Context::default();
            app_frame(app, &context, vec![]);
            let labels = app_frame(app, &context, vec![]);
            assert!(
                context
                    .memory(|memory| memory.area_rect(egui::Id::new("working-document")))
                    .is_some()
            );
            let tab = labels
                .iter()
                .find(|(text, _)| text == "Photo")
                .unwrap()
                .1
                .center();
            for pressed in [true, false] {
                app_frame(app, &context, pointer(tab, pressed));
            }
            app.read(|editor| {
                assert_eq!(
                    editor.document.photos.inspector_tab.get(),
                    crate::editor::ui::InspectorTab::Conversion
                );
                assert!(editor.interaction_blocked());
                assert!(!editor.tool_start_available());
                assert_eq!(editor.document.accepted().project, before);
            });
            let labels = app_frame(app, &context, vec![]);
            let label = if phase == 0 {
                "Cancel region preparation"
            } else {
                "Cancel analysis"
            };
            let cancel = labels
                .iter()
                .find(|(text, _)| text == label)
                .unwrap()
                .1
                .center();
            for pressed in [true, false] {
                app_frame(app, &context, pointer(cancel, pressed));
            }
            app.run_until(Duration::from_secs(10), |editor| {
                !editor.interaction_blocked()
            });
            app.read(|editor| assert_eq!(editor.document.accepted().project, before));
            let labels = app_frame(app, &context, vec![]);
            let photo = labels
                .iter()
                .find(|(text, _)| text == "Photo")
                .unwrap()
                .1
                .center();
            for pressed in [true, false] {
                app_frame(app, &context, pointer(photo, pressed));
            }
            app.read(|editor| {
                assert_eq!(
                    editor.document.photos.inspector_tab.get(),
                    crate::editor::ui::InspectorTab::Photo,
                    "ordinary tab dispatch must resume after cancellation"
                )
            });
        });
    }
}
