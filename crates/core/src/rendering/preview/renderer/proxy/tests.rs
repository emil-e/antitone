use super::*;
use glam::DMat3;

use crate::photographic::camera::{ProcessingSource, SourceGeometry, identity::Identity};
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::test_inputs::AuthoredPhotograph;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use crate::render_fixture::RenderFixture;

fn uploaded(queue: &crate::gpu::submission::Queue, source: ProcessingSource) -> GpuSourceProxy {
    let source = Arc::new(source);
    let identity = Identity::Resident(Arc::downgrade(&source));
    GpuSourceProxy::from_source(queue, source, identity)
}

#[cfg(feature = "render")]
#[test]
fn uploaded_samples_outlive_their_renderer_and_only_the_frame_needs_display_targets() {
    use futures_util::FutureExt;
    let (device, queue) = crate::gpu::test_device();
    let renderer = || {
        PreviewRenderer::new(
            crate::evaluation::Context::new(&device, Default::default()),
            queue.clone(),
            Arc::new(crate::photographic::stages::look::Looks::new(&device)),
        )
    };
    let area = [0, 0, 8, 8];
    let pixels = crate::scan::SourceProxy::from_cached(
        [8, 8],
        vec![[1100., 900., 750., 0.]; 64],
        DMat3::IDENTITY,
    )
    .unwrap();
    let failure = Error::Gpu("controlled display initialization failure".into());
    let uploader = renderer().with_target_failure(failure.clone());
    let corrections = Arc::downgrade(uploader.corrections());
    let proxy = GpuSourceProxy::fixture(
        uploader.evaluation().device(),
        uploader.queue(),
        &pixels,
        area,
    )
    .unwrap();
    drop(uploader);
    assert!(
        corrections.upgrade().is_none(),
        "camera samples do not retain the upload service's cache"
    );

    let frame = FrameRaster::full(
        crate::geometry::Composition::new(area.into(), Default::default(), Default::default())
            .unwrap(),
    )
    .unwrap();
    let capture = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
    let failed = renderer().with_target_failure(failure.clone());
    assert!(matches!(
        failed.request_frame(&proxy, frame, capture.clone(), OutputTarget::Srgb).now_or_never(),
        Some(Err(error)) if error == failure
    ));
    let (other_device, other_queue) = crate::gpu::test_device();
    let other = PreviewRenderer::new(
        crate::evaluation::Context::new(&other_device, Default::default()),
        other_queue,
        Arc::new(crate::photographic::stages::look::Looks::new(&other_device)),
    )
    .with_target_failure(failure);
    let wrong_device = other.request_frame(&proxy, frame, capture.clone(), OutputTarget::Srgb);
    assert!(
        matches!(
            wrong_device.now_or_never(),
            Some(Err(Error::InvalidParameter(
                "proxy belongs to a different GPU device"
            )))
        ),
        "reject a foreign upload before consulting display resources"
    );

    let display = renderer();
    let _hold = crate::background::testing::pause();
    let cold = display.request_frame(&proxy, frame, capture.clone(), OutputTarget::Srgb);
    let mut cold = std::pin::pin!(cold);
    assert!(cold.as_mut().now_or_never().is_none());
    let first = pollster::block_on(cold).unwrap();
    assert!(display.finish_frame(&first, &|| false).unwrap());
    let image = display
        .request_frame(&proxy, frame, capture.clone(), OutputTarget::Srgb)
        .now_or_never()
        .expect("ready inputs stay in the current paint")
        .unwrap();
    assert!(image.matches_photograph(&capture));
    assert!(display.finish_frame(&image, &|| false).unwrap());
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn proxy_products_share_immutable_input_without_retaining_each_other_or_the_proxy() {
    use crate::photographic::graph::{
        authoring::shares_resident_camera, request::PhotographRequest,
    };
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let display = PreviewRenderer::new(
        renderer.evaluation().clone(),
        queue.clone(),
        renderer.looks().clone(),
    );
    let size = [32, 16];
    let proxy = uploaded(
        &queue,
        ProcessingSource::new(
            &device,
            &vec![[1000, 1200, 5000, 0]; (size[0] * size[1]) as usize],
            DMat3::IDENTITY,
            Some(SourceGeometry::new([12, 7, 864, 576], size).unwrap()),
        )
        .unwrap(),
    );
    let source_bytes = u64::from(size[0] * size[1]) * 8;
    assert_eq!(proxy.byte_len(), source_bytes);
    assert!(
        !proxy
            .source
            .input
            .usage()
            .contains(wgpu::BufferUsages::COPY_DST)
    );
    let source = Arc::downgrade(&proxy.source);
    let composition = crate::geometry::Composition::new(
        [12, 7, 864, 576].into(),
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let mut frame = crate::frame_raster::FrameRaster::full(composition).unwrap();
    frame.output = size;
    let spec = SourceRequest::inspection(frame).unwrap();
    let make = |target, parameters| {
        let capture = PhotographRequest::Fixture(AuthoredPhotograph::from(parameters));
        let request =
            pollster::block_on(display.proxy_request(&proxy, &capture, spec.clone(), target))
                .unwrap();
        let image = pollster::block_on(request.images(&queue))
            .unwrap()
            .remove(0);
        assert!(image.has_pending_work());
        DisplayFrame::from_image(&device, image, capture, target).unwrap()
    };
    let srgb = make(OutputTarget::Srgb, ProcessingParameters::source());
    let p3 = make(
        OutputTarget::DisplayP3,
        ProcessingParameters::source_inspection(1.).unwrap(),
    );
    assert!(shares_resident_camera(
        &srgb.product().unwrap().definition,
        &p3.product().unwrap().definition
    ));
    assert_ne!(
        srgb.product().unwrap().pixels(),
        p3.product().unwrap().pixels()
    );
    assert_eq!(
        proxy.byte_len(),
        source_bytes,
        "products are owned by their consumers, not a hidden active-target slot"
    );
    let srgb_owner = Arc::downgrade(&srgb);
    drop(srgb);
    assert!(srgb_owner.upgrade().is_none());
    drop(proxy);
    assert!(
        source.upgrade().is_none(),
        "the endpoint captures pixels, not the proxy owner"
    );
    p3.ensure_submitted(&device, &queue, &|| {});
    let pixels = crate::rendering::preview::readback::image_pixels(&device, &queue, &p3.image);
    assert_eq!(pixels.len(), (size[0] * size[1]) as usize);
    assert!(
        pixels
            .iter()
            .all(|pixel| pixel[3] == 1. && pixel[..3].iter().all(|v| v.is_finite() && *v > 0.))
    );
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn corrected_proxy_products_share_camera_pixels_and_own_only_their_own_map() {
    use crate::{
        evaluation::{Region, Tiling},
        flat_field::FlatField,
        geometry::Composition,
        photographic::{
            graph::authoring::shares_resident_camera, stages::flat_field::operation::ScanCorrection,
        },
    };
    use glam::DVec3;

    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let display = PreviewRenderer::new(
        renderer.evaluation().clone(),
        queue.clone(),
        renderer.looks().clone(),
    );
    let size = [7, 5];
    let area = [120, 73, 23, 19];
    let proxy = uploaded(
        &queue,
        ProcessingSource::new_continuous(
            &device,
            &[[32000., 22000., 16000., 0.]; 35],
            DMat3::IDENTITY,
            Some(SourceGeometry::new(area, size).unwrap()),
        )
        .unwrap(),
    );
    let composition =
        Composition::new(area.into(), Default::default(), Default::default()).unwrap();
    let mut frame = FrameRaster::full(composition).unwrap();
    frame.output = size;

    let capture = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
    let mut products = Vec::new();
    for gain in [DVec3::new(0.8, 1.1, 1.2), DVec3::new(1.2, 0.9, 1.1)] {
        let map = Arc::new(FlatField::from_nodes(area, [2, 2], vec![gain; 4]).unwrap());
        let field = display.corrections().gpu(Some(&map)).unwrap().unwrap();
        let lifetime = Arc::downgrade(&field);
        let product = pollster::block_on(display.request_frame(
            &proxy,
            frame,
            capture.clone().with_inspection_correction(Some(map)),
            OutputTarget::Srgb,
        ))
        .unwrap();
        assert!(
            lifetime.upgrade().is_some(),
            "the display frame retains its correction"
        );

        let definition = &product.product().unwrap().definition;
        let correction = definition
            .ancestors()
            .find(|node| node.operation_as::<ScanCorrection>().is_some())
            .expect("the proxy frame uses a camera correction");
        drop(field);
        let domain = correction.domain();
        let context = renderer.evaluation();
        let request = context
            .request(
                correction.clone(),
                Region {
                    bounds: domain.finite().unwrap(),
                    grid: domain.grid,
                },
                Tiling { tile: size },
            )
            .unwrap();
        let expected = DVec3::new(32000., 22000., 16000.) * gain / 65535.;
        let mut count = 0;
        context
            .read(
                &queue,
                &request,
                || false,
                |_, pixels| {
                    for pixel in pixels {
                        let rgb = DVec3::new(pixel[0].into(), pixel[1].into(), pixel[2].into());
                        assert!(
                            (rgb - expected).abs().max_element() < 2e-6,
                            "{rgb:?} != {expected:?}"
                        );
                    }
                    count += pixels.len();
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(count, 35);
        products.push((product, lifetime));
    }

    let [(first, first_map), (second, second_map)] = products.try_into().ok().unwrap();
    assert!(shares_resident_camera(
        &first.product().unwrap().definition,
        &second.product().unwrap().definition,
    ));
    let read = |view: &Arc<DisplayFrame>| {
        view.ensure_submitted(&device, &queue, &|| {});
        crate::rendering::preview::readback::image_pixels(&device, &queue, &view.image)
    };
    let before = read(&first);
    let after = read(&second);
    assert_eq!(before.len(), 35);
    assert_eq!(after.len(), 35);
    assert!(before.iter().zip(&after).any(|(a, b)| {
        a[3] == 1. && b[3] == 1. && (0..3).any(|channel| (a[channel] - b[channel]).abs() > 0.001)
    }));
    assert_eq!(read(&first), before);

    drop(first);
    assert!(
        first_map.upgrade().is_none(),
        "the other frame and live proxy do not retain this map"
    );
    assert!(second_map.upgrade().is_some());
    drop(second);
    assert!(
        second_map.upgrade().is_none(),
        "the live proxy does not retain either correction"
    );
    assert_eq!(proxy.size(), size);
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn proxy_preview_validates_the_complete_calculation_before_native_submission() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let display = PreviewRenderer::new(
        renderer.evaluation().clone(),
        queue.clone(),
        renderer.looks().clone(),
    );
    let proxy = uploaded(
        &queue,
        ProcessingSource::new(
            &device,
            &[[32000, 22000, 16000, 0]; 4],
            DMat3::IDENTITY,
            Some(SourceGeometry::new([0, 0, 2, 2], [2, 2]).unwrap()),
        )
        .unwrap(),
    );
    let composition = crate::geometry::Composition::new(
        [0, 0, 2, 2].into(),
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let frame = crate::frame_raster::FrameRaster::full(composition).unwrap();
    let spec = crate::photographic::graph::view_source::SourceRequest::inspection(frame).unwrap();
    let gate = queue.clone();
    let count = Arc::new(AtomicUsize::new(0));
    let observed = count.clone();
    let _submissions_observation = gate.observe_submissions(move || {
        observed.fetch_add(1, Ordering::Relaxed);
    });
    let invalid =
        AuthoredPhotograph::from(ProcessingParameters::source_preview(0., DMat3::ZERO).unwrap());
    assert!(
        pollster::block_on(display.proxy_request(
            &proxy,
            &crate::photographic::graph::request::PhotographRequest::Fixture(invalid),
            spec.clone(),
            OutputTarget::Srgb,
        ))
        .is_err()
    );
    assert_eq!(
        count.load(Ordering::Relaxed),
        0,
        "a late downstream error must not leave native work submitted"
    );
    let valid = AuthoredPhotograph::from(ProcessingParameters::source());
    let request = pollster::block_on(display.proxy_request(
        &proxy,
        &crate::photographic::graph::request::PhotographRequest::Fixture(valid.clone()),
        spec,
        OutputTarget::Srgb,
    ))
    .unwrap();
    assert_eq!(count.load(Ordering::Relaxed), 0);
    let source = pollster::block_on(request.images(&queue))
        .unwrap()
        .remove(0);
    assert!(source.has_pending_work());
    assert!(
        crate::photographic::stages::interpretation::has_filtered_inspection(&source.definition)
    );
    let rendered = crate::rendering::preview::view::DisplayFrame::from_image(
        &device,
        source,
        crate::photographic::graph::request::PhotographRequest::Fixture(valid),
        OutputTarget::Srgb,
    )
    .unwrap();
    rendered.ensure_submitted(&device, &queue, &|| {});
    assert_eq!(count.load(Ordering::Relaxed), 1);
    let pixels =
        crate::rendering::preview::readback::image_pixels(&device, &queue, &rendered.image);
    assert_eq!(pixels.len(), 4);
    assert!(pixels.iter().all(|pixel| {
        pixel[3] == 1.
            && pixel[..3]
                .iter()
                .all(|value| value.is_finite() && *value > 0.)
    }));
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn proxy_view_source_accepts_a_cropped_frame_output() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderer = RenderFixture::new(&device, &queue).await.unwrap();

        let size = [32, 16];
        let proxy = uploaded(
            &queue,
            ProcessingSource::new_continuous(
                &device,
                &vec![[4000., 5000., 6000., 0.]; (size[0] * size[1]) as usize],
                DMat3::IDENTITY,
                Some(SourceGeometry::new([0, 0, size[0], size[1]], size).unwrap()),
            )
            .unwrap(),
        );
        let area = crate::geometry::SourceRegion {
            x: 0,
            y: 0,
            width: size[0],
            height: size[1],
        };
        let composition = crate::geometry::Composition::with_crop(
            area,
            Default::default(),
            Default::default(),
            Some(crate::crop::Crop::from_region(crate::raw::Rect {
                x: 8,
                y: 4,
                width: 16,
                height: 8,
            })),
        )
        .unwrap();
        let frame = crate::frame_raster::FrameRaster::full(composition).unwrap();
        let spec = crate::photographic::graph::view_source::SourceRequest::new(
            frame,
            crate::processing::InputSettings::Digital {},
            DMat3::IDENTITY,
            None,
        )
        .unwrap();
        let source = crate::rendering::preview::view::PreparedRaster::from_processing(
            &device,
            &queue,
            renderer,
            proxy.source.clone(),
            &spec.processing_fixture(),
            spec,
        )
        .unwrap();
        assert_eq!(source.spec.frame().output, [16, 8]);
    });
}
