use super::*;
use crate::{
    evaluation::{
        CachePolicy, Context, Image, ImageBacking, ImageFormat, ImageLayout, RetainedKey,
    },
    geometry::{Composition, FramePoint},
    photographic::stages::look::Looks,
    processing::{Calibration, NegativeInput},
    project::{Project, Source, SourceId},
    rendering::OutputTarget,
    rendering::preview::PreviewRenderer,
};
use glam::DVec3;
use std::path::Path;

fn photo() -> (Arc<DevelopedSource>, Project, SourceId, FrameRaster) {
    let path = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let developed = DevelopedSource::open(&path, Some([1.; 4])).unwrap();
    let mut project = Project {
        input: Calibration {
            dmin: DVec3::splat(0.75),
            dmax: DVec3::splat(0.03),
        }
        .into(),
        ..Default::default()
    };
    let id = project
        .add_source(Source {
            id: SourceId(0),
            path,

            starting_ev: None,

            orientation: Some(Default::default()),
            crop: None,
            repairs: Default::default(),
            adjustment_layers: None,
        })
        .unwrap();
    let composition =
        Composition::new(developed.area(), Default::default(), Default::default()).unwrap();
    let frame = FrameRaster::new(
        composition,
        FramePoint([16., 16.]),
        FramePoint([112., 88.]),
        [32, 24],
    )
    .unwrap();
    (developed, project, id, frame)
}

fn request(
    context: &Context,
    queue: &Queue,
    kernels: &Arc<ViewKernels>,
    developed: &Arc<DevelopedSource>,
    capture: &PhotographRequest,
    frame: FrameRaster,
    display: (&Arc<Looks>, &drt::Target),
) -> ViewWork {
    let renderer = PreviewRenderer::new(context.clone(), queue.clone(), display.0.clone());
    ViewWork::new(
        &renderer,
        kernels.clone(),
        developed,
        capture,
        frame,
        display.1,
        None,
    )
    .unwrap()
}

fn produce(work: &ViewWork, queue: &Queue) -> ViewImages {
    let production = work.fill();
    pollster::block_on(async {
        production.produce(queue, || false).await.unwrap().unwrap();
        production.produce_underlay(queue, || false).await.unwrap();
    });
    work.ready().unwrap()
}

fn prepare(images: &ViewImages, device: &wgpu::Device, queue: &Queue) {
    for view in [&images.detail, images.underlay.as_ref().unwrap()] {
        view.display()
            .unwrap()
            .ensure_submitted(device, queue, &|| {});
    }
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}

fn output_identity(view: &PreparedView) -> RetainedKey {
    view.raster
        .definition
        .output(view.raster.region)
        .unwrap()
        .identity()
        .unwrap()
        .clone()
}

fn ready_output(view: &PreparedView) -> Image<ImageLayout> {
    let layout = ImageLayout {
        domain: view.raster.definition.domain(),
        region: view.raster.region,
        format: ImageFormat::Rgba32Float,
        backing: ImageBacking::Buffer,
    };
    let image = view
        .raster
        .context()
        .materializations()
        .find_ready::<ImageLayout>(&output_identity(view), |stored| *stored == layout)
        .expect("a completed production frame publishes its exact raster");
    assert_eq!(image.as_buffer().unwrap(), view.raster.pixels());
    image
}

#[test]
fn completed_repaired_and_plain_views_reuse_exact_budgeted_rasters() {
    use crate::dust_repair::{RepairMask, RepairOrigin};

    let (device, queue) = crate::gpu::test_device();
    let looks = Arc::new(Looks::new(&device));
    let targets = pollster::block_on(drt::Targets::new(&device, &queue)).unwrap();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let display = (&looks, targets.get(OutputTarget::Srgb));
    let (developed, mut project, id, frame) = photo();
    for repaired in [false, true] {
        if repaired {
            project
                .source_mut(id)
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
            project
                .image_recipe_for_native(id, &developed, None)
                .unwrap(),
        ));
        let context = Context::new(
            &device,
            CachePolicy {
                generated_bytes: 32 << 20,
            },
        );
        let store = context.materializations();
        let make = || {
            request(
                &context, &queue, &kernels, &developed, &capture, frame, display,
            )
        };
        let first = make();
        assert!(first.ready().is_none());
        let images = produce(&first, &queue);
        prepare(&images, &device, &queue);
        let first = {
            let fingerprints = [&images.detail, images.underlay.as_ref().unwrap()].map(|view| {
                let pixels = ready_output(view);
                (
                    pixels.identity.clone(),
                    pixels.descriptor.clone(),
                    Arc::downgrade(&pixels.image),
                )
            });
            drop((first, images));
            fingerprints
        };
        for (key, layout, previous) in &first {
            let retained = store
                .find_ready::<ImageLayout>(key, |stored| stored == layout.as_ref())
                .unwrap();
            assert!(Arc::ptr_eq(&retained.image, &previous.upgrade().unwrap()));
        }

        let revisited = make();
        let ready = revisited
            .ready()
            .expect("both exact rasters are already drawable");
        for (view, (_, _, previous)) in [&ready.detail, ready.underlay.as_ref().unwrap()]
            .into_iter()
            .zip(&first)
        {
            assert!(Arc::ptr_eq(
                &ready_output(view).image,
                &previous.upgrade().unwrap()
            ));
        }
        context.set_retention_limit(0);
        assert_eq!(context.retained_bytes(), 0);
        assert!(first.iter().all(|(_, _, old)| old.upgrade().is_some()));
        drop((revisited, ready));
        assert!(first.iter().all(|(_, _, old)| old.upgrade().is_none()));
    }
}

#[test]
fn changed_gamma_and_inspection_keep_the_same_budgeted_native_input_but_distinct_outputs() {
    let (device, queue) = crate::gpu::test_device();
    let looks = Arc::new(Looks::new(&device));
    let targets = pollster::block_on(drt::Targets::new(&device, &queue)).unwrap();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let display = (&looks, targets.get(OutputTarget::Srgb));
    let (developed, mut project, id, frame) = photo();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 16 << 20,
        },
    );
    let store = context.materializations();
    let camera = crate::photographic::camera::camera_source(&developed).unwrap();
    let key = camera.identity().unwrap();
    let first = PhotographRequest::Recipe(Arc::new(
        project
            .image_recipe_for_native(id, &developed, None)
            .unwrap(),
    ));
    let calibration = Calibration {
        dmin: DVec3::splat(0.75),
        dmax: DVec3::splat(0.03),
    };
    project.input = NegativeInput {
        gamma: 0.72,
        ..calibration.into()
    }
    .into();
    let edited = PhotographRequest::Recipe(Arc::new(
        project
            .image_recipe_for_native(id, &developed, None)
            .unwrap(),
    ));
    let inspection = PhotographRequest::inspection(
        crate::photographic::parameters::ProcessingParameters::source(),
    )
    .unwrap();
    let mut before: Option<(ImageLayout, std::sync::Weak<crate::evaluation::ImageValue>)> = None;
    let mut products = Vec::new();
    for capture in [first, edited, inspection] {
        let work = request(
            &context, &queue, &kernels, &developed, &capture, frame, display,
        );
        let images = produce(&work, &queue);
        assert_eq!(
            crate::photographic::stages::interpretation::has_filtered_inspection(
                &images.detail.raster.definition
            ),
            capture.is_inspection()
        );
        prepare(&images, &device, &queue);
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
    assert!(products.iter().all(|view| view.display().is_ok()));
}

#[test]
fn smaller_effect_support_draws_from_the_larger_acquired_neighbourhood() {
    use crate::{image_recipe::quality::PreviewQuality, photographic::graph::composition};

    let (device, queue) = crate::gpu::test_device();
    let (developed, project, id, mut frame) = photo();
    frame.output = [96, 72];
    let mut recipe = project
        .image_recipe_for_native(id, &developed, None)
        .unwrap();
    recipe.halation.enabled = true;
    let with_support = |size| {
        let mut recipe = recipe.clone();
        recipe.halation.size = size;
        let view = composition::preview(
            &device.limits(),
            &crate::photographic::stages::flat_field::resources::Cache::new(&device),
            &developed,
            &recipe,
            (frame, PreviewQuality::Detail),
        )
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
    let targets = pollster::block_on(drt::Targets::new(&device, &queue)).unwrap();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let display = (&looks, targets.get(OutputTarget::Srgb));
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 32 << 20,
        },
    );
    assert!(
        request(
            &context, &queue, &kernels, &developed, &small, frame, display
        )
        .ready()
        .is_none()
    );
    let wide = request(
        &context, &queue, &kernels, &developed, &large, frame, display,
    );
    let full_support = produce(&wide, &queue);
    prepare(&full_support, &device, &queue);

    let narrow = request(
        &context, &queue, &kernels, &developed, &small, frame, display,
    );
    let ready = narrow
        .ready()
        .expect("smaller demand does not reacquire originals");
    assert!(ready.detail.display().unwrap().matches_photograph(&small));
    assert_ne!(
        output_identity(&full_support.detail),
        output_identity(&ready.detail)
    );
}

#[test]
fn painted_snapshot_keeps_its_binding_when_a_new_mapping_is_bound() {
    use crate::{geometry::TextureMapping, rendering::preview::Presentation};

    let (device, queue) = crate::gpu::test_device();
    let (developed, project, id, frame) = photo();
    let capture = PhotographRequest::Recipe(Arc::new(
        project
            .image_recipe_for_native(id, &developed, None)
            .unwrap(),
    ));
    let looks = Arc::new(Looks::new(&device));
    let targets = pollster::block_on(drt::Targets::new(&device, &queue)).unwrap();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let context = Context::new(&device, Default::default());
    let work = request(
        &context,
        &queue,
        &kernels,
        &developed,
        &capture,
        frame,
        (&looks, targets.get(OutputTarget::Srgb)),
    );
    let view = produce(&work, &queue).detail.display().unwrap();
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
fn cancelled_view_keeps_native_lease_until_in_flight_submission_can_finish() {
    use std::{
        sync::{
            Mutex,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        time::{Duration, Instant},
    };

    let (device, queue) = crate::gpu::test_device();
    let looks = Arc::new(Looks::new(&device));
    let targets = pollster::block_on(drt::Targets::new(&device, &queue)).unwrap();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let display = (&looks, targets.get(OutputTarget::Srgb));
    let (developed, project, id, frame) = photo();
    let native = Arc::downgrade(&developed);
    let capture = PhotographRequest::Recipe(Arc::new(
        project
            .image_recipe_for_native(id, &developed, None)
            .unwrap(),
    ));
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let work = request(
        &context, &queue, &kernels, &developed, &capture, frame, display,
    );

    let (submitted, observe) = mpsc::sync_channel(1);
    let (release, resume) = mpsc::channel::<()>();
    let once = Mutex::new(Some(resume));
    let _submissions_observation = queue.observe_submissions(move || {
        let gate = once.lock().unwrap().take();
        if let Some(gate) = gate {
            submitted.send(()).unwrap();
            let _ = gate.recv_timeout(Duration::from_secs(15));
        }
    });
    let stop = AtomicBool::new(false);
    let production = work.fill();
    let mut pending = Box::pin(production.produce(&queue, || stop.load(Ordering::Acquire)));
    assert!(pollster::block_on(futures_lite::future::poll_once(&mut pending)).is_none());
    observe.recv_timeout(Duration::from_secs(15)).unwrap();
    stop.store(true, Ordering::Release);
    assert!(pollster::block_on(pending).unwrap().is_none());
    drop(production);
    drop((work, developed));
    assert!(
        native.upgrade().is_some(),
        "retirement cannot free a submitted native lease"
    );
    release.send(()).unwrap();

    let deadline = Instant::now() + Duration::from_secs(15);
    while native.upgrade().is_some() {
        assert!(
            Instant::now() < deadline,
            "native lease did not retire after completion"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn a_busy_navigation_composite_holds_its_raster_until_completion() {
    use std::sync::atomic::Ordering;

    let (device, queue) = crate::gpu::test_device();
    let (developed, project, id, initial) = photo();
    let capture = PhotographRequest::Recipe(Arc::new(
        project
            .image_recipe_for_native(id, &developed, None)
            .unwrap(),
    ));
    let looks = Arc::new(Looks::new(&device));
    let targets = pollster::block_on(drt::Targets::new(&device, &queue)).unwrap();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let context = Context::new(&device, Default::default());
    let request = request(
        &context,
        &queue,
        &kernels,
        &developed,
        &capture,
        initial,
        (&looks, targets.get(OutputTarget::Srgb)),
    );
    let ready = produce(&request, &queue);
    let detail = ready.detail.display().unwrap();
    let coarse = ready.underlay.unwrap().display().unwrap();
    let pane = |offset: f64| FrameRaster {
        min: FramePoint([initial.min.0[0] + offset, initial.min.0[1]]),
        max: FramePoint([initial.max.0[0] + offset, initial.max.0[1]]),
        ..initial
    };
    let first =
        DisplayFrame::composite(&device, detail.clone(), coarse.clone(), pane(10.), None).unwrap();
    assert!(first.is_composite());
    *first.submitted.lock().unwrap() = true;
    assert!(first.in_flight());
    let latest = pane(27.);
    let busy = DisplayFrame::composite(
        &device,
        detail.clone(),
        coarse.clone(),
        latest,
        Some(&first),
    )
    .unwrap();
    assert!(Arc::ptr_eq(&busy, &first));
    assert_eq!(busy.frame(), pane(10.));
    assert!(busy.frame().max.0[0] < latest.max.0[0]);

    first.complete.store(true, Ordering::Release);
    let refreshed = DisplayFrame::composite(&device, detail, coarse, latest, Some(&first)).unwrap();
    assert!(!Arc::ptr_eq(&refreshed, &first));
    assert_eq!(refreshed.frame(), latest);
    assert!(refreshed.matches_photograph(&capture));
}

#[test]
fn downstream_grade_look_and_target_edits_use_ready_repaired_support() {
    use crate::rendering::preview::readback::image_pixels;
    use crate::{
        dust_repair::{RepairMask, RepairOrigin},
        looks::LookAsset,
    };

    let (device, queue) = crate::gpu::test_device();
    let looks = Arc::new(Looks::new(&device));
    let targets = pollster::block_on(drt::Targets::new(&device, &queue)).unwrap();
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let (developed, mut project, id, frame) = photo();
    project
        .source_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([90, 30], [2, 2], vec![true; 4]).unwrap(),
            RepairOrigin::Manual,
            [-56, 0],
        )
        .unwrap();
    let original = project
        .image_recipe_for_native(id, &developed, None)
        .unwrap();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: 32 << 20,
        },
    );
    let store = context.materializations();
    let initial = PhotographRequest::Recipe(Arc::new(original.clone()));
    let first = request(
        &context,
        &queue,
        &kernels,
        &developed,
        &initial,
        frame,
        (&looks, targets.get(OutputTarget::Srgb)),
    );
    let images = produce(&first, &queue);
    let first_view = images.detail.display().unwrap();
    first_view.ensure_submitted(&device, &queue, &|| {});
    let original_pixels = image_pixels(&device, &queue, first_view.texture());

    let source = crate::photographic::camera::camera_source(&developed).unwrap();
    let native_key = source.identity().unwrap();
    let native = store
        .find_ready::<ImageLayout>(native_key, |layout| layout.backing != ImageBacking::Host)
        .expect("the initial view acquires native cells");
    let original_native = Arc::downgrade(&native.image);
    let native_layout = *native.descriptor;
    drop(native);
    let lut = Arc::new(
        LookAsset::import_cube(
            &format!("LUT_3D_SIZE 2\n{}", "0.37 0.63 0.42\n".repeat(8)),
            "constant colour",
        )
        .unwrap(),
    );
    project.roll.exposure = 0.5;
    let graded = project
        .image_recipe_for_native(id, &developed, None)
        .unwrap();
    project.rendering.lut = Some(lut);
    let looked = project
        .image_recipe_for_native(id, &developed, None)
        .unwrap();
    for (recipe, target) in [
        (graded, OutputTarget::Srgb),
        (looked.clone(), OutputTarget::Srgb),
        (looked, OutputTarget::DisplayP3),
    ] {
        assert_eq!(recipe.repairs, original.repairs);
        let capture = PhotographRequest::Recipe(Arc::new(recipe));
        let changed = images
            .detail
            .refresh(
                &PreviewRenderer::new(context.clone(), queue.clone(), looks.clone()),
                &developed,
                &capture,
                frame,
                targets.get(target),
            )
            .unwrap();
        let ready = changed
            .ready()
            .expect("display-only edits do not reacquire repaired support");
        let view = ready.detail.display().unwrap();
        assert!(view.matches_photograph(&capture));
        assert_eq!(view.target(), target);
        assert!(view.matches_camera(&developed));
        view.ensure_submitted(&device, &queue, &|| {});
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
        rendering::preview::{PreviewRenderer, readback::image_pixels},
    };

    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let renderer = PreviewRenderer::new(context, queue.clone(), Arc::new(Looks::new(&device)));
    let kernels = pollster::block_on(ViewKernels::new(&device)).unwrap();
    let file = crate::dng_fixture::Fixture {
        side: 768,
        ..Default::default()
    }
    .write();
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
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
    project.rendering.grain.enabled = true;
    project.rendering.grain.amount = 0.;
    project.rendering.halation.enabled = true;
    let prepared =
        crate::photo_preparation::native(None, &Default::default(), &project.input, &scan).unwrap();
    let recipe = Arc::new(
        project
            .image_recipe_for_native(id, &scan, prepared.reference)
            .unwrap(),
    );
    let proxy = renderer.developed_proxy(&scan, 1024).unwrap();
    let frame = FrameRaster {
        output: [320; 2],
        ..FrameRaster::full(recipe.composition).unwrap()
    };
    assert!(proxy.size()[0] >= 2 * frame.output[0]);
    let capture = PhotographRequest::Recipe(recipe);
    let target = OutputTarget::Srgb;
    // Force natural work units so the test cannot pass via inline recording.
    let request = with_suffix(
        |image| {
            let domain = image.domain();
            if domain.bounds.is_some_and(|bounds| bounds.width > 256) {
                crate::reconstruction::reconstruct_tiled(image, domain)
            } else {
                Ok(image)
            }
        },
        || {
            proxy
                .request_frame(kernels, frame, capture.clone(), target)
                .unwrap()
        },
    );
    assert!(request.ready().is_none(), "must exercise worker production");
    let prepared = pollster::block_on(request.produce(&queue))
        .unwrap()
        .unwrap();
    let view = prepared.display().unwrap();
    assert!(view.matches_photograph(&capture));
    assert_eq!(view.frame(), frame);
    assert_eq!(view.target(), target);
    let definition = &view.product().unwrap().definition;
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
    view.ensure_submitted(&device, &queue, &|| {});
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
