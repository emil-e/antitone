use super::*;
use crate::editor::tests::authored_fixture;

#[test]
fn cancelled_camera_acquisition_does_not_resolve_a_header_or_request_a_source() {
    use crate::{
        cancellation::Cancellation, editor::source::provider_fixture::ProviderFixture,
        processing::InputSettings,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    let raw = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let mut document = Document::default();
    document.import(&[raw.path().into()]).unwrap();
    document.project.input = InputSettings::Digital {};
    let id = document.project.sources[0].id;
    let physical = document.source_input(id, &Default::default()).unwrap();
    assert!(physical.development().unwrap().resolved().is_err());
    let starts = Arc::new(AtomicUsize::new(0));
    let observed = starts.clone();
    let loader = crate::source::SourceLoader::new();
    let provider = ProviderFixture::observing(loader.provider(None), move |_, _| {
        observed.fetch_add(1, Ordering::Relaxed);
    });
    let cancelled = Cancellation::default();
    cancelled.cancel();
    let camera = pollster::block_on(SamplingInputs::default().acquire(
        id,
        &physical,
        provider.as_ref(),
        &cancelled,
    ))
    .unwrap();
    assert!(camera.is_none());
    assert!(physical.development().unwrap().resolved().is_err());
    assert_eq!(starts.load(Ordering::Relaxed), 0);
    loader.close();
}

#[test]
fn grading_does_not_invalidate_original_inputs_but_development_changes_do() {
    let editor = authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    let mut document = editor.document.capture();
    let id = document.project.sources[0].id;
    let input = crate::editor::tests::camera_input(&document, id);
    let mut inputs = SamplingInputs::default();
    inputs.insert(id, document.source_key(id).unwrap(), input.clone());
    document.project.input.film_baseline_mut().unwrap().exposure = 2.;
    assert!(Arc::ptr_eq(
        &inputs.get(id, &document.source_key(id).unwrap()).unwrap(),
        &input
    ));
    document.project.source_mut(id).unwrap().path = "unavailable.dng".into();
    assert!(document.source_key(id).is_err());
    inputs.retain(&document, &Default::default());
    assert_eq!(inputs.retained_bytes(), 0);
}

#[test]
fn document_install_releases_removed_inputs_but_jobs_keep_their_own_snapshots() {
    let mut editor = authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    let id = editor.document.project.sources[1].id;
    let physical = editor.document.source_input(id).unwrap();
    let loader = crate::source::SourceLoader::new();
    let input = pollster::block_on(physical.camera_samples(
        &loader,
        None,
        &crate::cancellation::Cancellation::default(),
    ))
    .unwrap()
    .unwrap()
    .pixels();
    loader.close();
    let weak = Arc::downgrade(&input);
    let bytes = input.retained_bytes();
    let captured = editor.document.capture();
    editor
        .document
        .sampling_inputs
        .insert(id, captured.source_key(id).unwrap(), input.clone());
    assert_eq!(editor.document.sampling_inputs.retained_bytes(), bytes);
    let job = editor.document.sampling_inputs.clone();
    let mut removed = captured.clone();
    removed.project.remove_from_filmstrip(id).unwrap();
    editor.document.install(removed);
    assert_eq!(editor.document.sampling_inputs.retained_bytes(), 0);
    assert!(job.get(id, &captured.source_key(id).unwrap()).is_some());
    drop(input);
    drop(job);
    assert!(
        weak.upgrade().is_none(),
        "history/Document snapshots must not own sampling pixels"
    );
    editor.document.install(captured);
    assert_eq!(editor.document.sampling_inputs.retained_bytes(), 0);
}
