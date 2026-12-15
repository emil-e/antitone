use super::{worker::Worker, *};
use crate::{
    photographic::{parameters::ProcessingParameters, stages::look::Looks},
    preview_readback::image_pixels,
    processing::InputSettings,
};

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
    processed.services = Some(Services::Production(Worker::new(renderer, None)));

    let file = crate::raw_fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let mut project = crate::project::Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    let (source, raw) = crate::photo_acquisition::open_source(
        file.path(),
        crate::source::DevelopmentRequest::new(crate::source::DevelopmentWhiteBalance::AsShot),
    )
    .unwrap();
    assert!(raw.metadata().uses_sdk());
    let id = project.add_source(source.source).unwrap();
    let source = project.source(id).unwrap().clone();
    let locator = FileKey::new(file.path());
    let initialization = crate::photo_acquisition::Initialization::default();
    let development = initialization.development(
        &source,
        locator.path(),
        project.input.interpretation(),
        &Default::default(),
    );
    let reference = development.reference_slot();
    let source_key = SourceKey {
        id,
        file: locator,
        development: development.clone(),
    };
    let loader = source_loading::SourceLoader::new();
    let cache = Arc::new(source_loading::SourceCache::new(8 << 20));
    let provider = loader.provider(Some(cache.clone()));
    let target = OutputTarget::Srgb;

    let mut thumbnail = |version| {
        let key = ImageKey {
            source: source_key.clone(),
            target,
            version,
        };
        let (render, ticket) = processed
            .request(
                key,
                file.path().to_owned(),
                true,
                source_loading::Priority::Visible,
                Some(provider.clone()),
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
        thumbnail.product
    };

    let fresh = thumbnail(Version::Camera);
    assert!(
        reference.get().is_none(),
        "a Digital camera card must not meter"
    );
    let Product::Camera(camera) = fresh.as_ref() else {
        panic!("expected resident camera pixels")
    };
    let native_key = source_key
        .store_key()
        .expect("RAW was developed by the source loader");
    let proxy = cache
        .get_proxy(&native_key)
        .expect("source loader published camera samples");
    assert_eq!(camera.texture().size(), proxy.dimensions());
    let mut encoder = device.create_command_encoder(&Default::default());
    camera.encode(&device, &mut encoder, ProcessingParameters::source());
    queue.submit([encoder.finish()]);
    let inspected = image_pixels(&device, &queue, camera.texture());
    let center = inspected.len() / 2;
    assert!(inspected[center][1] > 0. && inspected[center][3] == 1.);

    let mut grade = |exposure| {
        let mut source = source.clone();
        source.adjustment_layers = Some(
            crate::project::AdjustmentLayers::with_global(
                crate::adjustment_layers::AdjustmentLayerSettings {
                    exposure,
                    ..Default::default()
                },
            )
            .unwrap(),
        );
        let recipe = Arc::new(
            project
                .image_recipe_with_reference(
                    &source,
                    development.binding().unwrap(),
                    None,
                    Some(development.orientation(&source).unwrap()),
                )
                .unwrap(),
        );
        let graded = thumbnail(Version::Graded(recipe));
        let Product::Graded(frame) = graded.as_ref() else {
            panic!("expected finished graded thumbnail")
        };
        let resolved = reference.get().expect("graded Digital meters the capture");
        assert_eq!(
            frame
                .capture()
                .recipe()
                .unwrap()
                .neutral
                .starting_exposure(),
            Some(resolved),
        );
        assert_eq!(frame.texture().size(), proxy.dimensions());
        assert!(!frame.in_flight());
        let pixels = image_pixels(&device, &queue, frame.texture());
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
