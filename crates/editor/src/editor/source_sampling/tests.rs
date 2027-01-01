use super::*;
use crate::{
    capture::{self, CaptureKey},
    editor::tests::authored_fixture,
    processing::InputSettings,
    scan::LoadedCapture,
};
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
    loader: capture::CaptureLoader,
    inspections: AtomicUsize,
    loads: AtomicUsize,
}

impl Default for NativeOnly {
    fn default() -> Self {
        Self {
            loader: capture::CaptureLoader::new(),
            inspections: 0.into(),
            loads: 0.into(),
        }
    }
}

impl CaptureProvider for NativeOnly {
    fn inspect(
        &self,
        request: capture::InspectionRequest,
    ) -> BoxFuture<'_, Result<capture::InspectedHeader, capture::Error>> {
        self.inspections.fetch_add(1, Ordering::Relaxed);
        Box::pin(async move {
            let mut header = self.loader.inspect(request).await?;
            header.capture_flip = Err(capture::Error::Unavailable("orientation unavailable"));
            Ok(header)
        })
    }

    fn load_capture(&self, key: CaptureKey, priority: Priority) -> capture::CaptureFuture<'_> {
        self.loads.fetch_add(1, Ordering::Relaxed);
        self.loader.load_capture(key, priority)
    }

    fn load_preview(&self, _: CaptureKey) -> capture::PreviewFuture<'_> {
        panic!("source sampling must not meter a positive")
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
    let id = document
        .register(crate::project::Photo::from_capture(raw.path().into()))
        .unwrap();
    document.project.input = InputSettings::Digital {};
    let facts = document.photo_facts(document.project.photo(id).unwrap());
    assert!(document.known_info(id).is_err());
    let retained = SamplingInputs::fixture(&document);
    let provider = Arc::new(NativeOnly::default());
    let sampler = retained.access();
    let cancelled = Cancellation::default();
    cancelled.cancel();
    assert!(
        block_on(sampler.acquire(&document, id, provider.clone(), &cancelled))
            .unwrap()
            .is_none()
    );
    assert!(document.known_info(id).is_err());
    assert_eq!(provider.inspections.load(Ordering::Relaxed), 0);
    assert_eq!(provider.loads.load(Ordering::Relaxed), 0);

    let acquire = || {
        block_on(sampler.acquire(&document, id, provider.clone(), &Cancellation::default()))
            .unwrap()
            .unwrap()
    };
    let sample = acquire();
    let transforms = &facts.info().unwrap().transforms;
    assert_ne!(transforms.as_shot.unwrap(), transforms.unity);
    assert_eq!(
        sample.scan_basis,
        crate::source_recipe::SourceRecipe::from_key(&sample.key).scan_basis()
    );
    assert_eq!(sample.scan_basis.matrix(), transforms.unity);
    assert!(facts.initial_orientation().is_none());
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
    retained.retain(&document);
    assert_eq!(
        retained.retained_bytes(),
        sample.grid.retained_bytes() + sample.photo_grid.retained_bytes()
    );
    let changed =
        block_on(sampler.acquire(&document, id, provider.clone(), &Cancellation::default()))
            .unwrap()
            .unwrap();
    assert_eq!(changed.key, sample.key);
    assert_eq!(provider.loads.load(Ordering::Relaxed), 1);
    assert!(Arc::ptr_eq(&sample.grid, &changed.grid));
    assert!(Arc::ptr_eq(&sample.photo_grid, &changed.photo_grid));
    provider.loader.close();
}

#[test]
fn rgb_grids_sample_the_whole_source_and_reordering_a_nonfirst_input_retires_them() {
    use crate::project::{Photo, Source};

    let codes = [6000, 12000, 18000];
    let captures = codes.map(|code| crate::raw_fixture::bayer_dng_with_rgb([code; 3]));
    let mut photo = Photo::from_capture(captures[0].path().into());
    photo.source = Source::Rgb {
        inputs: Box::new(
            captures
                .each_ref()
                .map(|capture| Source::capture(capture.path().into())),
        ),
    };
    let mut document = Document::default();
    let id = document.register(photo).unwrap();
    let retained = SamplingInputs::fixture(&document);
    let provider = Arc::new(NativeOnly::default());
    let sampler = retained.access();
    let acquire = |document: &Document| {
        block_on(sampler.acquire(document, id, provider.clone(), &Cancellation::default()))
            .unwrap()
            .unwrap()
    };

    let original = acquire(&document);
    assert_eq!(
        (original.grid.source_light(0).unwrap() * 65535.)
            .round()
            .to_array(),
        codes.map(|code| 3. * f64::from(code)),
    );
    assert_eq!(
        original.scan_basis,
        crate::processing::InputBasis::SummedRgb
    );
    assert_eq!(
        original.scan_basis.matrix(),
        original.key.info().transforms.unity
    );
    assert_eq!(provider.loads.load(Ordering::Relaxed), 3);
    let reused = acquire(&document);
    assert!(Arc::ptr_eq(&original.grid, &reused.grid));
    assert!(Arc::ptr_eq(&original.photo_grid, &reused.photo_grid));
    assert_eq!(provider.loads.load(Ordering::Relaxed), 3);

    let Source::Rgb { inputs } = &mut document.project.photo_mut(id).unwrap().source else {
        unreachable!()
    };
    inputs.swap(1, 2);
    retained.retain(&document);
    assert_eq!(retained.retained_bytes(), 0);
    let reordered = acquire(&document);
    assert_ne!(original.key, reordered.key);
    assert_eq!(
        (reordered.grid.source_light(0).unwrap() * 65535.)
            .round()
            .to_array(),
        [18000., 54000., 36000.],
    );
    assert!(!Arc::ptr_eq(&original.grid, &reordered.grid));
    assert!(!Arc::ptr_eq(&original.photo_grid, &reordered.photo_grid));
    assert_eq!(provider.loads.load(Ordering::Relaxed), 6);
    provider.loader.close();
}

#[test]
fn a_cold_grid_ignores_the_roll_flat_field_and_survives_its_removal() {
    use crate::flat_field::{FlatField, FlatFieldSettings};

    let codes = [8000, 16000, 24000];
    let raw = crate::raw_fixture::bayer_dng_with_rgb(codes);
    let mut document = Document::default();
    document.import(&[raw.path().into()]).unwrap();
    let id = document.project.photos[0].id;
    let field = FlatField::from_nodes(
        document.fixture_area(id),
        [2, 2],
        vec![glam::DVec3::splat(2.); 4],
    )
    .unwrap();
    *document.project.input.flat_field_mut().unwrap() =
        Some(FlatFieldSettings::new("reference.dng", Arc::new(field)));

    let retained = SamplingInputs::fixture(&document);
    let provider = Arc::new(NativeOnly::default());
    let sampler = retained.access();
    let acquire = |document: &Document| {
        block_on(sampler.acquire(document, id, provider.clone(), &Cancellation::default()))
            .unwrap()
            .unwrap()
    };
    let samples = acquire(&document);
    let measured = samples.grid.source_light(0).unwrap();
    assert_eq!((measured * 65535.).round().to_array(), codes.map(f64::from));

    *document.project.input.flat_field_mut().unwrap() = None;
    retained.retain(&document);
    let reused = acquire(&document);
    assert!(Arc::ptr_eq(&samples.grid, &reused.grid));
    assert!(Arc::ptr_eq(&samples.photo_grid, &reused.photo_grid));
    assert_eq!(provider.loads.load(Ordering::Relaxed), 1);
    provider.loader.close();
}

#[test]
fn a_matching_locator_cannot_substitute_for_the_registered_file() {
    let requested = crate::raw_fixture::bayer_dng();
    let other = crate::raw_fixture::bayer_dng();
    let native = LoadedCapture::open(other.path()).unwrap();
    let key = CaptureKey::for_load(
        native.path(),
        capture::FileKey::new(requested.path()),
        native.info(),
    );
    let result = block_on(capture_grids(
        key.into(),
        LoadedSource::capture(native),
        fixture_gpu(),
        |_| {},
    ));
    assert!(matches!(result, Err(Error::Raw(_))));
}

#[test]
fn grading_keeps_both_grids_but_replacing_the_source_releases_them() {
    let editor = authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    let mut document = editor.document.capture();
    let id = document.project.photos[0].id;
    let inputs = SamplingInputs::fixture(&document);
    let sampler = inputs.access();
    let loader = capture::CaptureLoader::new();
    let acquire = |document: &Document| {
        block_on(sampler.acquire(
            document,
            id,
            loader.provider(None),
            &Cancellation::default(),
        ))
        .unwrap()
        .unwrap()
    };
    let input = acquire(&document);
    document.project.input.film_baseline_mut().unwrap().exposure = 2.;
    inputs.retain(&document);
    loader.close();
    let reused = acquire(&document);
    assert!(Arc::ptr_eq(&input.grid, &reused.grid));
    assert!(Arc::ptr_eq(&input.photo_grid, &reused.photo_grid));

    document.project.photo_mut(id).unwrap().source =
        crate::project::Source::capture("unavailable.dng".into());
    assert!(document.source_key(id).is_err());
    inputs.retain(&document);
    assert_eq!(inputs.retained_bytes(), 0);
}

#[test]
fn document_install_releases_removed_inputs_without_reviving_stale_retention() {
    let mut editor = authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    let id = editor.document.accepted().project.photos[1].id;
    let loader = capture::CaptureLoader::new();
    let captured = editor.document.capture();
    let job = editor.document.sampling_inputs.access();
    let samples = block_on(job.acquire(
        &captured,
        id,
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
    let id = editor.document.accepted().project.photos[0].id;
    let captured = editor.document.capture();
    let sampler = editor.document.sampling_inputs.access();
    let loader = capture::CaptureLoader::new();
    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);
    let cancelled = Cancellation::default();
    let sampling = sampler.acquire(&captured, id, provider, &cancelled);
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
fn pending_grids_join_only_the_same_complete_ordered_source() {
    use crate::{capture::CaptureInfo, source_recipe::Inputs};

    let info = CaptureInfo::synthetic([0, 0, 16, 16], glam::DMat3::IDENTITY.to_cols_array_2d());
    let leaf = |path: &str| Inputs::Capture(CaptureKey::new(std::path::Path::new(path), &info));
    let key = SourceKey::new(Inputs::Rgb(Box::new([
        leaf("red.dng"),
        leaf("green.dng"),
        leaf("blue.dng"),
    ])))
    .unwrap();
    let reordered = SourceKey::new(Inputs::Rgb(Box::new([
        leaf("red.dng"),
        leaf("blue.dng"),
        leaf("green.dng"),
    ])))
    .unwrap();
    let replaced = SourceKey::new(Inputs::Rgb(Box::new([
        leaf("red.dng"),
        leaf("green.dng"),
        leaf("replacement.dng"),
    ])))
    .unwrap();
    let provider = Arc::new(NativeOnly::default());
    let mut state = State::default();
    let first = state.request(&key, provider.clone(), None);
    assert!(first.ptr_eq(&state.request(&key, provider.clone(), None)));
    assert!(!first.ptr_eq(&state.request(&reordered, provider.clone(), None)));
    assert!(!first.ptr_eq(&state.request(&replaced, provider, None)));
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
    let id = document.project.photos[0].id;
    let retained = SamplingInputs::fixture(&document);
    let sampler = retained.access();
    let loader = capture::CaptureLoader::new();
    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);

    let first_stop = Cancellation::default();
    let keep_going = Cancellation::default();
    let acquire = |cancelled| sampler.acquire(&document, id, provider.clone(), cancelled);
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
    let native = LoadedCapture::open(raw.path()).unwrap();
    let key = CaptureKey::capture(raw.path(), native.info()).unwrap();
    let weak = Arc::downgrade(&native);
    let (entered, started) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let mut capture = Box::pin(capture_grids(
        key.into(),
        LoadedSource::capture(native),
        fixture_gpu(),
        move |stop| {
            entered.send(stop.clone()).unwrap();
            resume.recv_timeout(Duration::from_secs(5)).unwrap();
        },
    ));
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
