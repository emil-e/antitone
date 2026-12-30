use super::{FrameRaster, OutputTarget, PhotographRequest, rendering};
use crate::photographic::{camera, parameters::ProcessingParameters};
use crate::processing::InputSettings;
use crate::project::{Project, Source, SourceId};
use crate::rendering::preview::{GpuSourceProxy, PreviewRenderer, readback::image_pixels};
use crate::scan::{CapturedSource, SourceProxy};
use futures_util::FutureExt;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn preview_paths_reject_a_different_file_with_the_same_camera_facts() {
    use crate::{Error, evaluation::Context, photographic::stages::look::Looks, source::FileKey};

    let original = crate::raw::fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let other = crate::raw::fixture::bayer_dng_with_rgb([4000, 10000, 20000]);
    let source = CapturedSource::open(original.path()).unwrap();
    let different = CapturedSource::open(other.path()).unwrap();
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
    let recipe = Arc::new(project.image_recipe_for_capture(id, &source, None).unwrap());
    assert_eq!(source.info(), different.info());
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

    let area = source.info().area;
    let upload = |samples: &SourceProxy| {
        GpuSourceProxy::fixture(&device, renderer.queue(), samples, area).unwrap()
    };
    let samples = camera::proxy(renderer.evaluation(), renderer.queue(), &source).unwrap();
    let card = renderer.resident_proxy(upload(&samples), target).unwrap();
    let inspection = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
    for request in [&capture, &inspection] {
        let root = pollster::block_on(card.capture_calculation(request)).unwrap();
        card.require_calculation(&root).unwrap();
    }

    let sampled = camera::proxy(renderer.evaluation(), renderer.queue(), &different).unwrap();
    let wrong = renderer.resident_proxy(upload(&sampled), target).unwrap();
    let result = pollster::block_on(wrong.capture_calculation(&capture));
    assert!(
        matches!(result, Err(Error::Raw(message)) if message.contains("different source file"))
    );

    let restored = SourceProxy::from_verified_cache(
        FileKey::new(other.path()),
        different.info(),
        sampled.encoded().to_vec(),
    )
    .unwrap();
    let result = pollster::block_on(renderer.thumbnail(upload(&restored), recipe, target));
    assert!(
        matches!(result, Err(Error::Raw(message)) if message.contains("different source file"))
    );
}

#[test]
fn captured_preview_submits_completes_and_reads_back_without_a_painter() {
    let (device, queue) = crate::gpu::test_device();
    let file = crate::raw::fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let raw = crate::scan::CapturedSource::open(file.path()).unwrap();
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
            let recipe = Arc::new(project.image_recipe_for_capture(id, &raw, None).unwrap());
            let frame = FrameRaster {
                output: [16, 12],
                ..FrameRaster::full(recipe.composition).unwrap()
            };
            let capture = PhotographRequest::Recipe(recipe);
            let request = pollster::block_on(rendering::Request::photograph(
                context.clone(),
                &raw,
                crate::photographic::graph::composition::preview::Preview {
                    limits: &device.limits(),
                    corrections: &Arc::new(
                        crate::photographic::stages::flat_field::resources::Cache::new(&device),
                    ),
                    looks: &looks,
                    target: targets.get(target),
                },
                &capture,
                target,
                frame,
                frame.output,
            ))
            .unwrap();
            let display = pollster::block_on(request.images(&queue))
                .unwrap()
                .into_iter()
                .next()
                .expect("a raw-source request must produce detail");
            assert!(display.matches_photograph(&capture));
            assert_eq!(display.spec.frame(), frame);
            assert_eq!(display.image.target(), target);

            let done = display.completion().wait();
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(10)),
                })
                .unwrap();
            assert!(
                done.now_or_never().is_some(),
                "completion is observable without drawing the frame"
            );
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
    let raw = CapturedSource::open(file.path()).unwrap();
    let samples = camera::proxy(renderer.evaluation(), renderer.queue(), &raw).unwrap();
    let area = raw.info().area;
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
    let centre = {
        let resident = renderer.resident_proxy(proxy.clone(), target).unwrap();
        let inspection = |parameters| {
            let prefix = resident.inspection(parameters, None).unwrap();
            resident.output(prefix, &Default::default()).unwrap()
        };
        let source = inspection(ProcessingParameters::source());
        let original =
            pollster::block_on(resident.request_calculation(&queue, source.clone())).unwrap();
        let camera = image_pixels(&device, &queue, &original);
        let centre = camera.len() / 2;
        assert!(camera[centre][1] > 0. && camera[centre][3] == 1.);

        let darker = inspection(ProcessingParameters::source_inspection(-1.).unwrap());
        assert!(resident.texture_for(&darker).is_none());
        let changed =
            pollster::block_on(resident.request_calculation(&queue, darker.clone())).unwrap();
        assert!(Arc::ptr_eq(
            &resident.texture_for(&darker).unwrap(),
            &changed
        ));
        assert!(Arc::ptr_eq(&resident.latest_texture().unwrap(), &changed));
        assert!(resident.texture_for(&source).is_none());
        let dimmed = image_pixels(&device, &queue, &changed)[centre];
        assert!(dimmed[1] > 0. && dimmed[1] < camera[centre][1] && dimmed[3] == 1.);
        assert_eq!(
            image_pixels(&device, &queue, &original),
            camera,
            "an earlier consumer must still see its original pixels"
        );
        let previous = Arc::downgrade(&original);
        drop(original);
        assert!(previous.upgrade().is_none());
        centre
    };

    let exposure = Some(crate::photo_acquisition::digital_reference(
        &raw,
        &evaluation,
        &queue,
    ));
    let recipe = Arc::new(
        project
            .image_recipe_for_capture(id, &raw, exposure.clone())
            .unwrap(),
    );
    recipe.neutral.require_source(&raw).unwrap();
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
            .image_recipe_for_capture(id, &raw, exposure.clone())
            .unwrap(),
    );
    recipe.neutral.require_source(&raw).unwrap();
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
            .image_recipe_for_capture(id, &raw, exposure)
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
