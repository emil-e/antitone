use super::*;
use crate::scan::LoadedCapture;
use crate::{
    evaluation::{
        CachePolicy, Context, Image, ImageBacking, ImageFormat, ImageLayout, RetainedKey,
    },
    geometry::{Composition, FramePoint},
    gpu::submission::Queue,
    photographic::stages::look::Looks,
    processing::{Calibration, NegativeInput},
    project::{Photo, PhotoId, Project},
    rendering::OutputTarget,
    rendering::preview::PreviewRenderer,
};
use glam::DVec3;
use std::path::Path;

fn photo() -> (Arc<LoadedCapture>, Project, PhotoId, FrameRaster) {
    let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let raw = LoadedCapture::open(&path).unwrap();
    let mut project = Project {
        input: Calibration {
            dmin: DVec3::splat(0.75),
        }
        .into(),
        ..Default::default()
    };
    let id = project
        .add_photo(Photo {
            orientation: Some(Default::default()),
            adjustment_layers: None,
            ..Photo::from_capture(path)
        })
        .unwrap();
    let composition = Composition::new(raw.area(), Default::default(), Default::default()).unwrap();
    let frame = FrameRaster::new(
        composition,
        FramePoint([16., 16.]),
        FramePoint([112., 88.]),
        [32, 24],
    )
    .unwrap();
    (raw, project, id, frame)
}

fn request(
    context: &Context,
    queue: &Queue,
    raw: &Arc<LoadedCapture>,
    capture: &PhotographRequest,
    frame: FrameRaster,
    looks: &Arc<Looks>,
) -> ViewWork {
    let renderer = PreviewRenderer::new(context.clone(), queue.clone(), looks.clone());
    pollster::block_on(renderer.working_view(
        raw,
        capture,
        frame,
        OutputTarget::Srgb,
        frame.composition.size(),
    ))
    .unwrap()
}

fn output_identity(view: &DisplayFrame) -> RetainedKey {
    let (definition, _) = view.evaluated_image();
    definition
        .output(definition.domain().finite().unwrap())
        .unwrap()
        .identity()
        .unwrap()
        .clone()
}

fn ready_output(context: &Context, view: &DisplayFrame) -> Image<ImageLayout> {
    let (definition, pixels) = view.evaluated_image();
    let domain = definition.domain();
    let layout = ImageLayout {
        domain,
        region: domain.finite().unwrap(),
        format: ImageFormat::Rgba32Float,
        backing: ImageBacking::Buffer,
    };
    let image = context
        .materializations()
        .find_ready::<ImageLayout>(&output_identity(view), |stored| *stored == layout)
        .expect("a submitted frame publishes its exact raster");
    assert_eq!(image.as_buffer().unwrap(), pixels.buffer());
    image
}

#[test]
fn graded_views_include_native_repairs_and_denoise_but_ignore_rendering_edits() {
    use crate::{
        colour_treatments::LutAsset,
        processing::FilmNoiseReduction,
        rendering::preview::GpuCaptureProxy,
        repair::{RepairMask, RepairOrigin},
    };

    let (device, queue) = crate::gpu::test_device();
    let looks = Arc::new(Looks::new(&device));
    let renderer = PreviewRenderer::new(
        Context::new(&device, Default::default()),
        queue.clone(),
        looks.clone(),
    );
    let (raw, mut project, id, frame) = photo();
    let samples = crate::photographic::camera::proxy(renderer.evaluation(), &queue, &raw).unwrap();
    let proxy = GpuCaptureProxy::fixture(&device, &queue, &samples, raw.info().area).unwrap();
    let images = |request: &PhotographRequest, endpoint| {
        [
            pollster::block_on(renderer.working_image(&raw, request, frame, endpoint)).unwrap(),
            pollster::block_on(renderer.proxy_image(&proxy, request, frame, endpoint)).unwrap(),
        ]
    };
    let graded = PreviewEndpoint::Graded;
    let display = PreviewEndpoint::Display(OutputTarget::Srgb);
    let request = |project: &Project| {
        PhotographRequest::Recipe(Arc::new(
            project.image_recipe_for_capture(id, &raw, None).unwrap(),
        ))
    };
    let original = request(&project);
    project
        .photo_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([90, 30], [2, 2], vec![true; 4]).unwrap(),
            RepairOrigin::Manual,
            [-56, 0],
        )
        .unwrap();
    let repaired = request(&project);
    let mut recipe = (**repaired.recipe().unwrap()).clone();
    recipe.denoise = Some(FilmNoiseReduction {
        luminance: 1.,
        ..Default::default()
    });
    let clean = PhotographRequest::Recipe(Arc::new(recipe.clone()));
    let [original_native, original_proxy] = images(&original, graded);
    let [repaired_native, repaired_proxy] = images(&repaired, graded);
    let [native, provisional] = images(&clean, graded);
    assert!(!original_native.same_definition(&repaired_native));
    assert!(!repaired_native.same_definition(&native));
    assert!(original_proxy.same_definition(&repaired_proxy));
    assert!(original_proxy.same_definition(&provisional));

    let target = renderer.targets().unwrap().get(OutputTarget::Srgb);
    for (scene, rendered) in [native.clone(), provisional.clone()]
        .into_iter()
        .zip(images(&clean, display))
    {
        assert!(target.apply(scene).unwrap().same_definition(&rendered));
    }

    recipe.grain.enabled = true;
    recipe.grain_seed += 1;
    recipe.halation.enabled = true;
    recipe.treatments.lut = Some(Arc::new(
        LutAsset::import_cube(
            &format!("LUT_3D_SIZE 2\n{}", "0.37 0.63 0.42\n".repeat(8)),
            "constant colour",
        )
        .unwrap(),
    ));
    let rendered = PhotographRequest::Recipe(Arc::new(recipe.clone()));
    let unchanged = |capture| {
        let [a, b] = images(capture, graded);
        assert!(native.same_definition(&a));
        assert!(provisional.same_definition(&b));
    };
    unchanged(&rendered);
    assert_eq!(looks.uploads(), 0);
    for (plain, processed) in images(&clean, display)
        .into_iter()
        .zip(images(&rendered, display))
    {
        assert!(!plain.same_definition(&processed));
    }
    assert!(looks.uploads() > 0);

    // Inadmissible downstream effects must not prevent grading.
    recipe.halation.size = 0.;
    let invalid = PhotographRequest::Recipe(Arc::new(recipe.clone()));
    unchanged(&invalid);
    assert!(pollster::block_on(renderer.working_image(&raw, &invalid, frame, display)).is_err());
    assert!(pollster::block_on(renderer.proxy_image(&proxy, &invalid, frame, display)).is_err());

    recipe.baseline.exposure += 1.;
    let brighter = PhotographRequest::Recipe(Arc::new(recipe));
    let [a, b] = images(&brighter, graded);
    assert!(!native.same_definition(&a));
    assert!(!provisional.same_definition(&b));
}

#[test]
fn completed_repaired_and_plain_views_reuse_exact_budgeted_rasters() {
    use crate::repair::{RepairMask, RepairOrigin};

    let (device, queue) = crate::gpu::test_device();
    let looks = Arc::new(Looks::new(&device));
    let (raw, mut project, id, frame) = photo();
    for repaired in [false, true] {
        if repaired {
            project
                .photo_mut(id)
                .unwrap()
                .repairs
                .insert(
                    RepairMask::new([90, 30], [2, 2], vec![true; 4]).unwrap(),
                    RepairOrigin::Manual,
                    [-56, 0],
                )
                .unwrap();
        }
        let capture = PhotographRequest::Recipe(Arc::new(
            project.image_recipe_for_capture(id, &raw, None).unwrap(),
        ));
        let context = Context::new(
            &device,
            CachePolicy {
                generated_bytes: 32 << 20,
            },
        );
        let store = context.materializations();
        let make = || request(&context, &queue, &raw, &capture, frame, &looks);
        let mut first = make();
        assert!(first.as_mut().now_or_never().is_none());
        let images = pollster::block_on(first).unwrap();
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let first = {
            let fingerprints = [&images.detail, images.underlay.as_ref().unwrap()].map(|view| {
                let pixels = ready_output(&context, view);
                (
                    pixels.identity.clone(),
                    pixels.descriptor.clone(),
                    Arc::downgrade(&pixels.image),
                )
            });
            drop(images);
            fingerprints
        };
        for (key, layout, previous) in &first {
            let retained = store
                .find_ready::<ImageLayout>(key, |stored| stored == layout.as_ref())
                .unwrap();
            assert!(Arc::ptr_eq(&retained.image, &previous.upgrade().unwrap()));
        }

        let ready = make()
            .now_or_never()
            .expect("both exact rasters are already drawable")
            .unwrap();
        for (view, (_, _, previous)) in [&ready.detail, ready.underlay.as_ref().unwrap()]
            .into_iter()
            .zip(&first)
        {
            assert!(Arc::ptr_eq(
                &ready_output(&context, view).image,
                &previous.upgrade().unwrap()
            ));
        }
        context.set_retention_limit(0);
        assert_eq!(context.retained_bytes(), 0);
        assert!(first.iter().all(|(_, _, old)| old.upgrade().is_some()));
        drop(ready);
        assert!(first.iter().all(|(_, _, old)| old.upgrade().is_none()));
    }
}

#[test]
fn changed_gamma_and_inspection_keep_the_same_budgeted_native_input_but_distinct_outputs() {
    let (device, queue) = crate::gpu::test_device();
    let looks = Arc::new(Looks::new(&device));
    let (raw, mut project, id, frame) = photo();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 16 << 20,
        },
    );
    let store = context.materializations();
    let camera = crate::photographic::camera::camera_source(&raw).unwrap();
    let key = camera
        .ancestors()
        .find(|node| node.source().is_some())
        .unwrap()
        .identity()
        .unwrap();
    let first = PhotographRequest::Recipe(Arc::new(
        project.image_recipe_for_capture(id, &raw, None).unwrap(),
    ));
    let calibration = Calibration {
        dmin: DVec3::splat(0.75),
    };
    project.input = NegativeInput {
        characteristic: crate::processing::Characteristic {
            gamma: 0.72,
            ..Default::default()
        },
        ..calibration.into()
    }
    .into();
    let edited = PhotographRequest::Recipe(Arc::new(
        project.image_recipe_for_capture(id, &raw, None).unwrap(),
    ));
    let inspection = PhotographRequest::inspection(
        crate::photographic::parameters::ProcessingParameters::source(),
    )
    .unwrap();
    let mut before: Option<(ImageLayout, std::sync::Weak<crate::evaluation::ImageValue>)> = None;
    let mut products = Vec::new();
    for capture in [first, edited, inspection] {
        let work = request(&context, &queue, &raw, &capture, frame, &looks);
        let images = pollster::block_on(work).unwrap();
        assert_eq!(
            crate::photographic::stages::interpretation::has_filtered_inspection(
                images.detail.evaluated_image().0
            ),
            capture.is_inspection()
        );
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let acquired = store
            .find_ready::<ImageLayout>(key, |layout| {
                before.as_ref().map_or_else(
                    || layout.backing != ImageBacking::Host,
                    |(previous, _)| layout == previous,
                )
            })
            .expect("the view must make acquired native cells available");
        let raster = Arc::downgrade(&acquired.image);
        if let Some((_, original)) = &before {
            assert!(original.ptr_eq(&raster));
        } else {
            before = Some((*acquired.descriptor, raster));
        }
        products.push(images.detail);
    }
    for pair in products.windows(2) {
        assert_ne!(output_identity(&pair[0]), output_identity(&pair[1]));
    }
    assert!(context.retained_bytes() > 0);
    context.set_retention_limit(0);
    assert_eq!(context.retained_bytes(), 0);
    assert!(
        products
            .iter()
            .all(|view| view.texture().size() == frame.output)
    );
}

#[test]
fn smaller_effect_support_draws_from_the_larger_acquired_neighbourhood() {
    use crate::photographic::graph::composition;

    let (device, queue) = crate::gpu::test_device();
    let (raw, project, id, mut frame) = photo();
    frame.output = [96, 72];
    let mut recipe = project.image_recipe_for_capture(id, &raw, None).unwrap();
    recipe.halation.enabled = true;
    let with_support = |size| {
        let mut recipe = recipe.clone();
        recipe.halation.size = size;
        let view = pollster::block_on(composition::photograph(
            &device.limits(),
            composition::Measurements::Original(
                recipe.neutral.source.original(&raw, None).unwrap(),
            ),
            None,
            &recipe,
            composition::Finish::View(frame),
            &crate::photographic::stages::look::Looks::new(&device),
            composition::Fidelity::AllowOmissions,
        ))
        .unwrap();
        // Camera reads can land in the same source tile even when the display-grid halo shrinks.
        let working = view
            .ancestors()
            .find(|value| {
                value.domain().bounds.is_none()
                    && value
                        .unary_input()
                        .is_some_and(|input| input.domain().bounds.is_some())
            })
            .expect("the canvas reconstructs a display grid that extends past the viewport");
        let reads = view
            .region_for(working, view.domain().finite().unwrap())
            .unwrap()
            .unwrap();
        (PhotographRequest::Recipe(Arc::new(recipe)), reads)
    };
    let (small, small_bounds) = with_support(0.02);
    let (large, large_bounds) = with_support(0.5);
    assert!(large_bounds.x < small_bounds.x && large_bounds.y < small_bounds.y);
    assert!(large_bounds.width > small_bounds.width && large_bounds.height > small_bounds.height);

    let looks = Arc::new(Looks::new(&device));
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 32 << 20,
        },
    );
    assert!(
        request(&context, &queue, &raw, &small, frame, &looks)
            .now_or_never()
            .is_none()
    );
    let wide = request(&context, &queue, &raw, &large, frame, &looks);
    let full_support = pollster::block_on(wide).unwrap();
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();

    let narrow = request(&context, &queue, &raw, &small, frame, &looks);
    let ready = narrow
        .now_or_never()
        .expect("smaller demand does not reacquire originals")
        .unwrap();
    assert!(ready.detail.matches_photograph(&small));
    assert_ne!(
        output_identity(&full_support.detail),
        output_identity(&ready.detail)
    );
}

#[test]
fn painted_snapshot_keeps_its_binding_when_a_new_mapping_is_bound() {
    use crate::{geometry::TextureMapping, rendering::preview::Presentation};

    let (device, queue) = crate::gpu::test_device();
    let (raw, project, id, frame) = photo();
    let capture = PhotographRequest::Recipe(Arc::new(
        project.image_recipe_for_capture(id, &raw, None).unwrap(),
    ));
    let looks = Arc::new(Looks::new(&device));
    let context = Context::new(&device, Default::default());
    let work = request(&context, &queue, &raw, &capture, frame, &looks);
    let view = pollster::block_on(work).unwrap().detail;
    let presentation = pollster::block_on(Presentation::new(&device)).unwrap();
    let initial = TextureMapping {
        origin: [0.125, 0.25],
        x_axis: [0.5, 0.],
        y_axis: [0., 0.5],
    };
    let draw = view.bind(&presentation, initial).unwrap();
    let physical_size = [80, 60];
    let painted = draw.snapshot(physical_size);
    let later = view.bind(&presentation, TextureMapping::IDENTITY).unwrap();
    assert_ne!(later.mapping(), draw.mapping());
    assert_eq!(painted.mapping(), initial);
    assert_eq!(painted.size(), physical_size);
    assert!(Arc::ptr_eq(painted.view(), &view));
    assert!(painted.view().capture() == &capture);
    assert_eq!(painted.view().frame(), frame);
    assert_eq!(painted.view().size(), frame.output);
}

#[test]
fn cancelled_view_keeps_sensor_samples_until_in_flight_submission_can_finish() {
    use std::{
        sync::{Mutex, mpsc},
        time::{Duration, Instant},
    };

    let (device, queue) = crate::gpu::test_device();
    let looks = Arc::new(Looks::new(&device));
    let (raw, project, id, frame) = photo();
    let native = Arc::downgrade(raw.raw());
    let capture = PhotographRequest::Recipe(Arc::new(
        project.image_recipe_for_capture(id, &raw, None).unwrap(),
    ));
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let work = request(&context, &queue, &raw, &capture, frame, &looks);

    let (submitted, observe) = futures_channel::oneshot::channel();
    let (release, resume) = mpsc::channel::<()>();
    let once = Mutex::new(Some((submitted, resume)));
    let _submissions_observation = queue.observe_submissions(move || {
        let gate = once.lock().unwrap().take();
        if let Some((submitted, gate)) = gate {
            submitted.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(15)).unwrap();
        }
    });
    pollster::block_on(futures_lite::future::or(
        async { observe.await.unwrap() },
        async {
            let _ = work.await;
            panic!("a blocked submission cannot finish");
        },
    ));
    drop(raw);
    assert!(
        native.upgrade().is_some(),
        "retirement cannot free an in-flight sensor capture"
    );
    release.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(15);
    while native.upgrade().is_some() {
        assert!(
            Instant::now() < deadline,
            "sensor capture did not retire after completion"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn a_busy_navigation_composite_holds_its_raster_until_completion() {
    let (device, queue) = crate::gpu::test_device();
    let (raw, project, id, initial) = photo();
    let capture = PhotographRequest::Recipe(Arc::new(
        project.image_recipe_for_capture(id, &raw, None).unwrap(),
    ));
    let looks = Arc::new(Looks::new(&device));
    let compositor =
        pollster::block_on(crate::rendering::preview::ViewCompositor::new(&device)).unwrap();
    let context = Context::new(&device, Default::default());
    let request = request(&context, &queue, &raw, &capture, initial, &looks);
    let ready = pollster::block_on(request).unwrap();
    let detail = ready.detail;
    let coarse = ready.underlay.unwrap();
    let pane = |offset: f64| FrameRaster {
        min: FramePoint([initial.min.0[0] + offset, initial.min.0[1]]),
        max: FramePoint([initial.max.0[0] + offset, initial.max.0[1]]),
        ..initial
    };
    let first = compositor
        .composite(detail.clone(), coarse.clone(), pane(10.), None)
        .unwrap();
    assert!(first.is_composite());
    let complete = first.simulate_submission();
    assert!(first.in_flight());
    let latest = pane(27.);
    let busy = compositor
        .composite(detail.clone(), coarse.clone(), latest, Some(&first))
        .unwrap();
    assert!(Arc::ptr_eq(&busy, &first));
    assert_eq!(busy.frame(), pane(10.));
    assert!(busy.frame().max.0[0] < latest.max.0[0]);

    complete();
    let refreshed = compositor
        .composite(detail, coarse, latest, Some(&first))
        .unwrap();
    assert!(!Arc::ptr_eq(&refreshed, &first));
    assert_eq!(refreshed.frame(), latest);
    assert!(refreshed.matches_photograph(&capture));
}

#[test]
fn downstream_grade_look_and_target_edits_use_ready_repaired_support() {
    use crate::rendering::preview::readback::image_pixels;
    use crate::{
        colour_treatments::LutAsset,
        repair::{RepairMask, RepairOrigin},
    };

    let (device, queue) = crate::gpu::test_device();
    let looks = Arc::new(Looks::new(&device));
    let (raw, mut project, id, frame) = photo();
    project
        .photo_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([90, 30], [2, 2], vec![true; 4]).unwrap(),
            RepairOrigin::Manual,
            [-56, 0],
        )
        .unwrap();
    let original = project.image_recipe_for_capture(id, &raw, None).unwrap();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 32 << 20,
        },
    );
    let store = context.materializations();
    let initial = PhotographRequest::Recipe(Arc::new(original.clone()));
    let first = request(&context, &queue, &raw, &initial, frame, &looks);
    let first_view = pollster::block_on(first).unwrap().detail;
    let original_pixels = image_pixels(&device, &queue, first_view.texture());

    let source = crate::photographic::camera::camera_source(&raw).unwrap();
    let native_key = source
        .ancestors()
        .find(|node| node.source().is_some())
        .unwrap()
        .identity()
        .unwrap();
    let native = store
        .find_ready::<ImageLayout>(native_key, |layout| layout.backing != ImageBacking::Host)
        .expect("the initial view acquires native cells");
    let original_native = Arc::downgrade(&native.image);
    let native_layout = *native.descriptor;
    drop(native);
    let lut = Arc::new(
        LutAsset::import_cube(
            &format!("LUT_3D_SIZE 2\n{}", "0.37 0.63 0.42\n".repeat(8)),
            "constant colour",
        )
        .unwrap(),
    );
    project.input.film_baseline_mut().unwrap().exposure = 0.5;
    let graded = project.image_recipe_for_capture(id, &raw, None).unwrap();
    project.rendering.lut = Some(lut);
    let looked = project.image_recipe_for_capture(id, &raw, None).unwrap();
    for (recipe, target) in [
        (graded, OutputTarget::Srgb),
        (looked.clone(), OutputTarget::Srgb),
        (looked, OutputTarget::DisplayP3),
    ] {
        assert_eq!(recipe.repairs, original.repairs);
        let renderer = PreviewRenderer::new(context.clone(), queue.clone(), looks.clone());
        let draw = async |capture: &PhotographRequest| {
            renderer
                .working_view(&raw, capture, frame, target, frame.composition.size())
                .await?
                .await
        };
        // A new look or target can require a new shader. Prime it with a
        // different exposure so the first-poll draw needs fresh pixels.
        let mut warmup = recipe.clone();
        warmup.baseline.exposure += 0.125;
        pollster::block_on(draw(&PhotographRequest::Recipe(Arc::new(warmup)))).unwrap();
        let capture = PhotographRequest::Recipe(Arc::new(recipe));
        let ready = draw(&capture)
            .now_or_never()
            .expect("warm downstream draw deferred")
            .unwrap();
        assert!(ready.underlay.is_some());
        let view = ready.detail;
        assert!(view.matches_photograph(&capture));
        assert_eq!(view.target(), target);
        assert!(view.matches_camera(&raw));
        assert_ne!(
            image_pixels(&device, &queue, view.texture()),
            original_pixels
        );
        let native = store
            .find_ready::<ImageLayout>(native_key, |layout| *layout == native_layout)
            .expect("a downstream edit preserves the acquired native cells");
        assert!(original_native.ptr_eq(&Arc::downgrade(&native.image)));
    }
    assert_eq!(
        image_pixels(&device, &queue, first_view.texture()),
        original_pixels
    );
}

#[test]
fn deferred_proxy_produces_the_bound_capture_without_an_egui_painter() {
    use crate::{
        photographic::graph::authoring::with_suffix,
        processing::InputSettings,
        rendering::preview::{GpuCaptureProxy, PreviewRenderer, readback::image_pixels},
    };

    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let renderer = PreviewRenderer::new(context, queue.clone(), Arc::new(Looks::new(&device)));
    let file = crate::dng_fixture::Fixture {
        side: 768,
        ..Default::default()
    }
    .write();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    let id = project
        .add_photo(Photo {
            orientation: Some(Default::default()),
            adjustment_layers: None,
            ..Photo::from_capture(file.path().into())
        })
        .unwrap();
    project.rendering.grain.enabled = true;
    project.rendering.grain.amount = 0.;
    project.rendering.halation.enabled = true;
    let reference =
        crate::photo_acquisition::digital_reference(&scan, renderer.evaluation(), &queue);
    let recipe = Arc::new(
        project
            .image_recipe_for_capture(id, &scan, Some(reference))
            .unwrap(),
    );
    let proxy = GpuCaptureProxy::fixture(
        &device,
        &queue,
        &crate::photographic::camera::proxy(renderer.evaluation(), &queue, &scan).unwrap(),
        scan.info().area,
    )
    .unwrap();
    let full = FrameRaster::full(recipe.composition).unwrap();
    let capture = PhotographRequest::Recipe(recipe);
    let target = OutputTarget::Srgb;
    // Exercise both a multi-unit output and a view with room for a 2× finer grid.
    // The latter can fit in one unit, depending on the camera proxy resolution.
    for (output, force_worker) in [([320; 2], true), (proxy.size().map(|edge| edge / 2), false)] {
        let frame = FrameRaster { output, ..full };
        let mut request = Box::pin(renderer.request_frame(&proxy, frame, capture.clone(), target));
        if force_worker {
            let first = with_suffix(
                |image| {
                    let domain = image.domain();
                    if domain.bounds.is_some_and(|bounds| bounds.width > 256) {
                        crate::reconstruction::reconstruct_tiled(image, domain)
                    } else {
                        Ok(image)
                    }
                },
                || futures_util::FutureExt::now_or_never(request.as_mut()),
            );
            assert!(first.is_none(), "must exercise worker production");
        }
        let view = pollster::block_on(request).unwrap();
        assert!(view.matches_photograph(&capture));
        assert_eq!(view.frame(), frame);
        assert_eq!(view.target(), target);
        let definition = view.evaluated_image().0;
        let on_view_grid = crate::evaluation::Grid {
            coverage: 8,
            ..frame.into()
        };
        assert!(
            definition
                .ancestors()
                .any(|node| node.domain().bounds.is_none())
        );
        assert!(
            definition
                .ancestors()
                .filter(|node| node.domain().bounds.is_none())
                .all(|node| node.domain().grid == on_view_grid),
            "there must be no finer working grid even when the proxy could supply one"
        );
        let pixels = image_pixels(&device, &queue, view.texture());
        assert_eq!(pixels.len(), (frame.output[0] * frame.output[1]) as usize);
        assert!(
            pixels
                .iter()
                .all(|pixel| pixel.iter().all(|sample| sample.is_finite()) && pixel[3] == 1.)
        );
        assert!(
            pixels
                .iter()
                .any(|pixel| pixel[..3].iter().any(|&component| component > 0.))
        );
    }
}
