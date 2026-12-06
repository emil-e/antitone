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
fn cold_positive_captures_resolved_starting_exposure_before_authoring_its_graph() {
    let file = crate::raw_fixture::bayer_dng();
    let mut document = Document::default();
    document.project.input = crate::processing::InputSettings::Digital {};
    document.import(&[file.path().to_owned()]).unwrap();
    let id = document.project.sources[0].id;
    let source = document.project.source(id).unwrap().clone();
    let (device, queue) = super::recipe_tests::gpu();
    let loader = source_loading::SourceLoader::new();
    let thumbnails = Thumbnails::with_developments(
        device.clone(),
        queue.clone(),
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
        loader.clone(),
    );
    let render = |ev: f64, previous| {
        let mut job = super::tests::service_job(
            &thumbnails,
            super::tests::key(&document, id),
            file.path().to_owned(),
            source.clone(),
            true,
        );
        assert!(
            job.key
                .recipe
                .as_ref()
                .unwrap()
                .as_ref()
                .unwrap()
                .neutral
                .reference
                .is_none()
        );
        let reference = crate::exposure_reference::ReferenceExposure::Matched(
            crate::exposure_reference::StartingExposure {
                ev,
                samples: 1024,
                spread: 0.,
            },
        );
        job.physical
            .reference_exposure()
            .set(reference.clone())
            .unwrap();
        job.previous = previous;
        let product = super::tests::run_service_request(&thumbnails, job)
            .expect("completed thumbnail service")
            .image
            .unwrap()
            .unwrap();
        let view = product.positive().unwrap();
        let recipe = view
            .capture()
            .recipe()
            .expect("captured photographic recipe");
        assert_eq!(recipe.neutral.reference.as_ref(), Some(&reference));
        assert_eq!(
            recipe.neutral.processing_transform().unwrap().1,
            crate::raw::RawFile::open(&source.path)
                .unwrap()
                .metadata()
                .camera_to_ap1()
                .unwrap()
                * ev.exp2(),
        );
        (
            crate::preview_readback::image_pixels(&device, &queue, view.texture()),
            product,
        )
    };
    let (full, previous) = render(0., None);
    // Matching camera pixels do not make a different photo's starting exposure authoritative.
    let (reduced, _) = render(-1., Some((SourceId(id.0 + 1), previous)));
    assert_eq!(full.len(), reduced.len());
    assert!(full.iter().zip(&reduced).any(|(a, b)| a[0] - b[0] > 0.001));
    loader.close();
}

#[test]
fn retained_negative_pixels_do_not_skip_the_first_digital_exposure_binding() {
    use crate::source::DevelopmentWhiteBalance::AsShot;

    let file = crate::raw_fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [1, 1, 1]);
    let mut document = Document::default();
    document.project.set_dmin(Some([0.8; 3]));
    document.project.set_dmax(Some([0.02; 3]));
    document.import(&[file.path().to_owned()]).unwrap();
    let id = document.project.sources[0].id;
    let source = document.project.source(id).unwrap().clone();
    let (device, queue) = super::recipe_tests::gpu();
    let loader = source_loading::SourceLoader::new();
    let thumbnails = Thumbnails::with_developments(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
        loader.clone(),
    );
    let job = |document: &Document| {
        super::tests::service_job(
            &thumbnails,
            super::tests::key(document, id),
            file.path().to_owned(),
            source.clone(),
            true,
        )
    };
    let negative = job(&document);
    let native_key = negative.key.source.store_key().unwrap();
    let previous = super::tests::run_service_request(&thumbnails, negative)
        .unwrap()
        .image
        .unwrap()
        .unwrap();
    assert!(
        previous
            .positive()
            .unwrap()
            .capture()
            .recipe()
            .unwrap()
            .neutral
            .starting_exposure()
            .is_none()
    );

    document.project.input = crate::processing::InputSettings::Digital {};
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    document.record_development(
        id,
        crate::source::Development::from_developed(&scan, AsShot).unwrap(),
    );
    let mut digital = job(&document);
    assert_eq!(native_key, digital.key.source.store_key().unwrap());
    assert!(
        digital
            .key
            .recipe
            .as_ref()
            .unwrap()
            .as_ref()
            .unwrap()
            .neutral
            .starting_exposure()
            .is_none()
    );
    digital.previous = Some((id, previous));
    let rendered = super::tests::run_service_request(&thumbnails, digital)
        .unwrap()
        .image
        .unwrap()
        .unwrap();
    let recipe = rendered.positive().unwrap().capture().recipe().unwrap();
    assert!(!recipe.neutral.input.is_negative());
    assert!(recipe.neutral.starting_exposure().is_some());
    loader.close();
}

#[test]
fn retiring_the_document_releases_retention_while_its_physical_thumbnail_job_finishes() {
    let file = crate::raw_fixture::bayer_dng();
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    let document: super::super::document_scope::DocumentScope = document.into();
    let id = document.project.sources[0].id;
    let source = document.project.source(id).unwrap().clone();
    let scan = DevelopedSource::open(file.path(), document.project.acquisition_wb()).unwrap();
    let proxy = Arc::new(Proxy::from_source(&scan).unwrap());
    let pixels = Arc::downgrade(&proxy);
    let cache = Arc::downgrade(&document.cache);
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let loader = source_loading::SourceLoader::new();
    let mut thumbnails = Thumbnails::with_developments(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
        loader.clone(),
    );
    thumbnails = thumbnails.with_sources(document.cache.clone());
    thumbnails.seed(
        document.source_key(source.id).unwrap().development(),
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
    let mut editor = Editor::state();
    editor.document = document;
    editor.document.thumbnails = thumbnails.with_sources(editor.document.cache.clone());
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.request_thumbnail(
                super::tests::key(&editor.document, id),
                true,
                source_loading::Priority::Visible,
                cx,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while starts.try_recv().is_err() {
            app.pump();
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        app.update(|editor| editor.document = Document::default().into());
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
            pixels.upgrade().is_some(),
            "the running call still owns its needed pixels"
        );
        release.send(()).unwrap();
        finishes.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(pixels.upgrade().is_none());
        app.pump();
        app.read(|editor| {
            assert!(
                editor.document.state.project.sources.is_empty()
                    && editor
                        .document
                        .thumbnails
                        .processed
                        .cache
                        .entries
                        .is_empty()
            )
        });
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
    let document: super::super::document_scope::DocumentScope = document.into();
    let ids = document.project.source_ids().collect::<Vec<_>>();
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let loader = source_loading::SourceLoader::new();
    let mut thumbnails = Thumbnails::with_developments(
        device.clone(),
        queue,
        Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        None,
        loader.clone(),
    );
    thumbnails = thumbnails.with_sources(document.cache.clone());
    thumbnails.sources.set_budget(64 << 20);
    for id in &ids {
        let path = document.source_path(*id).unwrap();
        let scan = DevelopedSource::open(&path, document.project.acquisition_wb()).unwrap();
        thumbnails.seed(
            document.source_key(*id).unwrap().development(),
            document.file_key(&path),
            Arc::new(Proxy::from_source(&scan).unwrap()),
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
            &thumbnails,
            super::tests::key(&document, id),
            document.source_path(id).unwrap(),
            document.project.source(id).unwrap().clone(),
            true,
        );
        job.priority = priority;
        job
    };
    with_application(Vec::new(), |app| {
        let _first = super::tests::start_service_request(
            &thumbnails,
            job(ids[0], source_loading::Priority::Visible),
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
            job(ids[1], source_loading::Priority::Eager),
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
            job(ids[2], source_loading::Priority::Visible),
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
