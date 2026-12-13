use super::*;
use crate::editor::tests::UiFixture;
use crate::photographic::parameters::ProcessingParameters;

fn source_input() -> source::Context {
    source::Context {
        reference: None,
        source: crate::editor::tests::developed_fixture(),
        correction: Default::default(),
    }
}

fn request(ev: f64) -> Demand {
    let capture =
        PhotographRequest::inspection(ProcessingParameters::source_inspection(ev).unwrap())
            .unwrap();
    let area = Rect {
        x: 0,
        y: 0,
        width: 4,
        height: 3,
    };
    let view = ViewRequest {
        area,
        output: [4, 3],
        frame: None,
    };
    Demand {
        capture,
        target: OutputTarget::Srgb,
        view,
        composition: Composition::new(area, Default::default(), Default::default()).unwrap(),
        source: source_input(),
    }
}

#[test]
fn original_request_captures_debounced_demand_without_starting_work() {
    let mut owner = OriginalView::default();
    let signature = request(0.);
    owner.observe(signature.clone());
    assert!(owner.request().is_none());
    owner.last_edit = std::time::Instant::now() - DEBOUNCE;
    owner.observe(signature.clone());

    let captured = owner.request().unwrap();
    assert!(captured.demand.as_ref() == &signature);
    assert!(owner.task.is_none(), "capturing input does not stage work");

    owner.observe(request(0.5));
    assert!(
        owner.request().is_none(),
        "changed demand restarts debounce"
    );
}

#[test]
fn ordinary_views_never_become_original_tool_requests() {
    let mut editor = crate::editor::tests::fixture();
    crate::editor::tests::add_ready_fixture(&mut editor);
    let context = egui::Context::default();
    assert!(editor.document.visit.working_view.enabled());
    for source in [false, true] {
        editor.document.source = source;
        for _ in 0..3 {
            editor.document.visit.canvas.original.last_edit =
                std::time::Instant::now() - Duration::from_secs(1);
            crate::editor::tests::app_frame(&mut editor, &context, vec![]);
        }
        assert!(
            editor.document.visit.canvas.original.wanted.is_none()
                && !editor.document.visit.canvas.original.refining()
        );
        assert!(editor.document.visit.canvas.original.task.is_none());
    }
}

#[test]
fn an_uninitialized_viewer_does_not_paint_through_an_alternate_proxy_renderer() {
    let mut editor = crate::editor::tests::fixture();
    crate::editor::tests::add_ready_fixture(&mut editor);
    editor.document.visit.working_view = WorkingView::default();
    editor.document.source = true;
    editor.scopes.visible = false;
    let context = egui::Context::default();
    ui::configure_fonts(&context);
    for _ in 0..3 {
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 800.),
                )),
                ..Default::default()
            },
            |ui| editor.ui(ui),
        );
        output.textures_delta.clear();
        assert!(
            !output
                .shapes
                .iter()
                .any(|shape| matches!(shape.shape, egui::Shape::Callback(_))),
            "an unavailable shared renderer must not silently select a second image-processing path"
        );
    }
}

#[test]
fn a_completed_attempt_without_a_frame_can_be_retried() {
    let mut owner = OriginalView::default();
    owner.observe(request(0.));
    owner.last_edit = std::time::Instant::now() - DEBOUNCE;
    owner.task = Some(Task::completed(Ok(None)));

    assert!(!owner.refining() && !owner.failed() && owner.rendered().is_none());
    assert!(owner.request().is_some());
}

#[test]
fn unavailable_services_store_and_report_an_immediate_failure() {
    let mut owner = OriginalView::default();
    owner.observe(request(0.));
    owner.last_edit = std::time::Instant::now() - DEBOUNCE;
    let mut status = String::new();
    owner.request_with(
        None,
        &mut status,
        &egui::Context::default(),
        &UiContext::render_only(),
    );

    assert!(owner.failed());
    assert!(owner.request().is_none());
    assert_eq!(
        status,
        "Original view failed: Original reconstruction services unavailable"
    );
    owner.leave();
    assert!(owner.wanted.is_none() && owner.task.is_none() && !owner.failed());
}
