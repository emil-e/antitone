use super::*;
use crate::editor::PickerCase;
use crate::source as source_loading;
use crate::{raw::Rect, source::SourceCache};
use std::sync::Arc;
use std::{
    sync::{Mutex, mpsc},
    time::{Duration, Instant},
};

fn fixture(name: &str) -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/raw")
        .join(name)
}

#[test]
fn captured_measurement_keeps_the_shared_gpu_copy_after_correction_replacement_and_document_departure()
 {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let area = editor.document.visit.canvas.ready.as_ref().unwrap().area;
    let gains = DVec3::new(1.1, 0.9, 1.05);
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![gains; 4],
        )
        .unwrap(),
    );
    editor
        .document
        .project
        .set_flat_field(Some(crate::project::FlatFieldSettings::new(
            "measurement-reference.dng",
            map.clone(),
        )));
    let captured = editor.correction();
    let input = editor.capture_source_context().unwrap();
    editor.document.project.set_flat_field(None);
    let services = editor.source_services.clone().unwrap();
    drop(editor);

    let context = pollster::block_on(input).unwrap();
    let field = context.correction.gpu().unwrap();
    let shared = pollster::block_on(captured.acquire()).unwrap().unwrap();
    assert!(Arc::ptr_eq(field.as_ref().unwrap(), &shared.gpu));
    assert!(Arc::ptr_eq(context.correction.map().unwrap(), &map));
    let scan = context.source.clone();
    let scan_field = Some(map);
    let coverage = Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    });
    let expected =
        crate::sampling::camera::reference_coverage(&scan, scan_field.as_deref(), coverage)
            .unwrap();
    let samples = query::Samples::new(
        (&services.evaluation, &services.queue),
        &context.source,
        field,
        coverage,
        &|| false,
    )
    .unwrap();
    let actual = samples
        .mean(samples.camera_light().unwrap(), &|| false)
        .unwrap();
    assert!((actual - expected).abs().max_element() / expected.abs().max_element() < 2e-6);
}

#[test]
fn original_grid_measurement_does_not_require_display_initialization() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let scan = editor.source_context().unwrap().source;
    let mut services = editor.source_services.clone().unwrap();
    let display_error = Error::Gpu("injected display initialization failure".into());
    services.display = services.display.with_target_failure(display_error.clone());

    let coverage = Coverage::rectangle(Rect {
        x: scan.area().x + 8,
        y: scan.area().y + 8,
        width: 32,
        height: 32,
    });
    let expected = crate::sampling::camera::reference_coverage(&scan, None, coverage).unwrap();
    let samples = query::Samples::new(
        (&services.evaluation, &services.queue),
        &scan,
        None,
        coverage,
        &|| false,
    )
    .unwrap();
    let actual = samples
        .mean(samples.camera_light().unwrap(), &|| false)
        .unwrap();
    assert!((actual - expected).abs().max_element() / expected.abs().max_element() < 2e-6);
    assert_eq!(services.display.targets().err(), Some(display_error));
}

// Gated to macOS: LibRaw holds an open RAW with write sharing denied on Windows, so the test cannot
// change the source beneath the captured measurement.
#[cfg(target_os = "macos")]
#[test]
fn the_awaiting_calibration_feature_uses_its_captured_source_without_painting() {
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
        let (ready, scan) = crate::editor::prepare_source(
            &renderers,
            &device,
            &queue,
            path.clone(),
            None,
            None,
            None,
        )
        .unwrap();
        let region = Coverage::rectangle(Rect {
            x: 16,
            y: 16,
            width: 32,
            height: 32,
        });
        let expected = crate::sampling::camera::reference_coverage(&scan, None, region).unwrap();
        let dark = crate::sampling::camera::reference(
            &scan,
            None,
            Rect {
                x: 80,
                y: 16,
                width: 32,
                height: 32,
            },
        )
        .unwrap();
        let lease = Arc::downgrade(&scan);
        let mut editor = Editor::state();
        let scheduler = source_loading::SourceLoader::new();
        editor.source_services = Some(crate::editor::source::Services::fixture(
            scheduler.clone(),
            &device,
            &queue,
            &renderers,
        ));
        editor.document.visit.current_source = Some(
            editor
                .document
                .register_with_development(ready.record.clone(), ready.development().clone())
                .unwrap(),
        );
        editor.set_dmin(Some(expected * 1.05));
        editor.set_dmax(Some(dark));
        editor.document.visit.canvas.ready = Some(ready);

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
                editor.document.visit.canvas.ready = None;
            });
            std::fs::write(&path, b"replaced after the operation captured its input").unwrap();
            assert!(lease.upgrade().is_some());
            app.pump();
            assert!(app.read(|editor| editor.measurement_pending()));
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
        scheduler.close_and_wait().unwrap();
    });
}

#[test]
fn cancelling_an_unpolled_measurement_releases_its_input_without_admission() {
    let mut editor = crate::editor::tests::fixture();
    crate::editor::tests::add_ready_fixture(&mut editor);
    let source = Arc::downgrade(
        &editor
            .document
            .visit
            .canvas
            .ready
            .as_ref()
            .unwrap()
            .developed,
    );
    let before = editor.document.state.project.clone();
    crate::application::test_support::with_application(editor, |app| {
        let tasks = app.access();
        app.update(|editor| editor.begin_test_picker(PickerCase::Dmin, &tasks));
        app.pump();
        app.update(|editor| {
            editor.set_test_pick_region(Some(Coverage::rectangle(
                editor.document.visit.canvas.ready.as_ref().unwrap().area,
            )));
            editor.apply_pick(&tasks);
            assert!(!editor.picking());
        });
        app.update(|editor| {
            editor.document.visit.interaction_action = None;
            editor.document.visit.canvas.ready = None;
        });
        app.pump();
        app.read(|editor| {
            assert!(!editor.measurement_pending() && !editor.interaction_blocked());
            assert_eq!(editor.document.state.project, before);
        });
        assert!(source.upgrade().is_none());
    });
}

#[test]
fn service_rejection_retires_the_pick_without_changing_processing_or_history() {
    let mut editor = crate::editor::tests::with_document_services(crate::editor::tests::fixture());
    crate::editor::tests::add_ready_fixture(&mut editor);
    let area = editor.source_context().unwrap().source.area();
    let region = Coverage::rectangle(Rect {
        x: area.x + area.width + 16,
        y: area.y + area.height + 16,
        width: 4,
        height: 4,
    });
    let source = editor.source_context().unwrap().source;
    let expected_error = crate::sampling::camera::reference_coverage(&source, None, region)
        .expect_err("coverage outside the sensor must be rejected")
        .to_string();
    let before = editor.document.state.project.clone();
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
            assert_eq!(editor.status, expected_error);
            assert!(editor.test_pick().is_none() && !editor.measurement_pending());
            assert!(editor.activities.view().is_none());
            assert_eq!(editor.document.state.project, before);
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
        let source = Arc::downgrade(
            &editor
                .document
                .visit
                .canvas
                .ready
                .as_ref()
                .unwrap()
                .developed,
        );
        let (release_next, resume_next) = mpsc::channel();
        let resume_next = Mutex::new(resume_next);
        let scheduler = source_loading::SourceLoader::new_observed(move |_, phase, _| {
            if matches!(phase, source_loading::NativePhase::UnpackBegin) {
                resume_next
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
            }
            Ok(())
        });
        editor.source_services.as_mut().unwrap().developments = scheduler.clone();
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
                    editor.load(fixture("patches.dng"), cx);
                    assert!(editor.document.visit.source.pending());
                } else {
                    editor.activities.view().unwrap().request_cancel();
                    editor.document.visit.canvas.ready = None;
                }
            });
            app.pump();
            assert!(!app.read(Editor::measurement_pending));
            let (status, activity) = app.read(|editor| {
                (
                    editor.status.clone(),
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
                assert_eq!(editor.status, status);
                assert_eq!(editor.activities.view().map(|view| view.title), activity);
            });
            if replace {
                release_next.send(()).unwrap();
                app.run_until(Duration::from_secs(5), |editor| {
                    !editor.interaction_blocked()
                });
            }
        });
        scheduler.close_and_wait().unwrap();
    }
}

#[test]
fn cancelling_a_running_measurement_retains_its_source_until_physical_cleanup() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.document.cache.set_budget(0);
    let source = Arc::downgrade(
        &editor
            .document
            .visit
            .canvas
            .ready
            .as_ref()
            .unwrap()
            .developed,
    );
    let before = editor.document.state.project.clone();
    let gate = testing::Gate::install(&mut editor);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Dmin, cx));
        app.pump();
        app.enter(|editor, cx| {
            editor.set_test_pick_region(Some(Coverage::rectangle(
                editor.document.visit.canvas.ready.as_ref().unwrap().area,
            )));
            editor.apply_pick(cx);
        });
        let call = gate.next(app);
        app.update(|editor| {
            editor.document.visit.interaction_action = None;
            editor.document.visit.canvas.ready = None;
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
            assert_eq!(editor.document.state.project, before);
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
            assert_eq!(editor.document.state.project, before);
            assert!(!editor.measurement_pending() && !editor.interaction_blocked());
        });
    });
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
                    let work = query(&cx, |_| Ok(42_u32));
                    run(&cx, "Independent sample", work).await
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
                pollster::block_on(task),
                if cancel { None } else { Some(42) }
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
fn native_acquisition_wait_does_not_occupy_blocking_job_capacity() {
    let file = crate::raw::fixture::bayer_dng();
    let (entered, starts) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let resume = Mutex::new(resume);
    let sources = source_loading::SourceLoader::new_observed(move |_, phase, _| {
        if matches!(phase, source_loading::NativePhase::UnpackBegin) {
            entered.send(()).unwrap();
            resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
        }
        Ok(())
    });
    let store = Arc::new(SourceCache::new(0));
    let ticket = sources
        .submit(
            source_loading::Request {
                path: file.path().to_owned(),
                wb: Some([1.; 4]),
                expected: None,
                key: None,
            },
            source_loading::Priority::Foreground,
        )
        .unwrap();
    starts.recv_timeout(Duration::from_secs(5)).unwrap();
    let executor = async_executor::LocalExecutor::new();
    let measurement = executor.spawn(async move {
        let source = ticket.await.map_err(|error| error.to_string())?;
        let scan = source.clone();
        // The SDK marks repeated/interpolated border samples ineligible. Admission
        // is the subject here, so measure an ordinary interior rather than borders.
        let area = scan.area();
        let region = Rect {
            x: area.x + 8,
            y: area.y + 8,
            width: area.width - 16,
            height: area.height - 16,
        };
        let image = source;
        crate::background::run(move |_| {
            crate::sampling::camera::reference_coverage(&image, None, Coverage::rectangle(region))
                .map_err(|error| error.to_string())
        })
        .await
        .map_err(|_| "worker panicked".to_owned())?
    });
    let unrelated = executor.spawn(async move { crate::background::run(|_| 42).await });
    let value = futures_lite::future::block_on(executor.run(async {
        assert_eq!(unrelated.await.unwrap(), 42);
        release.send(()).unwrap();
        measurement.await.unwrap()
    }));
    assert!(value.is_finite() && value.min_element() > 0.);
    assert_eq!(store.charges().retained, 0);
}
