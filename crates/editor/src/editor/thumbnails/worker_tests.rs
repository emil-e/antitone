use super::*;
use crate::application::test_support::with_application;
use std::{
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

#[test]
fn disk_pixels_are_shared_but_digital_exposure_is_lazy_per_registration() {
    use crate::{
        capture::{self, CaptureProvider},
        exposure_reference::ReferenceExposure,
    };
    struct Camera {
        backend: Arc<dyn CaptureProvider>,
        decodes: AtomicUsize,
        previews: AtomicUsize,
    }
    impl CaptureProvider for Camera {
        fn load_capture(
            &self,
            key: capture::CaptureKey,
            priority: capture::Priority,
        ) -> capture::CaptureFuture<'_> {
            self.decodes.fetch_add(1, Ordering::Relaxed);
            self.backend.load_capture(key, priority)
        }
        fn load_preview(&self, key: capture::CaptureKey) -> capture::PreviewFuture<'_> {
            self.previews.fetch_add(1, Ordering::Relaxed);
            let [_, _, w, h] = key.info().area;
            let rgb = image::RgbImage::from_pixel(w, h, image::Rgb([89; 3]));
            Box::pin(async move {
                Ok(Some(Arc::new(
                    capture::embedded_preview::Preview::from_srgb(rgb, 0),
                )))
            })
        }
    }
    let file = crate::raw_fixture::bayer_dng();
    let disk = tempfile::tempdir().unwrap();
    let (device, queue) = super::recipe_tests::gpu();
    let display = crate::editor::display::DisplayFixture::for_device(&device);
    let loader = capture_loading::CaptureLoader::new();
    let camera = Arc::new(Camera {
        backend: loader.provider(None),
        decodes: 0.into(),
        previews: 0.into(),
    });
    let visit = |recorded: Option<f64>, grade: bool| {
        let mut document = Document::default();
        document.project.input = crate::processing::InputSettings::Digital {};
        let mut photo = crate::project::Photo::from_capture(file.path().into());
        let crate::project::Source::Capture(capture) = &mut photo.source else {
            panic!("expected a single-capture fixture");
        };
        capture.starting_ev = recorded;
        let id = document.register(photo).unwrap();
        let thumbnails = ThumbnailImages::with_provider(
            &device,
            &queue,
            &display,
            Some(disk::DiskCache::at(disk.path().into())),
            camera.clone(),
        );
        let render = |key| {
            let job = super::tests::service_job(key, file.path().into(), true);
            let outcome = super::tests::run_service_request(&thumbnails, job).unwrap();
            outcome.image.unwrap().unwrap();
            outcome.key
        };
        let mut key = super::tests::key(&document, id);
        assert!(key.source.store_key().is_none());
        key.version = Version::Camera;
        render(key);
        assert_eq!(
            document.exposure_slot(id).get().cloned(),
            recorded.map(ReferenceExposure::Recorded)
        );
        grade.then(|| {
            let request = super::tests::key(&document, id);
            let graded = render(request.clone());
            let reference = graded
                .version
                .recipe()
                .unwrap()
                .neutral
                .starting_exposure()
                .cloned()
                .unwrap();
            assert_eq!(document.exposure_slot(id).get(), Some(&reference));
            // A second consumer may have captured its recipe before the first finished.
            let repeated = render(request);
            assert_eq!(
                repeated
                    .version
                    .recipe()
                    .unwrap()
                    .neutral
                    .starting_exposure(),
                Some(&reference)
            );
            reference
        })
    };
    visit(None, false);
    assert_eq!(camera.decodes.load(Ordering::Relaxed), 1);
    assert_eq!(camera.previews.load(Ordering::Relaxed), 0);
    assert_eq!(
        visit(Some(1.75), true),
        Some(ReferenceExposure::Recorded(1.75))
    );
    assert_eq!(camera.decodes.load(Ordering::Relaxed), 1);
    assert_eq!(camera.previews.load(Ordering::Relaxed), 0);
    for registrations in 1..=2 {
        assert!(matches!(
            visit(None, true),
            Some(ReferenceExposure::Matched(_))
        ));
        assert_eq!(camera.decodes.load(Ordering::Relaxed), 1 + registrations);
        assert_eq!(camera.previews.load(Ordering::Relaxed), registrations);
    }
    loader.close();
}

#[test]
fn cold_positive_captures_resolved_starting_exposure_before_authoring_its_graph() {
    let file = crate::raw_fixture::bayer_dng();
    let mut document = Document::default();
    document.project.input = crate::processing::InputSettings::Digital {};
    document.import(&[file.path().to_owned()]).unwrap();
    let id = document.project.photos[0].id;
    let as_shot = document.known_info(id).unwrap().transforms.as_shot.unwrap();
    let (device, queue) = super::recipe_tests::gpu();
    let loader = capture_loading::CaptureLoader::new();
    let thumbnails = ThumbnailImages::with_loader(
        device.clone(),
        queue.clone(),
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
        loader.clone(),
    );
    let render = |ev: f64| {
        let mut job = super::tests::service_job(
            super::tests::key(&document, id),
            file.path().to_owned(),
            true,
        );
        assert!(
            job.key
                .version
                .recipe()
                .unwrap()
                .neutral
                .starting_exposure()
                .is_none()
        );
        let reference = crate::exposure_reference::ReferenceExposure::Matched(
            crate::exposure_reference::StartingExposure {
                ev,
                samples: 1024,
                spread: 0.,
            },
        );
        Arc::make_mut(&mut job.key.source.facts)
            .reference
            .set(reference.clone())
            .unwrap();
        let outcome = super::tests::run_service_request(&thumbnails, job)
            .expect("completed thumbnail service");
        let product = outcome.image.unwrap().unwrap();
        let view = product.positive().unwrap();
        let recipe = outcome
            .key
            .version
            .recipe()
            .expect("captured photographic recipe");
        assert_eq!(recipe.neutral.starting_exposure(), Some(&reference));
        assert_eq!(
            recipe.neutral.processing_transform().unwrap().1.matrix(),
            as_shot * ev.exp2(),
        );
        (
            crate::preview_readback::image_pixels(&device, &queue, &view.texture),
            view.camera.clone(),
        )
    };
    let (full, previous) = render(0.);
    // Matching camera pixels do not make the first registration's exposure authoritative.
    let (reduced, reused) = render(-1.);
    assert!(Arc::ptr_eq(&previous, &reused));
    assert_eq!(full.len(), reduced.len());
    assert!(full.iter().zip(&reduced).any(|(a, b)| a[0] - b[0] > 0.001));
    loader.close();
}

#[test]
fn retained_negative_pixels_do_not_skip_the_first_digital_exposure_binding() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
    let mut document = Document::default();
    document.project.set_dmin(Some([0.8; 3]));
    document.import(&[file.path().to_owned()]).unwrap();
    let id = document.project.photos[0].id;
    let (device, queue) = super::recipe_tests::gpu();
    let loader = capture_loading::CaptureLoader::new();
    let thumbnails = ThumbnailImages::with_loader(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
        loader.clone(),
    );
    let job = |document: &Document| {
        super::tests::service_job(
            super::tests::key(document, id),
            file.path().to_owned(),
            true,
        )
    };
    let negative = job(&document);
    let native_key = negative.key.source.store_key().unwrap();
    let outcome = super::tests::run_service_request(&thumbnails, negative).unwrap();
    assert!(
        outcome
            .key
            .version
            .recipe()
            .unwrap()
            .neutral
            .starting_exposure()
            .is_none()
    );
    let previous = outcome.image.unwrap().unwrap();

    document.project.input = crate::processing::InputSettings::Digital {};
    let digital = job(&document);
    assert_eq!(native_key, digital.key.source.store_key().unwrap());
    assert!(
        digital
            .key
            .version
            .recipe()
            .unwrap()
            .neutral
            .starting_exposure()
            .is_none()
    );
    let outcome = super::tests::run_service_request(&thumbnails, digital).unwrap();
    assert!(Arc::ptr_eq(
        &previous.positive().unwrap().camera,
        &outcome.image.unwrap().unwrap().positive().unwrap().camera
    ));
    let recipe = outcome.key.version.recipe().unwrap();
    assert!(!recipe.neutral.input().is_negative());
    assert!(recipe.neutral.starting_exposure().is_some());
    loader.close();
}

#[test]
fn retiring_the_document_releases_retention_while_its_physical_thumbnail_job_finishes() {
    let file = crate::raw_fixture::bayer_dng();
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    let editing = editing::session::Editing::new(document).unwrap();
    let document = editing.accepted();
    let id = document.project.photos[0].id;
    let scan = LoadedCapture::open(file.path()).unwrap();
    let proxy = Arc::new(crate::editor::tests::camera_proxy(&scan));
    let pixels = Arc::downgrade(&proxy);
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let loader = capture_loading::CaptureLoader::new();
    let mut thumbnails = ThumbnailImages::with_loader(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
        loader.clone(),
    );
    let cache = Arc::downgrade(&thumbnails.captures);
    thumbnails.seed(
        document.capture_key(id).unwrap().info(),
        document.file_key(file.path()),
        proxy,
    );
    let (entered, starts) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let resume = Mutex::new(resume);
    let (done, finishes) = mpsc::channel();
    let Services::Production(worker) = thumbnails.processed.services.as_mut().unwrap() else {
        unreachable!()
    };
    Arc::get_mut(worker).unwrap().observe = Some(Arc::new(move |_, beginning| {
        if beginning {
            entered.send(()).unwrap();
            resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        } else {
            done.send(()).unwrap();
        }
    }));
    let thumbnails = Thumbnails::new(editing.reader(), thumbnails);
    let owner = Rc::downgrade(&thumbnails);
    with_application((), |app| {
        thumbnails.request(
            super::tests::key(&document, id),
            true,
            capture_loading::Priority::Visible,
            &app.access().executor(),
            &DisplayTarget::default(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while starts.try_recv().is_err() {
            app.pump();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let next = editing::session::Editing::new(Document::default()).unwrap();
        let replacement = thumbnails.for_document(
            next.reader(),
            Arc::new(crate::capture::PixelCache::new(0)),
            None,
        );
        drop(thumbnails);
        drop(editing);
        assert!(owner.upgrade().is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        while cache.upgrade().is_some() {
            app.pump();
            assert!(
                Instant::now() < deadline,
                "physical thumbnail retained the document cache"
            );
            std::thread::yield_now();
        }
        assert!(
            pixels.upgrade().is_none(),
            "the running GPU call no longer needs CPU pixels"
        );
        release.send(()).unwrap();
        finishes.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(pixels.upgrade().is_none());
        app.pump();
        assert!(next.accepted().project.photos.is_empty());
        assert!(
            replacement
                .images
                .borrow()
                .processed
                .cache
                .entries
                .is_empty()
        );
    });
    loader.close();
}

#[test]
fn ready_thumbnail_processing_is_serial_and_visible_work_precedes_queued_eager_work() {
    let files: Vec<_> = (0..3).map(|_| crate::raw_fixture::bayer_dng()).collect();
    let mut document = Document::default();
    document
        .import(
            &files
                .iter()
                .map(|file| file.path().to_owned())
                .collect::<Vec<_>>(),
        )
        .unwrap();
    let scope: super::super::document_scope::DocumentScope = document.into();
    let document = scope.accepted();
    let ids = document.project.photo_ids().collect::<Vec<_>>();
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let loader = capture_loading::CaptureLoader::new();
    let mut thumbnails = ThumbnailImages::with_loader(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
        loader.clone(),
    );
    thumbnails = thumbnails.with_captures(scope.cache.clone());
    thumbnails.captures.set_budget(64 << 20);
    for id in &ids {
        let path = document.capture_path(*id).unwrap();
        let scan = LoadedCapture::open(&path).unwrap();
        thumbnails.seed(
            document.capture_key(*id).unwrap().info(),
            document.file_key(&path),
            Arc::new(crate::editor::tests::camera_proxy(&scan)),
        );
    }
    let first = ids[0];
    let (entered, starts) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let resume = Mutex::new(resume);
    let active = Arc::new(AtomicUsize::new(0));
    let observed = active.clone();
    let worker = match thumbnails.processed.services.as_mut().unwrap() {
        Services::Production(worker) => worker,
        _ => unreachable!(),
    };
    Arc::get_mut(worker).unwrap().observe = Some(Arc::new(move |id, beginning| {
        if beginning {
            assert_eq!(
                observed.fetch_add(1, Ordering::SeqCst),
                0,
                "thumbnail processing overlapped"
            );
            entered.send(id).unwrap();
            if id == first {
                resume
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }
        } else {
            assert_eq!(observed.fetch_sub(1, Ordering::SeqCst), 1);
        }
    }));
    let worker = worker.clone();
    let job = |id, priority| {
        let mut job = super::tests::service_job(
            super::tests::key(&document, id),
            document.capture_path(id).unwrap(),
            true,
        );
        job.priority = priority;
        job
    };
    with_application(Vec::new(), |app| {
        let _first = super::tests::start_service_request(
            &thumbnails,
            job(ids[0], capture_loading::Priority::Visible),
            &app.access(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            app.pump();
            if let Ok(id) = starts.try_recv() {
                assert_eq!(id, ids[0]);
                break;
            }
            assert!(
                Instant::now() < deadline,
                "first thumbnail never entered processing"
            );
            std::thread::yield_now();
        }
        let _eager = super::tests::start_service_request(
            &thumbnails,
            job(ids[1], capture_loading::Priority::Eager),
            &app.access(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.queued() != 1 {
            app.pump();
            assert!(
                Instant::now() < deadline,
                "eager control never reached the ready queue first"
            );
            std::thread::yield_now();
        }
        let _visible = super::tests::start_service_request(
            &thumbnails,
            job(ids[2], capture_loading::Priority::Visible),
            &app.access(),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while worker.queued() != 2 {
            app.pump();
            assert!(
                Instant::now() < deadline,
                "other acquisitions could not become ready beside processing"
            );
            std::thread::yield_now();
        }
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(15), |outcomes| outcomes.len() == 3);
        assert_eq!(starts.try_iter().collect::<Vec<_>>(), vec![ids[2], ids[1]]);
        app.read(|outcomes| {
            assert!(outcomes.iter().all(|outcome| matches!(
                outcome,
                Ok(Outcome {
                    image: Ok(Some(_)),
                    proper: true,
                    ..
                })
            )))
        });
    });
    assert_eq!(active.load(Ordering::SeqCst), 0);
    loader.close();
}
