use super::*;
use crate::application::test_support::with_application;
use crate::editor::OutputTarget;
use crate::editor::ViewRequest;
use crate::editor::canvas::tests::pending_correction;
use crate::photographic::parameters::ProcessingParameters;
use std::time::{Duration, Instant};

fn editor() -> Editor {
    crate::editor::tests::authored_fixture(&[])
}

fn inspection(ev: f64) -> PhotographRequest {
    PhotographRequest::inspection(ProcessingParameters::source_inspection(ev).unwrap()).unwrap()
}

fn demand_input(ev: f64) -> (Demand, std::sync::Weak<crate::scan::DevelopedSource>) {
    let source = source::Context {
        reference: None,
        source: crate::editor::tests::developed_fixture(),
        correction: Default::default(),
    };
    let resource = Arc::downgrade(&source.source);
    let view = ViewRequest {
        area: source.source.area(),
        output: [16, 12],
        frame: None,
    };
    let composition =
        crate::geometry::Composition::new(view.area, Default::default(), Default::default())
            .unwrap();
    (
        Demand {
            capture: inspection(ev),
            target: OutputTarget::Srgb,
            view,
            composition,
            source,
        },
        resource,
    )
}

fn demand(
    e: &mut Editor,
    ev: f64,
    cx: &UiContext<'_, Editor>,
) -> std::sync::Weak<crate::scan::DevelopedSource> {
    let (wanted, resource) = demand_input(ev);

    start_photo(e, wanted, cx);
    resource
}

fn start_photo(e: &mut Editor, wanted: Demand, cx: &UiContext<'_, Editor>) {
    e.observe_original(Some(wanted));
    e.active_canvas_mut().original.last_edit = Instant::now() - Duration::from_secs(1);
    e.request_original(&egui::Context::default(), cx);
}

fn reference_demand(
    e: &mut Editor,
    ev: f64,
    cx: &UiContext<'_, Editor>,
) -> std::sync::Weak<crate::scan::DevelopedSource> {
    let (wanted, resource) = demand_input(ev);
    let mut state = e.document.flat_edit_mut().unwrap();
    let original = state.view.test_original_mut();
    original.observe(wanted);
    original.last_edit = Instant::now() - Duration::from_secs(1);
    original.request_with(
        Some(e.source_services.as_ref().unwrap()),
        &mut e.status,
        &egui::Context::default(),
        cx,
    );
    resource
}

#[test]
fn original_request_awaits_its_captured_correction_without_an_inspector_observer() {
    let mut editor = editor();
    let (mut wanted, _) = demand_input(0.);
    let resources = pending_correction(&mut editor, &mut wanted.source);
    wanted.capture = wanted
        .capture
        .with_inspection_correction(resources.map().cloned());
    let services = editor.source_services.clone().unwrap();
    let dispatch = crate::background::testing::pause();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.observe_original(Some(wanted.clone()));
            editor.document.visit.canvas.original.last_edit =
                Instant::now() - Duration::from_secs(1);
            editor.request_original(&egui::Context::default(), cx);
        });
        app.update(|editor| *editor.document.project.input.flat_field_mut().unwrap() = None);
        app.run_until(Duration::from_secs(15), |_| resources.prepared().is_some());
        app.read(|editor| {
            let original = &editor.document.visit.canvas.original;
            assert!(original.refining() && original.settled().is_none());
            assert!(!original.failed());
        });
        drop(dispatch);
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.visit.canvas.original.settled().is_some()
        });
        let correction = pollster::block_on(resources.acquire()).unwrap().unwrap();
        let corrected = app.read(|editor| {
            let original = &editor.document.visit.canvas.original;
            assert!(!original.failed() && !original.refining());
            assert!(Arc::ptr_eq(
                &original
                    .wanted
                    .as_ref()
                    .unwrap()
                    .source
                    .correction
                    .gpu()
                    .unwrap()
                    .unwrap(),
                &correction.gpu,
            ));
            original.settled().unwrap().1
        });
        let corrected =
            crate::preview_readback::frame_pixels(&services.device, &services.queue, &corrected);
        wanted.source.correction = Default::default();
        wanted.capture = wanted.capture.with_inspection_correction(None);
        app.enter(|editor, cx| {
            editor.observe_original(Some(wanted.clone()));
            editor.document.visit.canvas.original.last_edit =
                Instant::now() - Duration::from_secs(1);
            editor.request_original(&egui::Context::default(), cx);
        });
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.visit.canvas.original.settled().is_some()
        });
        let uncorrected =
            app.read(|editor| editor.document.visit.canvas.original.settled().unwrap().1);
        let uncorrected =
            crate::preview_readback::frame_pixels(&services.device, &services.queue, &uncorrected);
        assert!(
            corrected
                .iter()
                .chain(&uncorrected)
                .flatten()
                .all(|value| value.is_finite())
        );
        assert!(
            corrected
                .iter()
                .zip(&uncorrected)
                .any(|(corrected, uncorrected)| corrected[..3] != uncorrected[..3]),
            "the completed request must actually apply its captured RGB gains"
        );
    });
}

#[test]
fn replacing_an_original_request_does_not_dispatch_its_unpolled_correction() {
    let mut editor = editor();
    let (mut wanted, _) = demand_input(0.);
    let resources = pending_correction(&mut editor, &mut wanted.source);
    wanted.capture = wanted
        .capture
        .with_inspection_correction(resources.map().cloned());
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.observe_original(Some(wanted));
            editor.document.visit.canvas.original.last_edit =
                Instant::now() - Duration::from_secs(1);
            editor.request_original(&egui::Context::default(), cx);
        });
        assert!(resources.pending());
        app.enter(|editor, cx| {
            *editor.document.project.input.flat_field_mut().unwrap() = None;
            demand(editor, 0.2, cx);
        });
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.visit.canvas.original.settled().is_some()
        });
        let completed = app.read(|editor| {
            let original = &editor.document.visit.canvas.original;
            assert!(
                resources.pending(),
                "replacement must finish without preparing the retired map"
            );
            assert!(!original.failed() && !original.refining());
            assert!(
                original
                    .wanted
                    .as_ref()
                    .unwrap()
                    .source
                    .correction
                    .map()
                    .is_none()
            );
            original.settled().unwrap().1
        });
        let retired = app
            .access()
            .spawn(move |_| async move { resources.acquire().await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| retired.is_finished());
        app.pump();
        app.read(|editor| {
            let original = &editor.document.visit.canvas.original;
            assert!(!original.failed());
            assert!(Arc::ptr_eq(&original.settled().unwrap().1, &completed));
        });
    });
}

#[test]
fn working_reconstruction_can_complete_while_the_reference_view_is_active() {
    let mut e = editor();
    crate::editor::tests::add_ready_fixture(&mut e);
    let reference = e.document.visit.canvas.ready.as_ref().unwrap().clone();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        app.enter(|e, cx| {
            demand(e, 0., cx);
        });
        app.pump();
        app.update(|e| crate::editor::tests::paused_reference_fixture(e, reference, None));
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.canvas.original.settled().is_some()
        });
        app.read(|e| {
            assert!(e.document.flat_edit().is_some());
            let state = e.document.flat_edit().unwrap();
            assert!(state.view.test_original().settled().is_none());
            assert!(!state.view.test_original().refining());
            assert!(!e.document.visit.canvas.original.refining());
        });
    });
}

#[test]
fn ending_reference_view_retires_only_its_reconstruction_not_the_working_views() {
    let mut e = editor();
    crate::editor::tests::add_ready_fixture(&mut e);
    let reference = e.document.visit.canvas.ready.as_ref().unwrap().clone();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        let working = app.enter(|e, cx| demand(e, 0., cx));
        app.pump();
        app.update(|e| crate::editor::tests::paused_reference_fixture(e, reference, None));
        let temporary = app.enter(|e, cx| reference_demand(e, 0.5, cx));
        app.pump();
        app.update(Editor::finish_flat_edit);
        app.pump();
        assert!(temporary.upgrade().is_none());
        assert!(working.upgrade().is_some());
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.canvas.original.settled().is_some()
        });
        app.read(|e| assert!(e.document.flat_edit().is_none()));
    });
}

#[test]
fn photo_and_flat_reconstructions_complete_and_request_repaint_without_painting() {
    use crate::application::test_support::TestApplication;
    use std::{
        cell::RefCell,
        sync::atomic::{AtomicUsize, Ordering},
    };

    let mut e = editor();
    crate::editor::tests::add_ready_fixture(&mut e);
    let reference = e.document.visit.canvas.ready.as_ref().unwrap().clone();
    crate::editor::tests::paused_reference_fixture(&mut e, reference, None);

    let state = RefCell::new(Some(e));
    let repaints = Arc::new(AtomicUsize::new(0));
    let notify = repaints.clone();
    let mut app = TestApplication::new(&state, move || {
        notify.fetch_add(1, Ordering::Relaxed);
    });
    app.enter(|e, access| {
        demand(e, 0., access);
        reference_demand(e, 0.5, access);
    });
    app.run_until(Duration::from_secs(15), |e| {
        e.document.visit.canvas.original.rendered().is_some()
            && e.document
                .flat_edit()
                .unwrap()
                .view
                .test_original()
                .rendered()
                .is_some()
    });
    app.read(|e| {
        let flat = e.document.flat_edit().unwrap();
        let (photo, reference) = (&e.document.visit.canvas.original, flat.view.test_original());
        for (original, ev) in [(photo, 0.), (reference, 0.5)] {
            let (view, image) = original.settled().unwrap();
            assert_eq!(view.output, [16, 12]);
            assert_eq!(image.size(), view.output);
            assert!(image.matches_photograph(&inspection(ev)));
            assert!(!original.refining());
        }
    });
    assert_eq!(repaints.load(Ordering::Relaxed), 2);
}

#[test]
fn rapid_output_demand_drops_queued_inputs_and_only_latest_reconstruction_can_publish() {
    let e = editor();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        let mut retired = Vec::new();
        for n in 0..40 {
            app.enter(|e, access| {
                retired.push(demand(e, n as f64 / 100., access));
            });
            app.pump();
        }
        assert!(
            retired[..39]
                .iter()
                .all(|source| source.upgrade().is_none()),
            "queued physical jobs must not retain every slider snapshot"
        );
        app.read(|e| assert!(e.document.visit.canvas.original.settled().is_none()));
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.canvas.original.settled().is_some()
        });
        app.read(|e| {
            let (_, image) = e.document.visit.canvas.original.settled().unwrap();
            assert!(image.matches_photograph(&inspection(0.39)));
            assert!(!e.document.visit.canvas.original.refining());
        });
    });
}

#[test]
fn leaving_a_photo_retires_queued_original_work_and_cannot_publish_into_a_revisit() {
    let e = editor();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        let resource = app.enter(|e, access| demand(e, 0., access));
        app.pump();
        app.update(|e| e.replace_photo_scope(e.document.visit.current_source));
        app.pump();
        assert!(resource.upgrade().is_none());
        app.enter(|e, access| {
            demand(e, 0.2, access);
            let current = &e.document.visit.canvas.original;
            assert!(current.refining() && !current.failed() && current.settled().is_none());
        });
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.canvas.original.settled().is_some()
        });
        app.read(|e| {
            let original = &e.document.visit.canvas.original;
            assert!(
                original
                    .rendered()
                    .unwrap()
                    .matches_photograph(&inspection(0.2))
            );
            assert!(!original.failed());
        });
    });
}

#[test]
fn leaving_a_purpose_releases_input_before_worker_dispatch() {
    let e = editor();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        let source = app.enter(|e, access| demand(e, 0., access));
        app.pump();
        app.update(|editor| editor.observe_original(None));
        app.pump();
        assert!(source.upgrade().is_none());
        app.read(|e| {
            assert!(!e.document.visit.canvas.original.refining());
            assert!(
                e.document
                    .visit
                    .canvas
                    .original
                    .task
                    .as_ref()
                    .is_none_or(|task| task.is_finished())
            );
        });
        drop(hold);
    });
}

#[test]
fn only_the_live_attempt_can_report_failure_when_identical_demand_returns() {
    let (mut wanted, _) = demand_input(0.);
    wanted.view.area.width = u32::MAX;
    let hold = crate::background::testing::pause();
    with_application(editor(), |app| {
        let retired = app.enter(|e, cx| {
            start_photo(e, wanted.clone(), cx);
            Arc::downgrade(e.active_canvas().original.wanted.as_ref().unwrap())
        });
        app.pump();
        assert!(retired.upgrade().is_some());

        // Queue the old continuation's wake before withdrawing its demand.
        drop(hold);
        let hold_successor = crate::background::testing::pause();
        app.enter(|e, cx| {
            e.observe_original(None);
            e.status = "Waiting for current view".into();
            start_photo(e, wanted.clone(), cx);
        });
        app.pump();
        assert!(retired.upgrade().is_none());
        app.read(|e| {
            let original = &e.active_canvas().original;
            assert!(original.refining() && original.rendered().is_none());
            assert_eq!(e.status, "Waiting for current view");
        });

        drop(hold_successor);
        app.run_until(Duration::from_secs(15), |e| {
            e.active_canvas().original.failed()
        });
        app.enter(|e, cx| {
            let original = &e.active_canvas().original;
            assert!(!original.refining() && original.rendered().is_none());
            assert!(e.status.starts_with("Original view failed:"));
            e.status = "Later feedback".into();
            start_photo(e, wanted, cx);
            assert!(!e.active_canvas().original.refining());
        });
        app.pump();
        app.read(|e| {
            assert!(e.active_canvas().original.failed());
            assert_eq!(e.status, "Later feedback");
        });
    });
}
