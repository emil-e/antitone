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
            view: Some(view),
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

    e.observe_original(Some(wanted));
    e.active_canvas_mut().original.last_edit = Instant::now() - Duration::from_secs(1);
    e.request_original(&egui::Context::default(), cx);
    resource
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
        e.source_services.clone().unwrap(),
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
fn original_reconstruction_finishes_without_backend_or_another_paint() {
    let e = editor();
    with_application(e, |app| {
        app.enter(|e, access| {
            demand(e, 0., access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.canvas.original.settled().is_some()
        });
        app.read(|e| {
            let (view, image) = e.document.visit.canvas.original.settled().unwrap();
            assert_eq!(view.output, [16, 12]);
            assert_eq!(image.size(), view.output);
            assert!(!e.document.visit.canvas.original.refining());
        });
    });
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
        let (departed, resource) = app.enter(|e, access| {
            let resource = demand(e, 0., access);
            (e.document.visit.canvas.original.continuation(), resource)
        });
        app.pump();
        app.update(|e| e.replace_photo_scope(e.document.visit.current_source));
        app.pump();
        assert!(resource.upgrade().is_none());
        app.enter(|e, access| {
            demand(e, 0.2, access);
            let current = &e.document.visit.canvas.original;
            assert_ne!(departed, current.continuation());
            assert!(departed.receive(Err("retired".into())).is_none());
            assert!(current.refining() && !current.failed() && current.settled().is_none());
        });
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.canvas.original.settled().is_some()
        });
        let (image, visit) = app.read(|e| {
            (
                e.document.visit.canvas.original.settled().unwrap().1,
                e.visit_lifetime(),
            )
        });
        assert!(departed.receive(Err("retired".into())).is_none());
        app.read(|e| {
            assert!(visit.upgrade().is_some());
            assert!(Arc::ptr_eq(
                &image,
                &e.document.visit.canvas.original.settled().unwrap().1
            ));
            assert!(!e.document.visit.canvas.original.failed());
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
fn malformed_original_request_latches_error_and_retires_its_demand() {
    let e = editor();
    with_application(e, |app| {
        app.enter(|e, access| {
            let source = source::Context {
                reference: None,
                source: crate::editor::tests::developed_fixture(),
                correction: Default::default(),
            };
            let area = source.source.area();
            let composition =
                crate::geometry::Composition::new(area, Default::default(), Default::default())
                    .unwrap();
            let mut view = ViewRequest {
                area,
                output: [16, 12],
                frame: None,
            };
            view.area.width = u32::MAX;
            e.observe_original(Some(Demand {
                capture: inspection(0.),
                target: OutputTarget::Srgb,
                view: Some(view),
                composition,
                source,
            }));
            e.document.visit.canvas.original.last_edit = Instant::now() - Duration::from_secs(1);
            e.request_original(&egui::Context::default(), access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.canvas.original.failed()
        });
        app.read(|e| {
            assert!(e.document.visit.canvas.original.settled().is_none());
            assert!(!e.document.visit.canvas.original.refining());
            assert!(e.status.starts_with("Original view failed:"));
        });
    });
}
