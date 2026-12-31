use super::*;
use crate::{
    editor::{PickerCase, source::provider_fixture::ProviderFixture},
    raw::Rect,
    source_recipe::SourceRecipe,
};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw")
        .join(name)
}

#[test]
fn captured_measurement_keeps_the_shared_gpu_copy_after_correction_replacement_and_document_departure()
 {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let area = editor.document.view().loaded().unwrap().area();
    let gains = DVec3::new(1.1, 0.9, 1.05);
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![gains; 4],
        )
        .unwrap(),
    );
    *editor
        .document
        .fixture()
        .project
        .input
        .flat_field_mut()
        .unwrap() = Some(crate::flat_field::FlatFieldSettings::new(
        "measurement-reference.dng",
        map.clone(),
    ));
    let captured = editor.correction();
    let input = editor.capture_source_context().unwrap();
    *editor
        .document
        .fixture()
        .project
        .input
        .flat_field_mut()
        .unwrap() = None;
    let gpu = editor.gpu.clone().unwrap();
    drop(editor);

    let context = pollster::block_on(input).unwrap();
    let field = context.correction.gpu().unwrap();
    let shared = pollster::block_on(captured.acquire()).unwrap().unwrap();
    assert!(Arc::ptr_eq(field.as_ref().unwrap(), &shared));
    assert!(Arc::ptr_eq(context.correction.map().unwrap(), &map));
    let source = SourceRecipe::from_capture(&context.capture, context.correction.map().cloned());
    let coverage = Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    });
    let expected = crate::sampling::camera::reference_coverage(
        &context.capture,
        Some(&map),
        coverage,
        &gpu.evaluation,
        &gpu.queue,
    )
    .unwrap();
    let samples = query::Samples::new(&gpu, &source, coverage, &|| false).unwrap();
    let light = source.original(&context.capture, field).unwrap();
    let actual = samples.mean(light, &|| false).unwrap();
    assert!((actual - expected).abs().max_element() / expected.abs().max_element() < 2e-6);
}

#[test]
fn original_grid_measurement_does_not_require_display_initialization() {
    let scan = crate::scan::LoadedCapture::open(&fixture("patches.dng")).unwrap();
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let gpu = GpuHandles {
        evaluation: crate::evaluation::Context::new(&device, Default::default()),
        queue,
    };

    let source = SourceRecipe::from_capture(&scan, None);
    let coverage = Coverage::rectangle(Rect {
        x: source.area().x + 8,
        y: source.area().y + 8,
        width: 32,
        height: 32,
    });
    let expected = crate::sampling::camera::reference_coverage(
        &scan,
        None,
        coverage,
        &gpu.evaluation,
        &gpu.queue,
    )
    .unwrap();
    let samples = query::Samples::new(&gpu, &source, coverage, &|| false).unwrap();
    let light = source.original(&scan, None).unwrap();
    let actual = samples.mean(light, &|| false).unwrap();
    assert!((actual - expected).abs().max_element() / expected.abs().max_element() < 2e-6);
}

#[test]
fn calibration_uses_captured_ready_pixels_without_source_loading_services() {
    pollster::block_on(async {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("working.dng");
        std::fs::copy(fixture("illuminated-patches.dng"), &path).unwrap();
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
        let mut editor = Editor::state();
        let id = editor
            .document
            .fixture()
            .register(crate::project::Photo::from_capture(path.clone()))
            .unwrap();
        let ready = crate::editor::prepare_photo(
            &editor.document.accepted(),
            id,
            &crate::capture::CaptureLoader::new(),
            None,
        );
        let scan = ready.capture.clone();
        let region = Coverage::rectangle(Rect {
            x: 16,
            y: 16,
            width: 32,
            height: 32,
        });
        let expected = crate::sampling::camera::reference_coverage(
            &scan,
            None,
            region,
            renderers.evaluation(),
            &queue,
        )
        .unwrap();
        let lease = Arc::downgrade(&scan);

        editor.gpu = Some(GpuHandles {
            evaluation: renderers.evaluation().clone(),
            queue,
        });
        editor.set_capture_backend(None, None);
        editor.document.viewer.reset(Some(id));
        editor.set_dmin(Some(expected * 1.05));
        editor.document.view().set_loaded(Some(ready));

        editor.document.cache.set_budget(0);
        drop(scan);
        let hold = crate::background::testing::pause();
        crate::application::test_support::with_application(editor, |app| {
            let tasks = app.access();
            app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Dmin, cx));
            app.pump();
            app.update(|editor| {
                editor.set_test_pick_region(Some(region));
                editor.apply_pick(&tasks);
                assert!(
                    !editor.picking(),
                    "Apply ends selection before measurement begins"
                );
            });
            app.pump();
            assert!(app.read(|editor| editor.measurement_pending()));
            app.update(|editor| editor.document.view().set_loaded(None));
            directory.close().unwrap();
            assert!(
                !path.exists(),
                "measurement cannot fall back to reopening the file"
            );
            assert!(lease.upgrade().is_some());
            assert_eq!(
                app.read(|editor| editor.document.cache.charges().retained),
                0
            );
            drop(hold);
            app.run_until(Duration::from_secs(5), |editor| {
                !editor.interaction_blocked()
            });
            app.read(|editor| {
                let actual = editor.dmin().expect("captured camera measurement");
                assert!(
                    (actual - expected).abs().max_element() / expected.abs().max_element() < 2e-6,
                    "{}: {actual:?} != {expected:?}",
                    editor.status
                );
                assert!(editor.test_pick().is_none() && !editor.measurement_pending());
                assert_eq!(
                    editor.history_label(crate::editor::history::Direction::Undo),
                    Some("Calibration pick")
                );
            });
            assert!(
                lease.upgrade().is_none(),
                "the completed operation must release its source"
            );
        });
    });
}

#[test]
fn cancellation_before_the_picker_resumes_does_not_acquire_measurement_inputs() {
    let mut editor = crate::editor::tests::fixture();
    crate::editor::tests::add_ready_fixture(&mut editor);
    let source = Arc::downgrade(&editor.document.view().loaded().unwrap().capture);
    let before = editor.document.accepted().project.clone();
    crate::application::test_support::with_application(editor, |app| {
        let tasks = app.access();
        app.update(|editor| editor.begin_test_picker(PickerCase::Dmin, &tasks));
        app.pump();
        app.update(|editor| {
            let area = editor.document.view().loaded().unwrap().area();
            editor.set_test_pick_region(Some(Coverage::rectangle(area)));
            editor.apply_pick(&tasks);
            assert!(!editor.picking());
        });
        app.update(|editor| {
            editor.document.viewer.visit.conversion.dmin.take();
            editor.document.view().set_loaded(None);
        });
        app.pump();
        app.read(|editor| {
            assert!(!editor.measurement_pending() && !editor.interaction_blocked());
            assert_eq!(editor.document.accepted().project, before);
        });
        assert!(source.upgrade().is_none());
    });
}

#[test]
fn service_rejection_retires_the_pick_without_changing_processing_or_history() {
    let mut editor = crate::editor::tests::with_document_services(crate::editor::tests::fixture());
    crate::editor::tests::add_ready_fixture(&mut editor);
    let area = editor.source_context().unwrap().capture.area();
    let region = Coverage::rectangle(Rect {
        x: area.x + area.width + 16,
        y: area.y + area.height + 16,
        width: 4,
        height: 4,
    });
    let source = editor.source_context().unwrap().capture;
    let gpu = editor.gpu.as_ref().unwrap();
    let expected_error = crate::sampling::camera::reference_coverage(
        &source,
        None,
        region,
        &gpu.evaluation,
        &gpu.queue,
    )
    .expect_err("coverage outside the sensor must be rejected")
    .to_string();
    let before = editor.document.accepted().project.clone();
    let undo = editor
        .history_label(crate::editor::history::Direction::Undo)
        .map(str::to_owned);
    crate::application::test_support::with_application(editor, |app| {
        let tasks = app.access();
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Dmin, cx));
        app.pump();
        app.update(|editor| {
            editor.set_test_pick_region(Some(region));
            editor.apply_pick(&tasks);
            assert!(!editor.picking());
        });
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.interaction_blocked()
        });
        app.read(|editor| {
            assert_eq!(editor.status.get(), expected_error);
            assert!(editor.test_pick().is_none() && !editor.measurement_pending());
            assert!(editor.activities.view().is_none());
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                undo.as_deref()
            );
        });
    });
}

#[test]
fn cancelling_or_replacing_a_queued_measurement_does_not_finish_new_work() {
    for replace in [false, true] {
        let mut editor =
            crate::editor::tests::with_document_services(crate::editor::tests::fixture());
        crate::editor::tests::add_ready_fixture(&mut editor);
        let source = Arc::downgrade(&editor.document.view().loaded().unwrap().capture);
        let replacement_path = fixture("patches.dng");
        let (provider, held) =
            ProviderFixture::holding(editor.capture_backend.clone().unwrap(), move |key, _| {
                key.path() == replacement_path
            });
        editor.set_capture_backend(Some(provider), None);
        let replacement = editor
            .document
            .fixture()
            .register(crate::project::Photo::from_capture(fixture("patches.dng")))
            .unwrap();
        let hold = crate::background::testing::pause();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, access| editor.begin_test_picker(PickerCase::Dmin, access));
            app.pump();
            app.enter(|editor, access| {
                editor.set_test_pick_region(Some(Coverage::rectangle(Rect {
                    x: 12,
                    y: 7,
                    width: 32,
                    height: 32,
                })));
                editor.apply_pick(access);
                assert!(!editor.picking());
            });
            app.pump();
            assert!(app.read(Editor::measurement_pending));
            app.enter(|editor, cx| {
                if replace {
                    editor.browse_photo(replacement, cx);
                    assert!(editor.document.view().loading());
                } else {
                    editor.activities.view().unwrap().request_cancel();
                    editor.document.view().set_loaded(None);
                }
            });
            let replacement = if replace {
                Some(held.wait_in(app, Duration::from_secs(5)))
            } else {
                app.pump();
                None
            };
            assert!(!app.read(Editor::measurement_pending));
            let (status, activity) = app.read(|editor| {
                (
                    editor.status.get(),
                    editor.activities.view().map(|view| view.title),
                )
            });
            drop(hold);
            let deadline = Instant::now() + Duration::from_secs(5);
            while source.upgrade().is_some() {
                app.pump();
                assert!(
                    Instant::now() < deadline,
                    "retired measurement kept its input"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            app.read(|editor| {
                assert_eq!(editor.status.get(), status);
                assert_eq!(editor.activities.view().map(|view| view.title), activity);
            });
            if let Some(replacement) = replacement {
                held.allow_future();
                assert!(replacement.resume());
                app.run_until(Duration::from_secs(10), |editor| {
                    !editor.interaction_blocked() && !editor.document.view().loading()
                });
                app.read(|editor| {
                    let ready = editor.document.view().loaded().unwrap();
                    assert_eq!(ready.key.path(), fixture("patches.dng"));
                });
            }
        });
    }
}

#[test]
fn cancelling_a_running_measurement_retains_its_source_until_physical_cleanup() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.document.cache.set_budget(0);
    let source = Arc::downgrade(&editor.document.view().loaded().unwrap().capture);
    let before = editor.document.accepted().project.clone();
    let gate = testing::Gate::install(&mut editor);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Dmin, cx));
        app.pump();
        app.enter(|editor, cx| {
            let area = editor.document.view().loaded().unwrap().area();
            editor.set_test_pick_region(Some(Coverage::rectangle(area)));
            editor.apply_pick(cx);
        });
        let call = gate.next(app);
        app.update(|editor| {
            editor.document.viewer.visit.conversion.dmin.take();
            editor.document.view().set_loaded(None);
        });
        app.pump();
        assert!(call.cancelled.is_cancelled());
        assert!(
            source.upgrade().is_some(),
            "the physical worker still owns its captured source"
        );
        app.read(|editor| {
            assert!(!editor.measurement_pending() && !editor.interaction_blocked());
            assert!(editor.test_pick().is_none());
            assert_eq!(editor.document.accepted().project, before);
        });
        call.run();
        let deadline = Instant::now() + Duration::from_secs(5);
        while source.upgrade().is_some() {
            app.pump();
            assert!(
                Instant::now() < deadline,
                "retired measurement kept its input"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(!editor.measurement_pending() && !editor.interaction_blocked());
        });
    });
}

#[test]
fn measurement_feedback_and_cancellation_run_without_an_editor() {
    use crate::application::Application;
    use futures_channel::oneshot;

    let mut app = Application::new(|| {}, || {});
    let input = workspace_input::WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = dialogs::Dialogs::new(input.clone());
    let status = status::Status::from("Ready");
    let cx = context::Context::new(app.executor(), &activities, &dialogs, &status);

    for cancel in [true, false] {
        let (send, receive) = oneshot::channel::<Result<(), String>>();
        let task = cx
            .spawn(async move |cx| run(&cx, "Patch", async { receive.await.unwrap() }).await)
            .unwrap();
        app.drive();
        assert!(input.is_blocked());
        let view = activities.view().unwrap();
        assert_eq!(view.title, "Measuring Patch…");
        if cancel {
            view.request_cancel();
        }
        send.send(Err("Sample unavailable".into())).unwrap();
        app.drive();
        assert_eq!(task.get(), Some(&None));
        assert_eq!(
            status.get(),
            if cancel {
                "Ready"
            } else {
                "Sample unavailable"
            }
        );
        assert!(activities.view().is_none());
        assert!(!input.is_blocked());
    }
}

#[test]
fn measurement_can_succeed_or_cancel_without_any_picker_or_tool() {
    for cancel in [false, true] {
        let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
        let gate = testing::Gate::install(&mut editor);
        crate::application::test_support::with_application(editor, |app| {
            let task = app
                .access()
                .spawn(move |cx| async move {
                    let (ui, gate) = cx.read(|editor| {
                        (
                            editor.context(&cx),
                            editor
                                .document
                                .viewer
                                .visit
                                .measurement_gate
                                .borrow()
                                .clone(),
                        )
                    });
                    let work = query(gate, |_| Ok(42_u32));
                    run(&ui, "Independent sample", work).await
                })
                .unwrap();
            let call = gate.next(app);
            app.read(|editor| {
                assert!(!editor.has_hosted_tool());
                assert!(editor.interaction_blocked());
                assert_eq!(
                    editor.activities.view().unwrap().title,
                    "Measuring Independent sample…"
                );
            });
            if cancel {
                app.update(|editor| editor.activities.view().unwrap().request_cancel());
                app.run_until(Duration::from_secs(5), |_| task.is_finished());
                assert!(call.cancelled.is_cancelled());
            }
            let completed = call.completed.clone();
            call.run();
            if cancel {
                completed.wait(app);
            }
            app.run_until(Duration::from_secs(5), |_| task.is_finished());
            assert_eq!(
                task.get(),
                if cancel { Some(&None) } else { Some(&Some(42)) }
            );
            app.read(|editor| {
                assert!(!editor.interaction_blocked());
                assert!(editor.activities.view().is_none());
                assert!(!editor.has_hosted_tool());
            });
        });
    }
}

#[test]
fn pending_source_acquisition_does_not_block_independent_work() {
    let path = fixture("patches.dng");
    let mut editor = crate::editor::tests::authored_fixture(&[path.to_str().unwrap()]);
    let context = editor.source_context().unwrap();
    let area = context.capture.area();
    let region = Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    });
    let gpu = editor.gpu.as_ref().unwrap();
    let expected = crate::sampling::camera::reference_coverage(
        &context.capture,
        None,
        region,
        &gpu.evaluation,
        &gpu.queue,
    )
    .unwrap();
    drop(context);

    let id = editor.document.view().id().unwrap();
    let key = editor.document.accepted().capture_key(id).unwrap();
    editor.document.cache.set_budget(0);
    editor.document.view().set_loaded(None);
    assert!(
        editor.document.cache.get(&key).is_none(),
        "exercise a cold acquisition"
    );
    let (provider, held) = ProviderFixture::holding(
        editor.capture_backend.clone().unwrap(),
        move |requested, _| *requested == key,
    );
    editor.set_capture_backend(Some(provider), None);
    let source = editor.capture_source_context().unwrap();
    let gpu = editor.gpu.clone().unwrap();
    crate::application::test_support::with_application(editor, |app| {
        let measurement = app
            .access()
            .spawn(move |cx| async move {
                let ui = cx.read(|editor| editor.context(&cx));
                run(&ui, "Cold source sample", async {
                    let context = source.await?;
                    query(None, move |cancelled| {
                        let source = SourceRecipe::from_capture(
                            &context.capture,
                            context.correction.map().cloned(),
                        );
                        let stopped = || cancelled.is_cancelled();
                        let samples = query::Samples::new(&gpu, &source, region, &stopped)?;
                        let light = source.original(&context.capture, context.correction.gpu()?)?;
                        samples.mean(light, &stopped)
                    })
                    .await
                })
                .await
            })
            .unwrap();
        let request = held.wait_in(app, Duration::from_secs(10));
        assert!(app.read(Editor::measurement_pending));
        let unrelated = app
            .access()
            .spawn(move |_| async { crate::background::run(|_| 42).await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(5), |_| unrelated.is_finished());
        assert_eq!(unrelated.get(), Some(&42));
        assert!(!measurement.is_finished());
        assert!(request.resume());

        app.run_until(Duration::from_secs(10), |_| measurement.is_finished());
        let actual = measurement
            .get()
            .copied()
            .flatten()
            .expect("measurement after source delivery");
        assert!((actual - expected).abs().max_element() / expected.abs().max_element() < 2e-6);
        app.read(|editor| assert_eq!(editor.document.cache.charges().retained, 0));
    });
}
