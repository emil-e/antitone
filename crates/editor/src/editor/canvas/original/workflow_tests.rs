use super::*;
use crate::application::test_support::with_application;
use crate::editor::OutputTarget;
use crate::editor::ViewRequest;
use crate::editor::canvas::tests::{pending_correction, set_fixture_correction};
use crate::photographic::parameters::ProcessingParameters;
use std::time::{Duration, Instant};

fn editor() -> Editor {
    crate::editor::tests::authored_fixture(&[])
}

fn inspection(ev: f64) -> PhotographRequest {
    PhotographRequest::inspection(ProcessingParameters::source_inspection(ev).unwrap()).unwrap()
}

fn demand_input(ev: f64) -> (Demand, std::sync::Weak<crate::scan::DevelopedSource>) {
    let source = crate::editor::tests::developed_fixture();
    let resource = Arc::downgrade(&source);
    let view = ViewRequest {
        area: source.area(),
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

fn start(
    original: &mut OriginalView,
    editor: &mut Editor,
    wanted: Demand,
    cx: &UiContext<'_, Editor>,
) {
    original.observe(wanted);
    original.last_edit = Instant::now() - Duration::from_secs(1);
    original.request_with(
        editor.display.renderer.as_ref(),
        &editor.status.handle(),
        &egui::Context::default(),
        &cx.executor(),
    );
}

fn working_demand(e: &mut Editor, cx: &UiContext<'_, Editor>) -> std::sync::Weak<DevelopedSource> {
    let (wanted, resource) = demand_input(0.);
    let mut frame = crate::frame_raster::FrameRaster::full(wanted.composition).unwrap();
    frame.output = wanted.view.output;
    let demand = crate::editor::canvas::interactive::Demand::new(
        wanted.source,
        frame,
        frame.output,
        wanted.capture,
        e.display.target(e.document.target()),
    );
    e.document
        .view()
        .preview_mut()
        .working
        .show(Some(demand), &egui::Context::default(), &cx.executor())
        .unwrap();
    resource
}

fn reference_demand(
    e: &mut Editor,
    ev: f64,
    cx: &UiContext<'_, Editor>,
) -> std::sync::Weak<crate::scan::DevelopedSource> {
    let (wanted, resource) = demand_input(ev);
    let state = e.document.flat_edit().unwrap();
    let mut state = state.borrow_mut();
    let original = state.view.test_original_mut();
    original.observe(wanted);
    original.last_edit = Instant::now() - Duration::from_secs(1);
    original.request_with(
        e.display.renderer.as_ref(),
        &e.status.handle(),
        &egui::Context::default(),
        &cx.executor(),
    );
    resource
}

#[test]
fn original_request_awaits_its_captured_correction_without_an_inspector_observer() {
    let mut editor = editor();
    let (mut wanted, _) = demand_input(0.);
    let resources = pending_correction(&mut editor, &wanted.source);
    wanted.capture = wanted
        .capture
        .with_inspection_correction(resources.map().cloned());
    let preview = editor.display.renderer.clone().unwrap();
    let dispatch = crate::background::testing::pause();
    let mut original = OriginalView::default();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            start(&mut original, editor, wanted.clone(), cx);
        });
        app.update(|editor| set_fixture_correction(editor, None));
        app.run_until(Duration::from_secs(15), |_| resources.prepared().is_some());
        assert!(original.refining() && original.settled().is_none());
        assert!(!original.failed());

        drop(dispatch);
        app.run_until(Duration::from_secs(15), |_| original.settled().is_some());
        let correction = pollster::block_on(resources.acquire()).unwrap().unwrap();
        let corrected = {
            assert!(!original.failed() && !original.refining());
            assert!(Arc::ptr_eq(
                original
                    .wanted
                    .as_ref()
                    .unwrap()
                    .capture
                    .correction_map()
                    .unwrap(),
                correction.field()
            ));
            original.settled().unwrap().1
        };
        let corrected = crate::preview_readback::frame_pixels(
            preview.evaluation().device(),
            preview.queue(),
            &corrected,
        );

        wanted.capture = wanted.capture.with_inspection_correction(None);
        app.enter(|editor, cx| {
            start(&mut original, editor, wanted.clone(), cx);
        });
        app.run_until(Duration::from_secs(15), |_| original.settled().is_some());
        let uncorrected = original.settled().unwrap().1;
        let uncorrected = crate::preview_readback::frame_pixels(
            preview.evaluation().device(),
            preview.queue(),
            &uncorrected,
        );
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
    let resources = pending_correction(&mut editor, &wanted.source);
    wanted.capture = wanted
        .capture
        .with_inspection_correction(resources.map().cloned());
    let mut original = OriginalView::default();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            start(&mut original, editor, wanted, cx);
        });
        assert!(resources.pending());
        app.enter(|editor, cx| {
            *editor
                .document
                .fixture()
                .project
                .input
                .flat_field_mut()
                .unwrap() = None;
            start(&mut original, editor, demand_input(0.2).0, cx);
        });
        app.run_until(Duration::from_secs(15), |_| original.settled().is_some());
        let completed = {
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
                    .capture
                    .correction_map()
                    .is_none()
            );
            original.settled().unwrap().1
        };
        let retired = app
            .access()
            .spawn(move |_| async move { resources.acquire().await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| retired.is_finished());
        app.pump();
        assert!(!original.failed());
        assert!(Arc::ptr_eq(&original.settled().unwrap().1, &completed));
    });
}

#[test]
fn working_view_can_complete_while_the_reference_view_is_active() {
    let mut e = editor();
    crate::editor::tests::add_ready_fixture(&mut e);
    let reference = e.document.view().loaded().unwrap();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        app.enter(working_demand);
        app.pump();
        app.update(|e| crate::editor::tests::paused_reference_fixture(e, reference, None));
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        app.read(|e| {
            assert!(e.document.flat_edit().is_some());
            let state = e.document.flat_edit().unwrap();
            let state = state.borrow();
            assert!(state.view.test_original().settled().is_none());
            assert!(!state.view.test_original().refining());
            assert!(!e.document.view().preview().working.preparing());
        });
    });
}

#[test]
fn ending_reference_view_retires_its_reconstruction_but_keeps_working_demand() {
    let mut e = editor();
    crate::editor::tests::add_ready_fixture(&mut e);
    let reference = e.document.view().loaded().unwrap();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        let working = app.enter(working_demand);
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
            e.document.view().preview().working.support_ready()
        });
        app.read(|e| assert!(e.document.flat_edit().is_none()));
    });
}

#[test]
fn working_view_and_flat_reconstruction_complete_and_request_repaint_without_painting() {
    use crate::application::test_support::TestApplication;
    use std::{
        cell::RefCell,
        sync::atomic::{AtomicUsize, Ordering},
    };

    let mut e = editor();
    crate::editor::tests::add_ready_fixture(&mut e);
    let reference = e.document.view().loaded().unwrap();
    crate::editor::tests::paused_reference_fixture(&mut e, reference, None);

    // Both requests already own their native samples.
    e.set_source_backend(None, None);
    e.gpu = None;
    let state = RefCell::new(Some(e));
    let repaints = Arc::new(AtomicUsize::new(0));
    let notify = repaints.clone();
    let mut app = TestApplication::new(&state, move || {
        notify.fetch_add(1, Ordering::Relaxed);
    });
    app.enter(|e, access| {
        working_demand(e, access);
        reference_demand(e, 0.5, access);
    });
    app.run_until(Duration::from_secs(15), |e| {
        e.document.view().preview().working.support_ready()
            && e.document
                .flat_edit()
                .unwrap()
                .borrow()
                .view
                .test_original()
                .rendered()
                .is_some()
    });
    app.read(|e| {
        let flat = e.document.flat_edit().unwrap();
        let flat = flat.borrow();
        let photo_view = e.document.view();
        let photo = &photo_view.preview().working;
        assert!(photo.completed_capture().unwrap() == &inspection(0.));
        assert_eq!(photo.current_frame().unwrap().output, [16, 12]);
        assert!(!photo.preparing());
        let reference = flat.view.test_original();
        let (view, image) = reference.settled().unwrap();
        assert_eq!(view.output, [16, 12]);
        assert_eq!(image.size(), view.output);
        assert!(image.matches_photograph(&inspection(0.5)));
        assert!(!reference.refining());
    });
    assert_eq!(repaints.load(Ordering::Relaxed), 2);
}

#[test]
fn rapid_output_demand_drops_queued_inputs_and_only_latest_reconstruction_can_publish() {
    let e = editor();
    let hold = crate::background::testing::pause();
    let mut original = OriginalView::default();
    with_application(e, |app| {
        let mut retired = Vec::new();
        for n in 0..40 {
            app.enter(|e, access| {
                let (wanted, resource) = demand_input(n as f64 / 100.);
                start(&mut original, e, wanted, access);
                retired.push(resource);
            });
            app.pump();
        }
        assert!(
            retired[..39]
                .iter()
                .all(|source| source.upgrade().is_none()),
            "queued physical jobs must not retain every slider snapshot"
        );
        assert!(original.settled().is_none());
        drop(hold);
        app.run_until(Duration::from_secs(15), |_| original.settled().is_some());
        let (_, image) = original.settled().unwrap();
        assert!(image.matches_photograph(&inspection(0.39)));
        assert!(!original.refining());
    });
}

#[test]
fn replacing_an_original_view_retires_queued_work_without_publishing_to_its_successor() {
    let e = editor();
    let hold = crate::background::testing::pause();
    let mut original = OriginalView::default();
    with_application(e, |app| {
        let (wanted, resource) = demand_input(0.);
        app.enter(|e, access| start(&mut original, e, wanted, access));
        app.pump();
        original = OriginalView::default();
        app.pump();
        assert!(resource.upgrade().is_none());
        app.enter(|e, access| {
            start(&mut original, e, demand_input(0.2).0, access);
            let current = &original;
            assert!(current.refining() && !current.failed() && current.settled().is_none());
        });
        drop(hold);
        app.run_until(Duration::from_secs(15), |_| original.settled().is_some());
        assert!(
            original
                .rendered()
                .unwrap()
                .matches_photograph(&inspection(0.2))
        );
        assert!(!original.failed());
    });
}

#[test]
fn withdrawing_demand_releases_input_before_worker_dispatch() {
    let e = editor();
    let hold = crate::background::testing::pause();
    let mut original = OriginalView::default();
    with_application(e, |app| {
        let (wanted, source) = demand_input(0.);
        app.enter(|e, access| start(&mut original, e, wanted, access));
        app.pump();
        original.leave();
        app.pump();
        assert!(source.upgrade().is_none());
        assert!(!original.refining());
        assert!(original.task.as_ref().is_none_or(|task| task.is_finished()));

        drop(hold);
    });
}

#[test]
fn only_the_live_attempt_can_report_failure_when_identical_demand_returns() {
    let (mut wanted, _) = demand_input(0.);
    wanted.view.area.width = u32::MAX;
    let hold = crate::background::testing::pause();
    let mut original = OriginalView::default();
    with_application(editor(), |app| {
        let retired = app.enter(|e, cx| {
            start(&mut original, e, wanted.clone(), cx);
            Arc::downgrade(original.wanted.as_ref().unwrap())
        });
        app.pump();
        assert!(retired.upgrade().is_some());

        // Queue the old continuation's wake before withdrawing its demand.
        drop(hold);
        let hold_successor = crate::background::testing::pause();
        app.enter(|e, cx| {
            original.leave();
            e.status.set("Waiting for current view");
            start(&mut original, e, wanted.clone(), cx);
        });
        app.pump();
        assert!(retired.upgrade().is_none());
        app.read(|e| {
            assert!(original.refining() && original.rendered().is_none());
            assert_eq!(e.status.get(), "Waiting for current view");
        });

        drop(hold_successor);
        app.run_until(Duration::from_secs(15), |_| original.failed());
        app.enter(|e, cx| {
            assert!(!original.refining() && original.rendered().is_none());
            assert!(e.status.get().starts_with("Original view failed:"));
            e.status.set("Later feedback");
            start(&mut original, e, wanted, cx);
            assert!(!original.refining());
        });
        app.pump();
        app.read(|e| {
            assert!(original.failed());
            assert_eq!(e.status.get(), "Later feedback");
        });
    });
}
