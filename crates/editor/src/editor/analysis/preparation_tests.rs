use super::*;
use crate::editor::source::provider_fixture::ProviderFixture;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

pub(in crate::editor) fn fixture_document() -> (
    Document,
    tempfile::TempDir,
    wgpu::Device,
    crate::gpu::submission::Queue,
) {
    let instance = crate::gpu::instance();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(crate::gpu::submission::request_device(
        &adapter,
        &Default::default(),
    ))
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let fixture =
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join("tests/fixtures/raw");
    let paths: Vec<_> = ["roll-0.dng", "roll-1.dng"]
        .iter()
        .map(|name| {
            let path = directory.path().join(name);
            std::fs::copy(fixture.join(name), &path).unwrap();
            path
        })
        .collect();
    let mut document = Document::default();
    document.import(&paths).unwrap();
    document.project.set_dmin(Some([0.8; 3]));
    (document, directory, device, queue)
}

pub(in crate::editor) struct ObservedSources {
    loader: source_loading::SourceLoader,
    backend: Arc<dyn SourceProvider>,
}

impl ObservedSources {
    pub(in crate::editor) fn provider(&self) -> Arc<dyn SourceProvider> {
        self.backend.clone()
    }

    pub(in crate::editor) fn close(&self) {
        self.loader.close();
    }
}

pub(in crate::editor) fn observed() -> (ObservedSources, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let loader = source_loading::SourceLoader::new();
    let backend = ProviderFixture::observing(loader.provider(None), move |_, _| {
        observed.fetch_add(1, Ordering::Relaxed);
    });
    (ObservedSources { loader, backend }, count)
}

fn detect(
    document: &mut Document,
    scheduler: &ObservedSources,
    _device: &wgpu::Device,
    _queue: &crate::gpu::submission::Queue,
) {
    let metadata = futures_lite::future::block_on(crate::editor::spatial::preparation::prepare(
        Arc::new(document.clone()),
        scheduler.provider(),
        Default::default(),
        Arc::default(),
        Default::default(),
        |_| {},
    ))
    .unwrap()
    .unwrap();
    document.spatial_metadata = Arc::new(metadata);
    assert!(!document.ready_spatial_metadata().groups.is_empty());
}

#[test]
fn region_acquisition_and_review_do_not_require_unrelated_look_device_admission() {
    use crate::colour_treatments::{Lut3D, LutAsset};
    let (mut document, _directory, _, _) = fixture_document();
    let instance = crate::gpu::instance();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, _) = pollster::block_on(crate::gpu::submission::request_device(
        &adapter,
        &wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits {
                max_storage_buffer_binding_size: 1024,
                ..Default::default()
            },
            ..Default::default()
        },
    ))
    .unwrap();
    document.project.rendering.lut = Some(Arc::new(LutAsset::new(
        "Valid look beyond this device's capacity".into(),
        Arc::new(Lut3D::new(5, [0.; 3], [1.; 3], vec![[0.5; 3]; 125]).unwrap()),
    )));
    serde_json::to_value(&document.project).unwrap();
    assert!(
        crate::photographic::stages::look::Lut::require_limits(
            &device.limits(),
            document.project.rendering.lut.as_ref().unwrap().lut()
        )
        .is_err(),
        "the look must actually fail the unrelated GPU admission check"
    );
    let before = document.project.clone();
    let (loader, count) = observed();
    let initialization = Arc::new(crate::photo_acquisition::Initialization::default());
    let retained =
        crate::editor::source_sampling::SamplingInputs::for_document(&document, &initialization);
    let sampler = retained.access();
    let prepared = pollster::block_on(crate::editor::spatial::preparation::prepare(
        Arc::new(document.clone()),
        loader.provider(),
        sampler.clone(),
        initialization.clone(),
        Default::default(),
        |_| {},
    ))
    .unwrap()
    .unwrap();
    document.spatial_metadata = Arc::new(prepared);
    assert!(retained.retained_bytes() > 0);
    assert_eq!(count.load(Ordering::Relaxed), 2);
    loader.close();
    for id in document.project.source_ids() {
        let key = document.source_key_with(id, &initialization).unwrap();
        let cached = retained.get(id, &key).unwrap();
        let samples = pollster::block_on(sampler.acquire(
            &document,
            id,
            &initialization,
            loader.provider(),
            &Cancellation::default(),
        ))
        .unwrap()
        .unwrap();
        assert!(
            Arc::ptr_eq(&samples.grid, &cached),
            "retained rasters must remain usable after native acquisition shuts down"
        );
    }
    let review = pollster::block_on(prepare_review(
        document.clone(),
        Cancellation::default(),
        |_, _| {},
    ))
    .unwrap()
    .unwrap();
    assert_eq!(review.entries.len(), 2);
    assert!(review.entries.iter().all(|row| row.areas.ready()));
    assert_eq!(document.project, before);
}

#[test]
fn finished_shared_sampling_is_reused_without_changing_accepted_state() {
    let (mut document, _directory, device, queue) = fixture_document();
    let before = document.project.clone();
    let (scheduler, count) = observed();
    detect(&mut document, &scheduler, &device, &queue);
    assert_eq!(
        count.load(Ordering::Relaxed),
        2,
        "both authored sources must exercise detection"
    );
    let ready = document.spatial_metadata.clone();
    let first = assemble_review(&document, || false, |_, _| {})
        .unwrap()
        .unwrap();
    let second = assemble_review(&document, || false, |_, _| {})
        .unwrap()
        .unwrap();
    assert_eq!(first.entries, second.entries);
    assert_eq!(first.entries.len(), 2);
    assert!(first.entries.iter().all(|entry| entry.areas.ready()));
    assert_eq!(count.load(Ordering::Relaxed), 2);
    assert_eq!(document.spatial_metadata, ready);
    assert_eq!(document.project, before);
    scheduler.close();
}

#[test]
fn cancelling_review_assembly_does_not_return_partial_areas_or_discard_detection() {
    let (mut document, _directory, device, queue) = fixture_document();
    let (scheduler, count) = observed();
    detect(&mut document, &scheduler, &device, &queue);
    let before = document.project.clone();
    let ready = document.spatial_metadata.clone();
    let cancelled = std::cell::Cell::new(false);
    let result = assemble_review(
        &document,
        || cancelled.get(),
        |index, _| {
            if index == 1 {
                cancelled.set(true);
            }
        },
    )
    .unwrap();
    assert!(result.is_none());
    assert_eq!(count.load(Ordering::Relaxed), 2);
    assert_eq!(document.project, before);
    assert_eq!(document.spatial_metadata, ready);
    scheduler.close();
}

#[test]
fn unavailable_detected_components_are_reviewable_without_redetection() {
    let (mut document, _directory, device, queue) = fixture_document();
    let (scheduler, count) = observed();
    detect(&mut document, &scheduler, &device, &queue);
    let mut metadata = (*document.spatial_metadata).clone();
    let source = metadata.groups[0].sources[0].input.source;
    metadata.groups[0].sources[0].sampling = Default::default();
    metadata.groups[0].sources[0].picture = None;
    metadata.validate().unwrap();
    document.spatial_metadata = Arc::new(metadata.clone());
    let approved = assemble_review(&document, || false, |_, _| {})
        .unwrap()
        .unwrap();
    assert!(
        !approved
            .entries
            .iter()
            .find(|r| r.source == source)
            .unwrap()
            .areas
            .ready()
    );
    assert!(
        approved.entries.iter().any(|r| r.areas.ready()),
        "the positive source must remain usable"
    );
    assert_eq!(*document.spatial_metadata, metadata);
    assert_eq!(count.load(Ordering::Relaxed), 2);
    scheduler.close();
}

#[test]
fn missing_shared_detection_is_not_replaced_with_an_operation_local_detector() {
    let (document, _directory, _device, _queue) = fixture_document();
    assert!(assemble_review(&document, || false, |_, _| {}).is_err());
    assert!(document.spatial_metadata.groups.is_empty());
}

#[test]
fn async_review_uses_finished_results_without_source_dependencies() {
    let (mut document, _directory, device, queue) = fixture_document();
    let (scheduler, count) = observed();
    detect(&mut document, &scheduler, &device, &queue);
    let before = document.project.clone();
    for _ in 0..2 {
        let approved = futures_lite::future::block_on(prepare_review(
            document.clone(),
            Cancellation::default(),
            |_, _| {},
        ))
        .unwrap()
        .unwrap();
        assert_eq!(approved.entries.len(), 2);
        assert!(approved.entries.iter().all(|entry| entry.areas.ready()));
    }
    assert_eq!(count.load(Ordering::Relaxed), 2);
    assert_eq!(document.project, before);
    scheduler.close();
}

#[test]
fn async_assembly_cancellation_keeps_finished_shared_results_and_accepted_state() {
    let (mut document, _directory, device, queue) = fixture_document();
    let (scheduler, count) = observed();
    detect(&mut document, &scheduler, &device, &queue);
    let before = document.project.clone();
    let ready = document.spatial_metadata.clone();
    let cancelled = Cancellation::default();
    let control = cancelled.clone();
    let result = futures_lite::future::block_on(prepare_review(
        document.clone(),
        cancelled,
        move |index, _| {
            if index == 1 {
                control.cancel();
            }
        },
    ))
    .unwrap();
    assert!(result.is_none());
    assert_eq!(count.load(Ordering::Relaxed), 2);
    assert_eq!(document.project, before);
    assert_eq!(document.spatial_metadata, ready);
    scheduler.close();
}
