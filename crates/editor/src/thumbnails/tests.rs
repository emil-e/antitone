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

    let lookup = PhotoFacts::new(facts.file.clone(), None);
    let native_key =
        pollster::block_on(acquisition.photos.capture_key(file.path(), &lookup)).unwrap();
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
