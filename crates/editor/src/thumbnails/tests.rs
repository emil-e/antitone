use super::{worker::Worker, *};
use crate::{
    capture::FileKey,
    photo_acquisition::PhotoFacts,
    photographic::{parameters::ProcessingParameters, stages::look::Looks},
    preview_readback::image_pixels,
    processing::InputSettings,
};
use futures_util::FutureExt;

#[test]
fn recursive_thumbnail_identity_includes_nested_inputs_before_and_after_inspection() {
    let raws = [
        crate::raw_fixture::bayer_dng(),
        crate::raw_fixture::bayer_dng(),
        crate::raw_fixture::bayer_dng(),
    ];
    let files = raws.each_ref().map(|raw| FileKey::new(raw.path()));
    let leaf = |i: usize| Inputs::Capture(files[i].clone());
    let source = |middle| ThumbnailSourceKey {
        id: crate::project::PhotoId(1),
        facts: Arc::new(PhotoFacts::from_files(
            Inputs::Rgb(Box::new([leaf(0), middle, leaf(2)])),
            None,
        )),
    };
    let original = source(Inputs::Rgb(Box::new([leaf(0), leaf(1), leaf(2)])));
    let repeated = source(Inputs::Rgb(Box::new([leaf(0), leaf(1), leaf(2)])));
    let changed = source(Inputs::Rgb(Box::new([leaf(0), leaf(2), leaf(1)])));
    assert_eq!(original, repeated);
    assert_ne!(
        original, changed,
        "a shared first file does not establish source identity"
    );
    let capture = ThumbnailSourceKey {
        id: original.id,
        facts: Arc::new(PhotoFacts::new(files[0].clone(), None)),
    };
    assert_ne!(original, capture);
    let loader = capture_loading::CaptureLoader::new();
    let photos = crate::photo_acquisition::Photos {
        captures: loader.provider(None),
    };
    for key in [&original, &repeated, &changed, &capture] {
        pollster::block_on(photos.source_key(raws[0].path(), &key.facts)).unwrap();
    }
    assert_eq!(original, repeated);
    assert!(original.same_pixels(&repeated));
    assert!(!original.same_pixels(&changed));
    assert!(!original.same_raster(&changed));
    assert!(!original.same_pixels(&capture));
    assert!(
        original.store_key().is_none(),
        "a composite cannot stand in for one capture's disk key"
    );
    loader.close();
}

#[test]
fn authored_rgb_source_produces_resident_and_graded_thumbnails_without_a_painter() {
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let renderer = PreviewRenderer::new(
        crate::evaluation::Context::new(&device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(&device)),
    );
    let worker = Worker::new(renderer);
    let raws = [
        crate::raw_fixture::bayer_dng_with_rgb([2048, 4096, 8192]),
        crate::raw_fixture::bayer_dng(),
        crate::raw_fixture::bayer_dng_with_rgb([8192, 4096, 2048]),
    ];
    let inputs = Inputs::Rgb(Box::new(
        raws.each_ref()
            .map(|raw| Inputs::Capture(FileKey::new(raw.path()))),
    ));
    let facts = Arc::new(PhotoFacts::from_files(inputs, None));
    let mut project = crate::project::Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    let mut photo = crate::project::Photo::from_capture(raws[0].path().into());
    photo.source = crate::project::Source::Rgb {
        inputs: Box::new(
            raws.each_ref()
                .map(|raw| crate::project::Source::capture(raw.path().into())),
        ),
    };
    let id = project.add_photo(photo).unwrap();
    let loader = capture_loading::CaptureLoader::new();
    let acquisition = Acquisition::new(
        loader.provider(None),
        Arc::new(capture_loading::PixelCache::new(0)),
        None,
    );
    let source = ThumbnailSourceKey {
        id,
        facts: facts.clone(),
    };
    let render = |version| {
        let job = Job {
            cancelled: Default::default(),
            ticket: Default::default(),
            key: ImageKey {
                source: source.clone(),
                target: OutputTarget::Srgb,
                version,
            },
            locator: raws[0].path().into(),
            render: true,
            priority: capture_loading::Priority::Visible,
        };
        let outcome = pollster::block_on(worker.clone().process(job, acquisition.clone())).unwrap();
        assert!(outcome.proper);
        outcome.image.unwrap().unwrap()
    };
    let resident = render(Version::Camera);
    let Product::Camera(camera) = resident.as_ref() else {
        panic!("expected resident source samples");
    };
    assert_eq!(facts.reference.get().unwrap().ev(), 0.);
    let recipe = project
        .image_recipe_from_source(
            project.photo(id).unwrap(),
            facts.uncorrected_source().unwrap(),
            facts.reference.get().cloned(),
            Some(Default::default()),
        )
        .unwrap();
    let graded = render(Version::Graded(Arc::new(recipe)));
    let Product::Graded(frame) = graded.as_ref() else {
        panic!("expected graded source thumbnail");
    };
    assert!(Arc::ptr_eq(camera.capture_proxy().unwrap(), &frame.camera));
    assert!(source.store_key().is_none());
    loader.close();
}

#[test]
fn authored_raw_produces_resident_and_graded_thumbnails_without_a_painter() {
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let renderer = PreviewRenderer::new(
        crate::evaluation::Context::new(&device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(&device)),
    );
    let mut processed = Processed::new(8 << 20);
    processed.gpu = Some(renderer.clone());
    processed.services = Some(Services::Production(Worker::new(renderer.clone())));

    let file = crate::raw_fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let mut project = crate::project::Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    let header = crate::raw::capture::inspect(file.path()).unwrap();
    assert!(matches!(
        header.colour,
        crate::raw::capture::Colour::Profile(_)
    ));
    let mut source = crate::project::Photo::from_capture(file.path().into());
    source.orientation = Some(
        crate::raw::photo_orientation_from_libraw_flip(header.capture_flip().unwrap()).unwrap(),
    );
    let id = project.add_photo(source).unwrap();
    let source = project.photo(id).unwrap().clone();
    let locator = FileKey::new(file.path());
    let facts = Arc::new(PhotoFacts::new(locator, None));
    let reference = &facts.reference;
    let capture_key = ThumbnailSourceKey {
        id,
        facts: facts.clone(),
    };
    let loader = capture_loading::CaptureLoader::new();
    let cache = Arc::new(capture_loading::PixelCache::new(8 << 20));
    let acquisition = Acquisition::new(loader.provider(None), cache.clone(), None);
    let target = OutputTarget::Srgb;

    let lookup = PhotoFacts::new(facts.files().first().clone(), None);
    let inspected =
        pollster::block_on(acquisition.photos.source_key(file.path(), &lookup)).unwrap();
    let Inputs::Capture(native_key) = inspected.inputs() else {
        panic!("expected a single-capture fixture");
    };
    let native_key = native_key.clone();
    assert!(
        pollster::block_on(acquisition.proxies.samples().cached(&native_key))
            .unwrap()
            .is_none()
    );
    assert!(cache.get_proxy(&native_key).is_none());
    assert!(lookup.reference.get().is_none());
    assert_eq!(
        native_key.info(),
        &crate::capture::CaptureInfo::from(&header)
    );

    let mut thumbnail = |version| {
        let key = ImageKey {
            source: capture_key.clone(),
            target,
            version,
        };
        let (render, ticket) = processed
            .request(
                key,
                file.path().to_owned(),
                true,
                capture_loading::Priority::Visible,
                Some(acquisition.clone()),
            )
            .expect("uncached thumbnail request");
        assert!(processed.has_pending());
        let outcome = pollster::block_on(render).unwrap();
        assert!(outcome.proper);
        let published = outcome.key.clone();
        assert!(processed.complete(outcome, true, |_| true));
        drop(ticket);
        assert!(!processed.has_pending());
        let thumbnail = processed.image(&published).unwrap().unwrap();
        assert!(thumbnail.current);
        (published, thumbnail.product)
    };

    let (_, fresh) = thumbnail(Version::Camera);
    assert!(
        reference.get().is_none(),
        "a Digital camera card must not meter"
    );
    let Product::Camera(camera) = fresh.as_ref() else {
        panic!("expected resident camera pixels")
    };
    assert_eq!(capture_key.store_key().as_ref(), Some(&native_key));
    let proxy = cache
        .get_proxy(&native_key)
        .expect("source loader published camera samples");
    let resident = acquisition
        .proxies
        .samples()
        .cached(&native_key)
        .now_or_never()
        .expect("a memory hit must be drawable in the same pass")
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&resident, &proxy));
    let uploaded = acquisition
        .proxies
        .cached(&renderer, &native_key)
        .now_or_never()
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&uploaded, camera.capture_proxy().unwrap()));
    assert_eq!(uploaded.size(), proxy.dimensions());

    let other_cache = Arc::new(capture_loading::PixelCache::new(0));
    let other = Acquisition::new(loader.provider(None), other_cache.clone(), None);
    assert!(other_cache.get_proxy(&native_key).is_none());
    assert!(
        pollster::block_on(other.proxies.samples().cached(&native_key))
            .unwrap()
            .is_none()
    );
    assert!(
        other
            .proxies
            .cached(&renderer, &native_key)
            .now_or_never()
            .unwrap()
            .unwrap()
            .is_none()
    );
    other_cache
        .publish_proxy(native_key.clone(), resident)
        .unwrap();
    let independent = other
        .proxies
        .cached(&renderer, &native_key)
        .now_or_never()
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!uploaded.same_source(&independent));

    assert_eq!(camera.size(), proxy.dimensions());
    let prefix = camera
        .inspection(ProcessingParameters::source(), None)
        .unwrap();
    let root = camera.output(prefix, &Default::default()).unwrap();
    let texture = pollster::block_on(camera.request_calculation(&queue, root)).unwrap();
    let inspected = image_pixels(&device, &queue, &texture);
    let center = inspected.len() / 2;
    assert!(inspected[center][1] > 0. && inspected[center][3] == 1.);

    let mut grade = |exposure| {
        let mut source = source.clone();
        source.adjustment_layers = Some(
            crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
                exposure,
                ..Default::default()
            })
            .unwrap(),
        );
        let recipe = Arc::new(
            project
                .image_recipe_with_reference(
                    &source,
                    facts.binding().unwrap(),
                    None,
                    facts.initial_orientation(),
                )
                .unwrap(),
        );
        let (key, graded) = thumbnail(Version::Graded(recipe));
        let Product::Graded(frame) = graded.as_ref() else {
            panic!("expected finished graded thumbnail")
        };
        let resolved = reference.get().expect("graded Digital meters the capture");
        assert_eq!(
            key.version.recipe().unwrap().neutral.starting_exposure(),
            Some(resolved),
        );
        assert!(Arc::ptr_eq(&uploaded, &frame.camera));
        assert_eq!(frame.texture.size(), proxy.dimensions());
        let pixels = image_pixels(&device, &queue, &frame.texture);
        assert!(
            pixels
                .iter()
                .all(|pixel| pixel.iter().all(|v| v.is_finite()))
        );
        assert_eq!(pixels[center][3], 1.);
        pixels[center][1]
    };
    let baseline = grade(0.);
    assert!(baseline > 0. && grade(1.) > baseline);
    assert!(Arc::ptr_eq(&cache.get_proxy(&native_key).unwrap(), &proxy));
    loader.close();
}
