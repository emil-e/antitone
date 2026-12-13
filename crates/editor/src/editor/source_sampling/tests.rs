use super::*;
use crate::{editor::tests::authored_fixture, processing::InputSettings, source};
use futures_lite::future::{block_on, poll_once};
use futures_util::future::BoxFuture;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

struct NativeOnly {
    loader: source::SourceLoader,
    inspections: AtomicUsize,
    loads: AtomicUsize,
}

impl Default for NativeOnly {
    fn default() -> Self {
        Self {
            loader: source::SourceLoader::new(),
            inspections: 0.into(),
            loads: 0.into(),
        }
    }
}

impl SourceProvider for NativeOnly {
    fn inspect(
        &self,
        request: source::InspectionRequest,
    ) -> BoxFuture<'_, Result<source::InspectedHeader, source::Error>> {
        self.inspections.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            let mut header = self.loader.inspect(request).await?;
            header.capture_flip = Err(source::Error::Unavailable("orientation unavailable"));
            Ok(header)
        })
    }

    fn load_source(&self, key: SourceKey, priority: Priority) -> source::SourceFuture<'_> {
        self.loads.fetch_add(1, Ordering::Relaxed);
        self.loader.load_source(key, priority)
    }

    fn load_preview(&self, _: SourceKey) -> source::PreviewFuture<'_> {
        panic!("source sampling must not meter a positive")
    }

    fn available_proxy(&self, _: &SourceKey) -> Option<Arc<source::CameraPixels>> {
        panic!("source sampling must not consult proxy state")
    }
}

#[test]
fn a_cold_grid_uses_native_pixels_without_orientation_or_a_metering_preview() {
    let raw = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let mut document = Document::default();
    document.import(&[raw.path().into()]).unwrap();
    document.project.input = InputSettings::Digital {};
    let id = document.project.sources[0].id;
    document.project.source_mut(id).unwrap().orientation = None;
    for entry in &mut Arc::make_mut(&mut document.development_metadata).entries {
        entry.initial_photo = None;
    }
    let initialization = Initialization::default();
    let (_, capture) = document.source_development(id, &initialization).unwrap();
    assert!(capture.resolved().is_err());
    let retained = SamplingInputs::for_document(&document, &initialization);
    let provider = NativeOnly::default();
    let sampler = retained.access();
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert!(
        block_on(sampler.acquire(&document, id, &initialization, &provider, &cancelled))
            .unwrap()
            .is_none()
    );
    assert!(capture.resolved().is_err());
    assert_eq!(provider.inspections.load(Ordering::Relaxed), 0);
    assert_eq!(provider.loads.load(Ordering::Relaxed), 0);

    let acquire = || {
        block_on(sampler.acquire(
            &document,
            id,
            &initialization,
            &provider,
            &Cancellation::default(),
        ))
        .unwrap()
        .unwrap()
    };
    let sample = acquire();
    assert_eq!(sample.key.development().white_balance, [2., 1., 3., 1.]);
    assert!(
        capture
            .orientation(document.project.source(id).unwrap())
            .is_err()
    );
    assert!(Arc::ptr_eq(&sample.grid, &acquire().grid));
    assert_eq!(provider.inspections.load(Ordering::Relaxed), 1);
    assert_eq!(provider.loads.load(Ordering::Relaxed), 1);
    provider.loader.close();
}

#[test]
fn grading_does_not_invalidate_original_inputs_but_development_changes_do() {
    let editor = authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    let mut document = editor.document.capture();
    let id = document.project.sources[0].id;
    let input = crate::editor::tests::source_grid(&document, id);
    let inputs = SamplingInputs::for_document(&document, &Initialization::default());
    inputs.insert(id, document.source_key(id).unwrap(), input.clone());
    document.project.input.film_baseline_mut().unwrap().exposure = 2.;
    inputs.retain(&document, &Initialization::default());
    assert!(Arc::ptr_eq(
        &inputs.get(id, &document.source_key(id).unwrap()).unwrap(),
        &input
    ));
    document.project.source_mut(id).unwrap().path = "unavailable.dng".into();
    assert!(document.source_key(id).is_err());
    inputs.retain(&document, &Initialization::default());
    assert_eq!(inputs.retained_bytes(), 0);
}

#[test]
fn document_install_releases_removed_inputs_without_reviving_stale_retention() {
    let mut editor = authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    let id = editor.document.project.sources[1].id;
    let loader = source::SourceLoader::new();
    let captured = editor.document.capture();
    let job = editor.document.sampling_inputs.access();
    let samples = block_on(job.acquire(
        &captured,
        id,
        &editor.document.initialization,
        &loader,
        &Cancellation::default(),
    ))
    .unwrap()
    .unwrap();
    let weak = Arc::downgrade(&samples.grid);
    assert!(editor.document.sampling_inputs.retained_bytes() > 0);

    let mut removed = captured.clone();
    removed.project.remove_from_filmstrip(id).unwrap();
    editor.document.install(removed);
    assert_eq!(editor.document.sampling_inputs.retained_bytes(), 0);
    assert!(
        weak.upgrade().is_some(),
        "a consumer retains its acquired grid"
    );
    drop(samples);
    assert!(
        weak.upgrade().is_none(),
        "document snapshots and waiters don't pin other grids"
    );

    let late = block_on(job.acquire(
        &captured,
        id,
        &editor.document.initialization,
        &loader,
        &Cancellation::default(),
    ))
    .unwrap()
    .unwrap();
    assert_eq!(late.key, captured.source_key(id).unwrap());
    assert_eq!(editor.document.sampling_inputs.retained_bytes(), 0);
    editor.document.install(captured);
    assert_eq!(editor.document.sampling_inputs.retained_bytes(), 0);
    loader.close();
}

#[test]
fn unrelated_document_publication_keeps_a_pending_grid_eligible_for_retention() {
    use crate::editor::source::provider_fixture::ProviderFixture;

    let mut editor = authored_fixture(&["roll-0.dng"]);
    let id = editor.document.project.sources[0].id;
    let captured = editor.document.capture();
    let initialization = editor.document.initialization.clone();
    let sampler = editor.document.sampling_inputs.access();
    let loader = source::SourceLoader::new();
    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);
    let cancelled = Cancellation::default();
    let mut pending = std::pin::pin!(sampler.acquire(
        &captured,
        id,
        &initialization,
        provider.as_ref(),
        &cancelled,
    ));
    assert!(block_on(poll_once(&mut pending)).is_none());
    let held = control.wait(Duration::from_secs(5));

    let mut edited = captured.clone();
    edited.project.input.film_baseline_mut().unwrap().exposure += 1.;
    editor.document.install(edited);
    assert!(held.resume());
    let completed = block_on(pending).unwrap().unwrap();
    let retained = editor
        .document
        .sampling_inputs
        .get(id, &completed.key)
        .unwrap();
    assert!(Arc::ptr_eq(&retained, &completed.grid));
    loader.close();
}

#[test]
fn cancelling_a_running_capture_keeps_the_native_lease_until_the_worker_stops() {
    let raw = crate::raw_fixture::bayer_dng();
    let native = DevelopedSource::open(raw.path(), Some([1.; 4])).unwrap();
    let weak = Arc::downgrade(&native);
    let (entered, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let cancelled = Cancellation::default();
    let mut capture = std::pin::pin!(capture_grid(native, &cancelled, move || {
        entered.send(()).unwrap();
        resume.recv_timeout(Duration::from_secs(5)).unwrap();
    }));
    assert!(block_on(poll_once(&mut capture)).is_none());
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    cancelled.cancel();
    assert!(block_on(poll_once(&mut capture)).is_none());
    assert!(weak.upgrade().is_some());
    release.send(()).unwrap();
    assert!(block_on(capture).unwrap().is_none());
    assert!(weak.upgrade().is_none());
}
