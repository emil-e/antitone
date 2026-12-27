use super::*;
use crate::{
    application::test_support::with_application,
    editor::{
        analysis::{
            testing,
            workflow_tests::{LIMIT, fixture},
        },
        history::Direction,
        source_loading,
    },
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{Arc, Weak, mpsc},
};

#[test]
fn tool_entry_replaces_the_owned_interaction_without_accepting_its_draft() {
    let sources = source_loading::SourceLoader::new();
    let editor = fixture(sources.clone());
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.begin_crop();
            editor
                .document
                .crop_state()
                .unwrap()
                .borrow_mut()
                .draft
                .size = [100, 100];
            editor.begin_repair();
            assert!(editor.repairing());
            assert!(editor.mask_preview_geometry().is_none());
            editor.begin_linear_mask(None);
            assert!(editor.creating_mask());
            assert!(!editor.repairing());
            assert!(editor.mask_preview_geometry().is_none());
            editor.begin_test_picker(PickerCase::Dmin, cx);
        });
        app.pump();
        app.read(|editor| {
            assert!(editor.picking());
            assert!(editor.mask_preview_geometry().is_none());
        });
        app.pump();
        app.read(|editor| assert_eq!(editor.test_pick(), Some(PickerCase::Dmin.display())));
        app.enter(|editor, cx| {
            editor.request_analysis(cx);
            assert!(editor.document._analysis.is_active());
            assert!(!editor.picking());
            assert!(editor.mask_preview_geometry().is_none());
            let reference = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                .join("tests/fixtures/raw/bare-light.dng");
            editor.begin_flat_edit(reference, None, cx);
            assert!(
                editor.document._analysis.is_active(),
                "working modal rejects replacement"
            );
            editor.cancel_analysis();
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.history_label(history::Direction::Undo).is_none());
        });
        app.pump();
        app.update(Editor::begin_crop);
        app.read(|editor| {
            assert!(editor.document.crop_edit().is_some());
            assert_eq!(editor.document.accepted().project, before);
        });
    });
    sources.close();
}

#[test]
fn changing_input_from_review_retires_its_projection_even_without_a_source_provider() {
    for fail in [false, true] {
        let sources = source_loading::SourceLoader::new();
        let mut editor = fixture(sources.clone());
        editor.preferences.scopes_visible = true;
        editor.scopes.visible = true;
        with_application(editor, |app| {
            app.enter(|editor, cx| editor.request_manual_analysis(cx));
            app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
            let before = app.read(|editor| editor.document.accepted().project.clone());
            app.enter(|editor, cx| {
                editor.request_input(InputSettings::Digital {}, cx);
                assert!(editor.dialogs.is_open());
                if fail {
                    editor.set_source_backend(None, None);
                }
                editor.dialogs.answer_for_test("Switch stage");
            });
            app.pump();
            app.read(|editor| {
                assert!(editor.document.analysis_operation().is_none());
                assert!(editor.test_pick().is_none());
                assert!(editor.scopes.visible);
            });
            app.run_until(LIMIT, |editor| !editor.interaction_blocked());
            app.read(|editor| {
                assert!(editor.test_pick().is_none());
                assert!(editor.scopes.visible && editor.preferences.scopes_visible);
                assert_eq!(
                    editor.document.accepted().project.input,
                    InputSettings::Digital {}
                );
                assert_eq!(editor.document.accepted().project.sources, before.sources);
                if fail {
                    assert!(editor.document.view().loaded().is_none());
                    assert!(editor.status.get().contains("Source services unavailable"));
                }
            });
        });
        sources.close();
    }
}

#[derive(Clone, Default)]
struct ContinuationProbe {
    retired: Rc<Cell<bool>>,
    continued: Rc<Cell<bool>>,
}
struct Retirement(Rc<Cell<bool>>);
impl Drop for Retirement {
    fn drop(&mut self) {
        self.0.set(true);
    }
}

#[allow(clippy::too_many_arguments)]
fn held_work<I: 'static, T: Send + 'static>(
    document: fn(I) -> Document,
    sources: Arc<dyn SourceProvider>,
    output: T,
    entered: mpsc::Sender<Weak<crate::scan::DevelopedSource>>,
    release: mpsc::Receiver<()>,
    returned: mpsc::Sender<()>,
    probe: ContinuationProbe,
) -> testing::Work<I, T> {
    Box::new(move |request, stopped| {
        let retired = Retirement(probe.retired.clone());
        Box::pin(async move {
            let _retired = retired;
            // This scripted task acquires an unviewed original to probe physical-input
            // cleanup, not to model production review assembly's metadata-only input.
            let document = document(request);
            let physical =
                crate::editor::source::acquire(&document, document.project.sources[1].id, sources)
                    .map_err(|error| error.to_string())?;
            let scan = futures_lite::future::or(
                async {
                    stopped.wait().await;
                    Ok(None)
                },
                async { physical.await.map(|photo| Some(photo.developed)) },
            )
            .await
            .map_err(|error| error.to_string())?
            .expect("unviewed original");
            let result = background::compute(&stopped, move || {
                entered.send(Arc::downgrade(&scan)).unwrap();
                release.recv_timeout(LIMIT).unwrap();
                drop(scan);
                returned.send(()).unwrap();
                Ok(output)
            })
            .await;
            probe.continued.set(true);
            result.map_err(|error| error.to_string())
        })
    })
}

#[test]
fn owner_retirement_releases_running_preparation_and_fitting_while_physical_inputs_survive_cleanup()
{
    for fitting in [false, true] {
        for replace in [false, true] {
            let sources = source_loading::SourceLoader::new();
            let editor = fixture(sources.clone());
            with_application(editor, |app| {
                app.enter(|editor, cx| editor.request_manual_analysis(cx));
                app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
                let (entered, starts) = mpsc::channel();
                let (release, resume) = mpsc::channel();
                let (returned, returns) = mpsc::channel();
                let probe = ContinuationProbe::default();
                let (before, proposed) = app.enter(|editor, cx| {
                    let sources = editor.source_provider().unwrap();
                    let before = editor.document.accepted().project.clone();
                    if fitting {
                        let request = editor.analysis_request().unwrap();
                        let outcome = super::tests::outcome(&request);
                        let proposed = outcome.project(&before);
                        *editor.document._analysis.workers.fit.borrow_mut() = Some(held_work(
                            |request: Request| request.document,
                            sources,
                            Box::new(outcome),
                            entered,
                            resume,
                            returned,
                            probe.clone(),
                        ));
                        editor.set_test_pick_region(Some(Coverage::rectangle(
                            [96, 96, 320, 320].into(),
                        )));
                        editor.confirm_analysis_review(cx);
                        (before, Some(proposed))
                    } else {
                        let reviewed = editor.document.analysis_review().unwrap().approved.clone();
                        editor.finish_pick(cx);
                        *editor.document._analysis.workers.preparation.borrow_mut() =
                            Some(held_work(
                                |document| document,
                                sources,
                                reviewed,
                                entered,
                                resume,
                                returned,
                                probe.clone(),
                            ));
                        let request = editor.analysis_request().unwrap();
                        editor.prepare_analysis_review(request, cx);
                        (before, None)
                    }
                });
                let pixels = RefCell::new(None);
                let deadline = std::time::Instant::now() + LIMIT;
                while pixels.borrow().is_none() {
                    app.pump();
                    if let Ok(source) = starts.try_recv() {
                        *pixels.borrow_mut() = Some(source);
                    }
                    assert!(
                        std::time::Instant::now() < deadline,
                        "CPU input did not arrive"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                let pixels = pixels.into_inner().unwrap();
                assert!(!probe.retired.get() && !probe.continued.get());
                if replace {
                    app.update(Editor::end_tool);
                    app.pump();
                    app.update(Editor::begin_crop);
                    app.read(|editor| {
                        assert!(editor.document.crop_edit().is_some());
                        assert!(!editor.interaction_blocked());
                        assert_eq!(editor.document.accepted().project, before);
                    });
                    assert!(
                        pixels.upgrade().is_some(),
                        "running CPU work must retain its native input"
                    );
                    assert!(matches!(returns.try_recv(), Err(mpsc::TryRecvError::Empty)));
                    assert!(
                        probe.retired.get(),
                        "replacement must drop the waiting continuation before physical cleanup"
                    );
                    assert!(!probe.continued.get());
                }
                release.send(()).unwrap();
                let deadline = std::time::Instant::now() + LIMIT;
                while pixels.upgrade().is_some() {
                    app.pump();
                    assert!(
                        std::time::Instant::now() < deadline,
                        "retired physical input was retained"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                returns.recv_timeout(LIMIT).unwrap();
                let turned = Rc::new(Cell::new(false));
                let reached = turned.clone();
                let turn = app.enter(|_, cx| {
                    cx.spawn(move |_| async move {
                        futures_lite::future::yield_now().await;
                        reached.set(true);
                    })
                    .unwrap()
                });
                app.run_until(LIMIT, |_| turned.get());
                drop(turn);
                if replace {
                    assert!(
                        !probe.continued.get(),
                        "retired work cannot resume after cleanup"
                    );
                    app.read(|editor| {
                        assert!(editor.document.crop_edit().is_some());
                        assert_eq!(editor.document.accepted().project, before);
                        assert!(editor.history_label(history::Direction::Undo).is_none());
                    });
                } else if let Some(proposed) = proposed {
                    app.run_until(LIMIT, |editor| {
                        editor.document.analysis_operation().is_none()
                    });
                    app.read(|editor| {
                        assert_eq!(editor.document.accepted().project, proposed);
                        assert!(editor.history_label(history::Direction::Undo).is_some());
                    });
                } else {
                    app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
                    app.read(|editor| assert_eq!(editor.document.accepted().project, before));
                }
                if !replace {
                    assert!(
                        probe.continued.get() && probe.retired.get(),
                        "unreplaced work must deliver its result through the observed continuation"
                    );
                }
            });
            sources.close();
        }
    }
}

#[test]
fn a_retained_receiver_cannot_enter_review_or_report_over_its_successor() {
    let sources = source_loading::SourceLoader::new();
    with_application(fixture(sources.clone()), |app| {
        let mut reply = app.enter(|editor, cx| {
            let reply = testing::preparation(editor);
            let request = editor.analysis_request().unwrap();
            editor.prepare_analysis_review(request, cx);
            reply
        });
        let document = testing::request(app, &mut reply);
        let retained = app.update(|editor| {
            let receiver = editor
                .document
                ._analysis
                .fixture
                .borrow()
                .upgrade()
                .unwrap();
            editor.install_flat_fixture(Default::default(), None);
            receiver
        });
        let approved = testing::reviewed(document, |_| Areas::default()).areas;
        app.update(|editor| editor.status.set("Replacement"));
        reply.result.send(Ok(Some(approved))).unwrap();
        app.run_until(LIMIT, |_| retained.borrow()._task.is_finished());
        app.read(|editor| {
            assert!(editor.document.flat.active());
            assert_eq!(editor.status.get(), "Replacement");
            assert!(!editor.interaction_blocked());
        });
    });
    sources.close();
}

#[test]
fn review_projection_is_read_only_and_retirement_preserves_normal_navigation_without_painting() {
    for source in [false, true] {
        let sources = source_loading::SourceLoader::new();
        let mut editor = fixture(sources.clone());
        editor.document.view().set_source(source);
        let id = editor.document.view().id().unwrap();
        let area = editor.document.source_area(id).unwrap();
        let mut roll = Orientation::default();
        roll.turn_clockwise();
        *editor
            .document
            .fixture()
            .project
            .input
            .scan_orientation_mut()
            .unwrap() = roll;
        *editor.photo_crop_mut() = Some(crate::crop::Crop::from_region(Rect {
            x: area.x + 4,
            y: area.y + 4,
            width: area.width - 8,
            height: area.height - 8,
        }));
        let uncropped = Composition::new(area, roll, editor.photo_orientation()).unwrap();
        assert_ne!(editor.document.view().framing(area).unwrap(), uncropped);
        editor.document.view().viewport_mut().zoom = Some(1.75);
        let normal_viewport = editor.document.view().viewport();
        let before = editor.document.accepted().project.clone();
        with_application(editor, |app| {
            app.enter(|editor, cx| editor.request_manual_analysis(cx));
            app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
            app.update(|editor| {
                let region = Coverage::rectangle(Rect {
                    x: area.x + 8,
                    y: area.y + 8,
                    width: area.width - 16,
                    height: area.height - 16,
                });
                editor.set_test_pick_region(Some(region));
                let approved = editor.document.analysis_review().unwrap().approved.entries;
                editor.document.set_analysis_zoom(2.25);
                let draft_viewport = editor.document.analysis_viewport();
                for _ in 0..2 {
                    let preview = editor.roll_preview();
                    assert!(preview.images.compositions.contains(&(id, uncropped)));
                }
                assert_eq!(
                    editor.document.analysis_review().unwrap().approved.entries,
                    approved
                );
                assert_eq!(editor.test_pick_region(), Some(region));
                assert_eq!(editor.document.analysis_viewport(), draft_viewport);
                assert_eq!(editor.document.view().viewport(), normal_viewport);
                assert_eq!(editor.document.view().showing_source(), source);
                assert_eq!(editor.document.accepted().project, before);
                let cancellation = editor
                    .document
                    .analysis_operation()
                    .unwrap()
                    .cancelled
                    .clone();
                editor.end_tool();
                assert!(cancellation.is_cancelled());
                assert!(!editor.has_hosted_tool());
                assert_eq!(editor.document.view().viewport(), normal_viewport);
                assert_eq!(editor.document.view().showing_source(), source);
                assert_eq!(editor.document.accepted().project, before);
                assert!(editor.history_label(Direction::Undo).is_none());
            });
        });
        sources.close();
    }
}

#[test]
fn explicit_dismissal_cancels_the_region_preparation_analyze_started() {
    let sources = source_loading::SourceLoader::new();
    let editor = fixture(sources.clone());
    let before = editor.document.accepted().project.clone();
    let (_reply, receive) = futures_channel::oneshot::channel();
    editor.document.photos.spatial.set_reply(receive);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.request_analysis(cx);
            assert!(
                editor
                    .document
                    .photos
                    .spatial
                    .activity()
                    .unwrap()
                    .view()
                    .is_some()
                    && editor.interaction_blocked()
            );
        });
        app.pump();
        app.update(|editor| editor.hosted_action(tool::Action::Dismiss));
        app.pump();
        app.read(|editor| {
            assert!(!editor.has_hosted_tool() && !editor.document.photos.spatial.preparing());
            assert!(!editor.interaction_blocked() && editor.activities.view().is_none());
            assert!(
                editor.status.get().contains("cancelled"),
                "{}",
                editor.status
            );
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.history_label(Direction::Undo).is_none());
        });
    });
    sources.close();
}
