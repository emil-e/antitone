use super::*;
use crate::{editor::tests::authored_fixture, processing::InputSettings, source};
use futures_lite::future::{block_on, poll_once};
use futures_util::future::BoxFuture;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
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
fn cold_grids_and_capture_pose_come_from_one_native_lease_without_a_metering_preview() {
    let raw = crate::dng_fixture::Fixture {
        side: 512,
        orientation: 6,
        neutral: [(1, 2), (1, 1), (1, 3)],
        ..Default::default()
    }
    .write();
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
    let provider = Arc::new(NativeOnly::default());
    let sampler = retained.access();
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert!(
        block_on(sampler.acquire(&document, id, &initialization, provider.clone(), &cancelled))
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
            provider.clone(),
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
    assert_eq!(
        sample.capture_orientation,
        Some(Orientation {
            turns: crate::geometry::QuarterTurns::One,
            ..Default::default()
        })
    );
    assert_eq!(sample.photo_grid.size().into_iter().max(), Some(384));
    assert_eq!(sample.photo_grid.area(), sample.grid.area());
    assert_eq!(
        retained.retained_bytes(),
        sample.grid.retained_bytes() + sample.photo_grid.retained_bytes(),
    );
    let reused = acquire();
    assert!(Arc::ptr_eq(&sample.grid, &reused.grid));
    assert!(Arc::ptr_eq(&sample.photo_grid, &reused.photo_grid));
    assert_eq!(sample.capture_orientation, reused.capture_orientation);
    assert_eq!(provider.inspections.load(Ordering::Relaxed), 1);
    assert_eq!(provider.loads.load(Ordering::Relaxed), 1);

    document.project.input = InputSettings::default();
    retained.retain(&document, &initialization);
    assert_eq!(retained.retained_bytes(), 0);
    let changed = block_on(sampler.acquire(
        &document,
        id,
        &initialization,
        provider.clone(),
        &Cancellation::default(),
    ))
    .unwrap()
    .unwrap();
    assert_eq!(changed.key.development().white_balance, [1.; 4]);
    assert_eq!(provider.loads.load(Ordering::Relaxed), 2);
    assert!(!Arc::ptr_eq(&sample.photo_grid, &changed.photo_grid));
    provider.loader.close();
}

#[test]
fn grading_keeps_both_grids_but_replacing_the_source_releases_them() {
    let editor = authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    let mut document = editor.document.capture();
    let id = document.project.sources[0].id;
    let initialization = Initialization::default();
    let inputs = SamplingInputs::for_document(&document, &initialization);
    let sampler = inputs.access();
    let loader = source::SourceLoader::new();
    let acquire = |document: &Document| {
        block_on(sampler.acquire(
            document,
            id,
            &initialization,
            loader.provider(None),
            &Cancellation::default(),
        ))
        .unwrap()
        .unwrap()
    };
    let input = acquire(&document);
    document.project.input.film_baseline_mut().unwrap().exposure = 2.;
    inputs.retain(&document, &initialization);
    loader.close();
    let reused = acquire(&document);
    assert!(Arc::ptr_eq(&input.grid, &reused.grid));
    assert!(Arc::ptr_eq(&input.photo_grid, &reused.photo_grid));

    document.project.source_mut(id).unwrap().path = "unavailable.dng".into();
    assert!(document.source_key(id).is_err());
    inputs.retain(&document, &initialization);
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
        loader.provider(None),
        &Cancellation::default(),
    ))
    .unwrap()
    .unwrap();
    let weak = Arc::downgrade(&samples.grid);
    let weak_photo = Arc::downgrade(&samples.photo_grid);
    assert!(editor.document.sampling_inputs.retained_bytes() > 0);

    let mut removed = captured.clone();
    removed.project.remove_from_filmstrip(id).unwrap();
    editor.document.install(removed);
    assert_eq!(editor.document.sampling_inputs.retained_bytes(), 0);
    assert!(
        weak.upgrade().is_some() && weak_photo.upgrade().is_some(),
        "a consumer retains both acquired grids"
    );
    drop(samples);
    assert!(
        weak.upgrade().is_none() && weak_photo.upgrade().is_none(),
        "document snapshots and waiters don't pin other grids"
    );

    let late = block_on(job.acquire(
        &captured,
        id,
        &editor.document.initialization,
        loader.provider(None),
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
    let sampling = sampler.acquire(&captured, id, &initialization, provider, &cancelled);
    let mut pending = std::pin::pin!(sampling);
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
fn cacheless_waiters_share_acquisition_and_both_grids_when_one_cancels() {
    use crate::editor::source::provider_fixture::ProviderFixture;

    let raw = crate::dng_fixture::Fixture {
        side: 512,
        ..Default::default()
    }
    .write();
    let mut document = Document::default();
    document.import(&[raw.path().into()]).unwrap();
    let id = document.project.sources[0].id;
    let initialization = Initialization::default();
    let retained = SamplingInputs::for_document(&document, &initialization);
    let sampler = retained.access();
    let loader = source::SourceLoader::new();
    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);

    let first_stop = Cancellation::default();
    let keep_going = Cancellation::default();
    let acquire =
        |cancelled| sampler.acquire(&document, id, &initialization, provider.clone(), cancelled);
    let mut first = std::pin::pin!(acquire(&first_stop));
    let mut second = std::pin::pin!(acquire(&keep_going));
    let mut third = std::pin::pin!(acquire(&keep_going));
    assert!(block_on(poll_once(&mut first)).is_none());
    let held = control.wait(Duration::from_secs(5));
    assert!(block_on(poll_once(&mut second)).is_none());
    assert!(block_on(poll_once(&mut third)).is_none());
    assert!(
        control.take().is_none(),
        "one provider request for all three waiters"
    );

    first_stop.cancel();
    assert!(block_on(first).unwrap().is_none());
    assert!(!held.is_retired());
    assert!(held.resume());
    let second = block_on(second).unwrap().unwrap();
    let third = block_on(third).unwrap().unwrap();
    assert!(Arc::ptr_eq(&second.grid, &third.grid));
    assert!(Arc::ptr_eq(&second.photo_grid, &third.photo_grid));
    assert_ne!(second.grid.size(), second.photo_grid.size());
    assert_eq!(
        retained.retained_bytes(),
        second.grid.retained_bytes() + second.photo_grid.retained_bytes(),
    );
    loader.close();
}

#[test]
fn retiring_a_running_capture_keeps_the_native_lease_until_the_worker_stops() {
    let raw = crate::raw_fixture::bayer_dng();
    let native = DevelopedSource::open(raw.path(), Some([1.; 4])).unwrap();
    let development =
        source::Development::from_developed(&native, source::DevelopmentWhiteBalance::AsShot)
            .unwrap();
    let key = SourceKey::capture(raw.path(), &development).unwrap();
    let weak = Arc::downgrade(&native);
    let (entered, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let mut capture = Box::pin(capture_grids(key, native, move |stop| {
        entered.send(stop.clone()).unwrap();
        resume.recv_timeout(Duration::from_secs(5)).unwrap();
    }));
    assert!(block_on(poll_once(&mut capture)).is_none());
    let stop = started.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(capture);
    assert!(stop.is_cancelled());
    assert!(weak.upgrade().is_some());
    release.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while weak.upgrade().is_some() {
        assert!(
            Instant::now() < deadline,
            "native lease outlived capture cleanup"
        );
        std::thread::yield_now();
    }
}
