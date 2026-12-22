use super::{DisplayFrame, FrameRaster, OutputTarget, PhotographRequest, rendering};
use crate::processing::InputSettings;
use crate::project::{Project, Source, SourceId};
use crate::rendering::preview::{GpuSourceProxy, PreviewRenderer, readback::image_pixels};
use crate::scan::{DevelopedSource, SourceProxy};
use crate::source::Development;
use std::sync::{Arc, atomic::Ordering, mpsc};
use std::time::Duration;

#[test]
fn preview_paths_reject_a_different_file_with_the_same_development() {
    use crate::{
        Error,
        evaluation::Context,
        photographic::{parameters::ProcessingParameters, stages::look::Looks},
        source::FileKey,
    };

    let original = crate::raw::fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let other = crate::raw::fixture::bayer_dng_with_rgb([4000, 10000, 20000]);
    let source = DevelopedSource::open_fixture(original.path(), None).unwrap();
    let different = DevelopedSource::open_fixture(other.path(), None).unwrap();
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    let id = project
        .add_source(Source {
            id: SourceId(0),
            path: original.path().into(),
            starting_ev: Some(0.),

            orientation: Some(Default::default()),
            crop: None,
            repairs: Default::default(),
            adjustment_layers: None,
        })
        .unwrap();
    let recipe = Arc::new(project.image_recipe_for_native(id, &source, None).unwrap());
    assert_eq!(
        Development::from_developed(&source, crate::source::DevelopmentWhiteBalance::AsShot)
            .unwrap(),
        Development::from_developed(&different, crate::source::DevelopmentWhiteBalance::AsShot)
            .unwrap()
    );
    let frame = FrameRaster::full(recipe.composition).unwrap();
    let capture = PhotographRequest::Recipe(recipe.clone());
    let (device, queue) = crate::gpu::test_device();
    let renderer = PreviewRenderer::new(
        Context::new(&device, Default::default()),
        queue,
        Arc::new(Looks::new(&device)),
    );
    let target = OutputTarget::Srgb;
    let result = pollster::block_on(renderer.working_view(
        &different,
        &capture,
        frame,
        target,
        frame.output,
    ));
    assert!(
        matches!(result, Err(Error::Raw(message)) if message.contains("different source file"))
    );

    let area = source.layout().unwrap().active_area;
    let upload = |samples: &SourceProxy| {
        GpuSourceProxy::fixture(&device, renderer.queue(), samples, area).unwrap()
    };
    let samples = SourceProxy::from_source(&source).unwrap();
    let card = renderer.resident_proxy(upload(&samples), target).unwrap();
    let inspection = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
    for request in [&capture, &inspection] {
        let root = pollster::block_on(card.capture_calculation(request)).unwrap();
        card.require_calculation(&root).unwrap();
    }

    let sampled = SourceProxy::from_source(&different).unwrap();
    let wrong = renderer.resident_proxy(upload(&sampled), target).unwrap();
    let result = pollster::block_on(wrong.capture_calculation(&capture));
    assert!(
        matches!(result, Err(Error::Raw(message)) if message.contains("different source file"))
    );

    let restored = SourceProxy::from_verified_cache(
        FileKey::new(other.path()),
        sampled.dimensions(),
        sampled.encoded().to_vec(),
        different.camera_to_ap1(),
    )
    .unwrap();
    let result = pollster::block_on(renderer.thumbnail(upload(&restored), recipe, target));
    assert!(
        matches!(result, Err(Error::Raw(message)) if message.contains("different source file"))
    );
}

#[test]
fn developed_preview_submits_completes_and_reads_back_without_a_painter() {
    let (device, queue) = crate::gpu::test_device();
    let file = crate::raw::fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let developed = crate::scan::DevelopedSource::open_fixture(file.path(), None).unwrap();
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    let id = project
        .add_source(Source {
            id: SourceId(0),
            path: file.path().into(),
            starting_ev: Some(0.),
            orientation: Some(Default::default()),
            crop: None,
            repairs: Default::default(),
            adjustment_layers: None,
        })
        .unwrap();

    let context = crate::evaluation::Context::new(&device, Default::default());
    let looks = crate::photographic::stages::look::Looks::new(&device);
    let targets = pollster::block_on(
        crate::photographic::stages::display_rendering::Targets::new(&device, &queue),
    )
    .unwrap();

    let target = OutputTarget::Srgb;

    let mut render =
        |exposure| {
            project.source_mut(id).unwrap().adjustment_layers = Some(
                crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
                    exposure,
                    ..Default::default()
                })
                .unwrap(),
            );
            let recipe = Arc::new(
                project
                    .image_recipe_for_native(id, &developed, None)
                    .unwrap(),
            );
            let frame = FrameRaster {
                output: [16, 12],
                ..FrameRaster::full(recipe.composition).unwrap()
            };
            let capture = PhotographRequest::Recipe(recipe);
            let request = pollster::block_on(rendering::Request::photograph(
                context.clone(),
                &developed,
                crate::photographic::graph::composition::preview::Preview {
                    limits: &device.limits(),
                    corrections: &Arc::new(
                        crate::photographic::stages::flat_field::resources::Cache::new(&device),
                    ),
                    looks: &looks,
                    target: targets.get(target),
                },
                &capture,
                frame,
                frame.output,
            ))
            .unwrap();
            let detail = pollster::block_on(request.images(&queue))
                .unwrap()
                .into_iter()
                .next()
                .expect("a developed-source request must produce detail");
            let display = DisplayFrame::from_image(&device, detail, capture, target).unwrap();
            assert_eq!(display.spec.frame(), frame);
            assert_eq!(display.image.target(), target);

            let (sent, received) = mpsc::channel();
            let complete = display.complete.clone();
            let wake = move || {
                let _ = sent.send(complete.load(Ordering::Acquire));
            };
            assert!(!display.complete.load(Ordering::Acquire));
            display.ensure_submitted(&device, &queue, &wake);
            display.ensure_submitted(&device, &queue, &wake);
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(10)),
                })
                .unwrap();
            assert!(
                received
                    .try_recv()
                    .expect("completion must notify after polling")
            );
            assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
            assert!(!display.in_flight());

            let pixels = image_pixels(&device, &queue, &display.image);
            assert_eq!(display.image.size(), frame.output);
            assert!(pixels.iter().all(|pixel| {
                pixel.iter().all(|channel| channel.is_finite()) && pixel[3] == 1.
            }));
            pixels[6 * 16 + 8][1]
        };
    let baseline = render(0.);
    let brighter = render(1.);
    assert!(
        baseline > 0. && brighter > baseline,
        "green: {baseline} → {brighter}"
    );
}

#[test]
fn sampled_preview_renders_cold_and_regrades_retained_samples_without_a_painter() {
    let (device, queue) = crate::gpu::test_device();
    let evaluation = crate::evaluation::Context::new(&device, Default::default());
    let looks = Arc::new(crate::photographic::stages::look::Looks::new(&device));
    let renderer = PreviewRenderer::new(evaluation.clone(), queue.clone(), looks.clone());
    let file = crate::raw::fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let developed = DevelopedSource::open_fixture(file.path(), None).unwrap();
    let samples = SourceProxy::from_source(&developed).unwrap();
    let area = developed.layout().unwrap().active_area;
    let upload = || GpuSourceProxy::fixture(&device, &queue, &samples, area).unwrap();
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project.rendering.grain.enabled = false;
    project.rendering.halation.enabled = false;
    let id = project
        .add_source(Source {
            id: SourceId(0),
            path: file.path().into(),
            starting_ev: None,
            orientation: Some(Default::default()),
            crop: None,
            repairs: Default::default(),
            adjustment_layers: None,
        })
        .unwrap();

    let target = OutputTarget::Srgb;
    let proxy = upload();
    let resident = renderer.resident_proxy(proxy.clone(), target).unwrap();
    let mut encoder = device.create_command_encoder(&Default::default());
    resident.encode(
        &device,
        &mut encoder,
        crate::photographic::parameters::ProcessingParameters::source(),
    );
    queue.submit([encoder.finish()]);
    let camera = image_pixels(&device, &queue, resident.texture());
    let centre = camera.len() / 2;
    assert!(camera[centre][1] > 0. && camera[centre][3] == 1.);

    let exposure = Some(crate::photo_acquisition::digital_reference(&developed));
    let recipe = Arc::new(
        project
            .image_recipe_for_native(id, &developed, exposure.clone())
            .unwrap(),
    );
    recipe.neutral.require_source(&developed).unwrap();
    let baseline = renderer
        .render_thumbnail(
            pollster::block_on(renderer.thumbnail(proxy.clone(), recipe, target)).unwrap(),
            &|| false,
        )
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&baseline.camera, &proxy));
    assert_eq!(baseline.texture.size(), samples.dimensions());
    drop(proxy);
    let before = image_pixels(&device, &queue, &baseline.texture);

    project.source_mut(id).unwrap().adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
            exposure: 1.,
            ..Default::default()
        })
        .unwrap(),
    );
    let recipe = Arc::new(
        project
            .image_recipe_for_native(id, &developed, exposure.clone())
            .unwrap(),
    );
    recipe.neutral.require_source(&developed).unwrap();
    evaluation.set_retention_limit(0);
    let changed = renderer
        .render_thumbnail(
            pollster::block_on(renderer.thumbnail(baseline.camera.clone(), recipe.clone(), target))
                .unwrap(),
            &|| false,
        )
        .unwrap()
        .unwrap();
    assert!(
        Arc::ptr_eq(&baseline.camera, &changed.camera),
        "regrading must reuse the camera upload"
    );
    drop(baseline);
    let after = image_pixels(&device, &queue, &changed.texture);

    let fresh = renderer
        .render_thumbnail(
            pollster::block_on(renderer.thumbnail(upload(), recipe.clone(), target)).unwrap(),
            &|| false,
        )
        .unwrap()
        .unwrap();
    assert!(!Arc::ptr_eq(&changed.camera, &fresh.camera));
    assert_eq!(after, image_pixels(&device, &queue, &fresh.texture));
    assert_eq!(changed.camera.raster(), fresh.camera.raster());
    assert!(before[centre][1] > 0. && after[centre][1] > before[centre][1]);
    assert_eq!(after[centre][3], 1.);

    use crate::colour_treatments::{Lut3D, LutAsset};
    let mut recipe = (*recipe).clone();
    recipe.treatments.lut = Some(Arc::new(LutAsset::new(
        "thumbnail".into(),
        Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4; 3]; 8]).unwrap()),
    )));
    let recipe = Arc::new(recipe);
    let intent = Arc::downgrade(&recipe);
    let calculate = || {
        pollster::block_on(renderer.thumbnail(changed.camera.clone(), recipe.clone(), target))
            .unwrap()
    };
    let first = renderer
        .render_thumbnail(calculate(), &|| false)
        .unwrap()
        .unwrap();
    let second = renderer
        .render_thumbnail(calculate(), &|| false)
        .unwrap()
        .unwrap();
    assert_eq!(looks.uploads(), 1);
    drop(recipe);
    assert!(intent.upgrade().is_none());
    renderer.set_look_retention(false);
    assert_eq!(
        looks.live_resources(),
        0,
        "finished cards must not pin graph resources"
    );
    let pixels = image_pixels(&device, &queue, &first.texture);
    assert_eq!(pixels, image_pixels(&device, &queue, &second.texture));
    assert_ne!(pixels, after);

    let (other_device, other_queue) = crate::gpu::test_device();
    let other = PreviewRenderer::new(
        crate::evaluation::Context::new(&other_device, Default::default()),
        other_queue,
        Arc::new(crate::photographic::stages::look::Looks::new(&other_device)),
    )
    .with_target_failure(crate::Error::Gpu("display unavailable".into()));
    let recipe = Arc::new(
        project
            .image_recipe_for_native(id, &developed, exposure)
            .unwrap(),
    );
    assert!(matches!(
        other.resident_proxy(first.camera.clone(), target),
        Err(crate::Error::InvalidParameter(
            "proxy belongs to a different GPU device"
        ))
    ));
    assert!(matches!(
        pollster::block_on(other.thumbnail(first.camera, recipe, target)),
        Err(crate::Error::InvalidParameter(
            "proxy belongs to a different GPU device"
        ))
    ));
}
