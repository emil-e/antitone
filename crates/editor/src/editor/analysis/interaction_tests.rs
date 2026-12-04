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
    let before = editor.document.project.clone();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.begin_crop();
            editor.document.crop_edit_mut().unwrap().draft.size = [100, 100];
            editor.begin_dust_cleanup();
            assert!(editor.current_tool().unwrap().is::<dust::DustTool>());
            assert!(editor.mask_preview_geometry().is_none());
            editor.begin_linear_mask(None);
            assert!(editor.creating_mask());
            assert!(editor.current_tool().unwrap().is::<mask_editor::MaskTool>());
            assert!(editor.mask_preview_geometry().is_none());
            editor.begin_test_picker(PickerCase::Dmin, cx);
        });
        app.pump();
        app.read(|editor| {
            assert!(editor.test_picker_active());
            assert!(editor.mask_preview_geometry().is_none());
        });
        app.pump();
        app.read(|editor| assert_eq!(editor.test_pick(), Some(PickerCase::Dmin.display())));
        app.enter(|editor, cx| {
            editor.request_analysis(cx);
            assert!(editor.current_tool().unwrap().is::<AnalyzeTool>());
            assert!(editor.mask_preview_geometry().is_none());
            let reference = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                .join("tests/fixtures/raw/bare-light.dng");
            editor.begin_flat_edit(reference, None, cx);
            assert!(
                editor.current_tool().unwrap().is::<AnalyzeTool>(),
                "working modal rejects replacement"
            );
            editor.cancel_analysis();
            assert_eq!(editor.document.project, before);
            assert!(editor.history_label(history::Direction::Undo).is_none());
        });
        app.pump();
        app.update(Editor::begin_crop);
        app.read(|editor| {
            assert!(editor.document.crop_edit().is_some());
            assert_eq!(editor.document.project, before);
        });
    });
    sources.close();
}

#[test]
fn changing_input_from_review_retires_its_projection_even_without_source_services() {
    for fail in [false, true] {
        let sources = source_loading::SourceLoader::new();
        let mut editor = fixture(sources.clone());
        editor.preferences.scopes_visible = true;
        editor.scopes.visible = true;
        with_application(editor, |app| {
            app.enter(|editor, cx| editor.request_analysis(cx));
            app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
            let before = app.read(|editor| editor.document.project.clone());
            app.enter(|editor, cx| {
                editor.request_input(InputSettings::Digital, cx);
                assert!(editor.dialogs.is_open());
                if fail {
                    editor.source_services = None;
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
                assert_eq!(editor.document.project.input, InputSettings::Digital);
                assert_eq!(editor.document.project.sources, before.sources);
                if fail {
                    assert!(editor.document.visit.canvas.ready.is_none());
                    assert!(editor.status.contains("Source services unavailable"));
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
fn held_work<T: Send + 'static>(
    sources: Arc<dyn SourceProvider>,
    initialization: Arc<crate::source::Initialization>,
    output: T,
    entered: mpsc::Sender<Weak<crate::scan::DevelopedSource>>,
    release: mpsc::Receiver<()>,
    returned: mpsc::Sender<()>,
    probe: ContinuationProbe,
) -> testing::Work<T> {
    Box::new(move |request, stopped| {
        let retired = Retirement(probe.retired.clone());
        Box::pin(async move {
            let _retired = retired;
            // This scripted task acquires an unviewed original to probe physical-input
            // cleanup, not to model production review assembly's metadata-only input.
            let physical = request
                .document
                .source_input(request.document.project.sources[1].id, &initialization)
                .map_err(|error| error.to_string())?;
            let scan = futures_lite::future::or(
                async {
                    stopped.wait().await;
                    Ok(None)
                },
                async {
                    physical
                        .source(sources.as_ref(), crate::source::Priority::Foreground)
                        .await
                        .map(|acquired| Some(acquired.developed().clone()))
                },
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
                app.enter(|editor, cx| editor.request_analysis(cx));
                app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
                let (entered, starts) = mpsc::channel();
                let (release, resume) = mpsc::channel();
                let (returned, returns) = mpsc::channel();
                let probe = ContinuationProbe::default();
                let (before, proposed) = app.enter(|editor, cx| {
                    let reviewed = editor.document.analysis_review().unwrap().approved.clone();
                    let sources = editor.source_provider().unwrap();
                    let initialization = editor.document.initialization.clone();
                    let before = editor.document.project.clone();
                    if fitting {
                        let mut document = editor.document.capture();
                        document.project.roll.exposure += 0.75;
                        document.project.analysis_regions = reviewed.records().collect();
                        serde_json::to_value(&document.project).unwrap();
                        let proposed = document.project.clone();
                        editor.document.analysis_fit_work = Some(held_work(
                            sources,
                            initialization,
                            Box::new(analysis::Outcome {
                                document,
                                frames: 2,
                                wb_rejections: Vec::new(),
                                support: editor.document.visit.canvas.ready.as_ref().unwrap().area,
                            }),
                            entered,
                            resume,
                            returned,
                            probe.clone(),
                        ));
                        editor.confirm_analysis_review(cx);
                        (before, Some(proposed))
                    } else {
                        editor.finish_pick(cx);
                        editor.document.analysis_preparation_work = Some(held_work(
                            sources,
                            initialization,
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
                        assert_eq!(editor.document.project, before);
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
                        assert_eq!(editor.document.project, before);
                        assert!(editor.history_label(history::Direction::Undo).is_none());
                    });
                } else if let Some(proposed) = proposed {
                    app.run_until(LIMIT, |editor| {
                        editor.document.analysis_operation().is_none()
                    });
                    app.read(|editor| {
                        assert_eq!(editor.document.project, proposed);
                        assert!(editor.history_label(history::Direction::Undo).is_some());
                    });
                } else {
                    app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
                    app.read(|editor| assert_eq!(editor.document.project, before));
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
fn review_projection_is_read_only_and_retirement_preserves_normal_navigation_without_painting() {
    for source in [false, true] {
        let sources = source_loading::SourceLoader::new();
        let mut editor = fixture(sources.clone());
        editor.document.source = source;
        editor.document.visit.canvas.viewport.zoom = Some(1.75);
        let normal_viewport = editor.document.visit.canvas.viewport;
        let before = editor.document.project.clone();
        with_application(editor, |app| {
            app.enter(|editor, cx| editor.request_analysis(cx));
            app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
            app.update(|editor| {
                let id = editor.document.visit.current_source.unwrap();
                let active = editor
                    .document
                    .project
                    .source(id)
                    .unwrap()
                    .development
                    .active_area;
                let region = Coverage::rectangle(Rect {
                    x: active[0] + 8,
                    y: active[1] + 8,
                    width: active[2] - 16,
                    height: active[3] - 16,
                });
                editor.set_test_pick_region(Some(region));
                let approved = editor
                    .document
                    .analysis_review()
                    .unwrap()
                    .approved
                    .entries
                    .clone();
                editor.with_tool_viewport(|viewport| viewport.zoom = Some(2.25));
                let draft_viewport = editor.document.visit.analysis_view.viewport;
                for area in [
                    active.into(),
                    Rect {
                        x: 10,
                        y: 20,
                        width: 640,
                        height: 480,
                    },
                ] {
                    let mut roll = RollOrientation::default();
                    roll.turn_clockwise();
                    let crop = crate::crop::Crop::from_region(Rect {
                        x: area.x + 4,
                        y: area.y + 4,
                        width: area.width - 8,
                        height: area.height - 8,
                    });
                    let photograph =
                        Composition::with_crop(area, roll, PhotoOrientation::default(), Some(crop))
                            .unwrap();
                    editor
                        .with_current_tool(|tool, _| {
                            for _ in 0..2 {
                                assert_eq!(
                                    tool.composition(photograph),
                                    Composition::new(area, roll, PhotoOrientation::default())
                                        .unwrap()
                                );
                            }
                        })
                        .unwrap();
                }
                assert_eq!(
                    editor.document.analysis_review().unwrap().approved.entries,
                    approved
                );
                assert_eq!(editor.test_pick_region(), Some(region));
                assert_eq!(editor.document.visit.analysis_view.viewport, draft_viewport);
                assert_eq!(editor.document.visit.canvas.viewport, normal_viewport);
                assert_eq!(editor.document.source, source);
                assert_eq!(editor.document.project, before);
                let cancellation = editor
                    .document
                    .analysis_operation()
                    .unwrap()
                    .cancelled
                    .clone();
                editor.end_tool();
                assert!(cancellation.is_cancelled());
                assert!(editor.current_tool().is_none());
                assert_eq!(editor.document.visit.canvas.viewport, normal_viewport);
                assert_eq!(editor.document.source, source);
                assert_eq!(editor.document.project, before);
                assert!(editor.history_label(Direction::Undo).is_none());
            });
        });
        sources.close();
    }
}

#[test]
fn dismissing_while_joining_shared_regions_retires_work_and_reports_cancellation() {
    let sources = source_loading::SourceLoader::new();
    let mut editor = fixture(sources.clone());
    let before = editor.document.project.clone();
    let (_reply, receive) = futures_channel::oneshot::channel();
    editor.document.spatial_reply = Some(receive);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.request_analysis(cx);
            assert!(
                editor
                    .document
                    .spatial_preparing
                    .as_ref()
                    .unwrap()
                    .visible()
                    && editor.interaction_blocked()
            );
        });
        app.pump();
        app.update(|editor| editor.hosted_action(tool::Action::Dismiss));
        app.pump();
        app.read(|editor| {
            assert!(editor.current_tool().is_none() && editor.document.spatial_preparing.is_none());
            assert!(!editor.interaction_blocked() && editor.activities.view().is_none());
            assert!(editor.status.contains("cancelled"), "{}", editor.status);
            assert_eq!(editor.document.project, before);
            assert!(editor.history_label(Direction::Undo).is_none());
        });
    });
    sources.close();
}
