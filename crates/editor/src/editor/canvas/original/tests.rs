use super::*;

use crate::photographic::parameters::ProcessingParameters;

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
        source: crate::editor::tests::developed_fixture(),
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
    assert!(captured.as_ref() == &signature);
    assert!(owner.task.is_none(), "capturing input does not stage work");

    owner.observe(request(0.5));
    assert!(
        owner.request().is_none(),
        "changed demand restarts debounce"
    );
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
        &UiContext::<Editor>::render_only().executor(),
        |_| panic!("no task started"),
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
