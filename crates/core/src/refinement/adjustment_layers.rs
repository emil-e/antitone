use crate as api;
use crate::grade::GradeSettings;
use crate::ocio::CpuRenderer;
use crate::photographic::camera::ProcessingSource;
use crate::photographic::camera::SourceGeometry;
use crate::photographic::graph::test_support::CameraFixture;
use crate::photographic::test_inputs::AuthoredPhotograph;
use api::adjustment_layers::AdjustmentLayer;
use api::adjustment_layers::AdjustmentLayerCoverage;
use api::adjustment_layers::AdjustmentLayerPipeline;
use api::color::Balance;
use api::crop::Crop;
use api::frame_raster::FrameRaster;
use api::geometry::Composition;
use api::geometry::FramePoint;
use api::geometry::SourcePoint;
use api::geometry::SourceRaster;
use api::geometry::SourceRegion;
use api::grade::GradingSnapshot;
use api::processing::FilmBaseline;
use api::refinement::ViewRequest;
use api::refinement::refine;
use api::rendering::OutputTarget;
use api::rendering::preview::{CameraCalculation, DisplayTexture};
use glam::{DVec3, Vec4};
use std::{
    sync::{Arc, atomic::AtomicU64},
    time::Instant,
};

fn layers(area: SourceRegion, count: usize, photographic: bool) -> Vec<AdjustmentLayer> {
    let point = |x: f64, y: f64| {
        SourcePoint([
            f64::from(area.x) + x * f64::from(area.width),
            f64::from(area.y) + y * f64::from(area.height),
        ])
    };
    (0..count)
        .map(|i| AdjustmentLayer {
            mask: if i % 2 == 0 {
                AdjustmentLayerCoverage::Linear {
                    start: point(0.15, 0.15),
                    end: point(0.85, 0.85),
                }
            } else {
                AdjustmentLayerCoverage::Radial {
                    center: point(0.5, 0.5),
                    radii: [0.43 * f64::from(area.width), 0.4 * f64::from(area.height)],
                    angle: 0.3,
                    feather: 0.8,
                }
            },
            grade: if photographic {
                GradeSettings {
                    exposure: 0.25,
                    wb: Balance {
                        warmth: 0.005,
                        tint: -0.003,
                    },
                    dynamic_range: Default::default(),
                    contrast: crate::grade::ContrastSettings {
                        amount: 1.01,
                        preserve_colour: 0.25,
                        ..Default::default()
                    },
                    saturation: crate::grade::SaturationSettings {
                        amount: 1.02,
                        vibrance: 0.4,
                    },
                }
            } else {
                GradeSettings {
                    exposure: if i % 2 == 0 { 0.25 } else { -0.125 },
                    ..Default::default()
                }
            },
            enabled: true,
            invert: i % 3 == 0,
            strength: 0.6,
        })
        .collect()
}

fn median(mut times: Vec<f64>) -> f64 {
    times.sort_by(f64::total_cmp);
    times[times.len() / 2]
}

fn completion(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    encode: impl FnOnce(&mut wgpu::CommandEncoder),
) -> f64 {
    let start = Instant::now();
    let mut encoder = device.create_command_encoder(&Default::default());
    encode(&mut encoder);
    let submission = queue.submit([encoder.finish()]);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })
        .unwrap();
    start.elapsed().as_secs_f64() * 1000.
}

fn read_buffer(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    output: &wgpu::Buffer,
) -> Vec<Vec4> {
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: output.size(),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(output, 0, &read, 0, output.size());
    queue.submit([encoder.finish()]);
    mapped_pixels(
        device,
        &read,
        output.size() as usize,
        output.size() as usize,
    )
}

fn read_image(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    image: &DisplayTexture,
) -> Vec<Vec4> {
    let texture = &image.linear;
    let row = (texture.width() * 16).div_ceil(256) * 256;
    let read = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row) * u64::from(texture.height()),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &read,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    mapped_pixels(device, &read, row as usize, texture.width() as usize * 16)
}

fn mapped_pixels(
    device: &wgpu::Device,
    read: &wgpu::Buffer,
    stride: usize,
    row_bytes: usize,
) -> Vec<Vec4> {
    let (send, recv) = std::sync::mpsc::channel();
    read.map_async(wgpu::MapMode::Read, .., move |r| send.send(r).unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    recv.recv().unwrap().unwrap();
    let mapped = read.get_mapped_range(..).unwrap();
    let pixels = mapped
        .chunks_exact(stride)
        .flat_map(|row| bytemuck::cast_slice::<u8, Vec4>(&row[..row_bytes]).to_vec())
        .collect();
    drop(mapped);
    read.unmap();
    pixels
}

#[test]
#[ignore = "read-only train RAW, diagnostic calibration, Metal parity/timing and rotated local refinement; run explicitly in release"]
fn real_raw_adjustment_layer_preview_tiles_and_refinement() {
    let roll = FilmBaseline::default();
    let graded_global = GradeSettings {
        exposure: -2.,
        contrast: crate::grade::ContrastSettings {
            amount: 1.05,
            ..Default::default()
        },
        saturation: crate::grade::SaturationSettings {
            amount: 1.2,
            ..Default::default()
        },
        ..Default::default()
    };
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        let (scan, calibration) =
            crate::raw_test_support::train_raw::load(renderer.evaluation(), &queue);
        let area = scan.area();
        let camera =
            crate::scan::CameraReference::new(&scan, renderer.evaluation(), &queue).unwrap();
        println!(
            "local_raw adapter={:?} camera={} source_area={area:?} samples=3 warmups=1 timing=encode_submit_gpu_completion excludes=raw_development_upload_readback_reconstruction_scopes_presentation calibration=diagnostic",
            adapter.get_info(),
            scan.camera_model()
        );
        let mut rasters = Vec::new();
        for (label, maximum) in [
            ("preview_1024", 1024),
            ("preview_512", 512),
            ("preview_256", 256),
        ] {
            let scale = f64::from(maximum) / f64::from(area.width.max(area.height));
            let [width, height] =
                [area.width, area.height].map(|n| (f64::from(n) * scale).round().max(1.) as u32);
            let pixels = crate::photographic::camera::read(
                renderer.evaluation(),
                &queue,
                crate::photographic::camera::camera_source(&scan).unwrap(),
                area,
                [width, height],
                || false,
            )
            .unwrap();
            rasters.push((
                label,
                SourceRaster::new(area, [width, height]).unwrap(),
                pixels,
            ));
        }
        let tile_area = SourceRegion {
            x: area.x + area.width / 2 - 512,
            y: area.y + area.height / 2 - 128,
            width: 1024,
            height: 256,
        };
        let tile = crate::scan::tile_region(
            &scan,
            scan.area(),
            tile_area.x - area.x,
            tile_area.y - area.y,
            1024,
            256,
            renderer.evaluation(),
            &queue,
        )
        .unwrap();
        let mut refinement_grade = None;
        rasters.push((
            "native_tile",
            SourceRaster::new(tile_area, [1024, 256]).unwrap(),
            tile,
        ));
        for (label, raster, pixels) in rasters {
            let size = raster.size();
            let region = raster.region();
            let geometry =
                SourceGeometry::new([region.x, region.y, region.width, region.height], size)
                    .unwrap();
            let source = ProcessingSource::new_continuous(
                &device,
                &pixels,
                scan.info().transforms.unity,
                Some(geometry),
            )
            .unwrap();

            assert_eq!(source.byte_len(), pixels.len() as u64 * 16);
            let composition =
                Composition::new(region, Default::default(), Default::default()).unwrap();
            let frame = FrameRaster::new(
                composition,
                FramePoint([0., 0.]),
                FramePoint(composition.size().map(f64::from)),
                size,
            )
            .unwrap();
            for i in [0, pixels.len() / 2, pixels.len() - 1] {
                let pixel = [i as u32 % size[0], i as u32 / size[0]];
                let [r, g, b, _] = pixels[i].map(f64::from);
                let actual = DVec3::new(r, g, b);
                if size == [region.width, region.height] {
                    assert_eq!(
                        camera.sample(raster.source_pixel(pixel).unwrap()).unwrap(),
                        actual
                    );
                } else {
                    let coverage = frame.footprint(pixel).unwrap();
                    let mut expected = DVec3::ZERO;
                    for (point, weight) in coverage.pixels(region).unwrap() {
                        expected += camera.sample(point).unwrap() * weight / coverage.area();
                    }
                    assert!(
                        (actual - expected).abs().max_element() < 5e-7,
                        "{pixel:?}: {actual:?} vs {expected:?}"
                    );
                }
            }
            let output = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("local RAW AP1"),
                size: pixels.len() as u64 * 16,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut global_output = Vec::new();
            for (global, count, photographic) in [
                (GradeSettings::default(), 0, false),
                (GradeSettings::default(), 2, false),
                (GradeSettings::default(), 2, true),
                (GradeSettings::default(), 3, true),
                (graded_global, 0, false),
                (graded_global, 4, true),
            ] {
                let snapshot = GradingSnapshot::new(
                    std::iter::once(crate::adjustment_layers::AdjustmentLayer::global(global))
                        .chain(layers(area, count, photographic))
                        .collect(),
                )
                .unwrap();
                let tick = Instant::now();
                let grade = match AuthoredPhotograph::new(
                    &device.limits(),
                    calibration,
                    roll,
                    snapshot.clone(),
                    scan.info().transforms.unity,
                    area,
                ) {
                    Ok(grade) => Arc::new(grade),
                    Err(error) => {
                        println!(
                            "local_raw path={label} global={global:?} count={count} photographic={photographic} unsupported={error}"
                        );
                        continue;
                    }
                };
                let preparation_ms = tick.elapsed().as_secs_f64() * 1000.;
                let input = AuthoredPhotograph::from(grade.clone());
                let encode = |encoder: &mut wgpu::CommandEncoder| {
                    kernel
                        .encode_grade(&device, encoder, &source, &output, &grade)
                        .unwrap();
                };
                completion(&device, &queue, encode);
                let processing_ms = median(
                    (0..3)
                        .map(|_| completion(&device, &queue, encode))
                        .collect(),
                );
                let actual = read_buffer(&device, &queue, &output);
                assert_eq!(actual.len(), pixels.len());
                if count == 0 {
                    global_output = actual.clone();
                } else {
                    assert_eq!(global_output.len(), actual.len());
                    assert!(
                        actual
                            .iter()
                            .zip(&global_output)
                            .any(|(local, global)| (local.truncate() - global.truncate())
                                .abs()
                                .max_element()
                                > 2e-5),
                        "{label}: active layers must change the real RAW output"
                    );
                }
                let pipeline = AdjustmentLayerPipeline::new(
                    calibration,
                    roll,
                    snapshot,
                    scan.info().transforms.unity,
                )
                .unwrap();
                let mut working = Vec::with_capacity(pixels.len());
                let mut worst = 0_f64;
                let mut signed = 0;
                let mut hdr = 0;
                for (i, (pixel, actual)) in pixels.iter().zip(&actual).enumerate() {
                    let xy = raster
                        .source_pixel([i as u32 % size[0], i as u32 / size[0]])
                        .unwrap();
                    let camera = DVec3::new(
                        f64::from(pixel[0]),
                        f64::from(pixel[1]),
                        f64::from(pixel[2]),
                    );
                    let reference = pipeline.apply(camera, xy).unwrap();
                    assert_eq!(actual.w, 0.);
                    for c in 0..3 {
                        let ratio = (f64::from(actual[c]) - reference.rgb[c]).abs()
                            / (2e-5 + 2e-4 * reference.rgb[c].abs());
                        assert!(
                            actual[c].is_finite() && ratio <= 1.,
                            "{label} count={count} global={global:?} pixel={xy:?} actual={actual:?} reference={reference:?} ratio={ratio}"
                        );
                        worst = worst.max(ratio);
                    }
                    signed += usize::from(reference.rgb.min_element() < 0.);
                    hdr += usize::from(reference.rgb.max_element() > 1.);
                    working.push(reference.rgb);
                }
                println!(
                    "local_raw path={label} size={size:?} global={global:?} count={count} photographic={photographic} cpu_prepare_ms={preparation_ms:.3} processing_median_ms={processing_ms:.3} pixels={} signed_pixels={signed} hdr_pixels={hdr} worst_tolerance_multiple={worst:.9e} source_bytes={} working_bytes={} grade_bytes={}",
                    pixels.len(),
                    source.byte_len(),
                    output.size(),
                    grade.byte_len()
                );
                for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                    let image = CameraCalculation::new_continuous_shared(
                        renderer.evaluation().clone(),
                        renderer.looks().clone(),
                        renderer.drt(target),
                        [size[0], size[1]],
                        &pixels,
                        scan.info().transforms.unity,
                        Some(geometry),
                    )
                    .unwrap();
                    assert_eq!(image.source_byte_len(), source.byte_len());

                    let render = async || {
                        let start = Instant::now();
                        let root = image.legacy_calculation(&input).unwrap();
                        let (texture, _) = image.render_calculation(&queue, root).await.unwrap();
                        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                        (start.elapsed().as_secs_f64() * 1000., texture)
                    };
                    render().await;
                    let (first, _) = render().await;
                    let (second, _) = render().await;
                    let (third, texture) = render().await;
                    let rendered_ms = median(vec![first, second, third]);
                    let rendered = read_image(&device, &queue, &texture);
                    let expected = CpuRenderer::new(target).unwrap().render(&working).unwrap();
                    assert_eq!(rendered.len(), expected.len());
                    let mut worst = 0_f32;
                    for (actual, expected) in rendered.iter().zip(expected) {
                        let error = (actual.truncate() - expected).abs().max_element();
                        assert!(
                            actual.is_finite() && error < 2e-5,
                            "{label} count={count} target={target:?} error={error} actual={actual:?} expected={expected:?}"
                        );
                        worst = worst.max(error);
                    }
                    println!(
                        "local_raw path={label} count={count} photographic={photographic} target={target:?} processing_aces_median_ms={rendered_ms:.3} worst_render_absolute_error={worst:.9e}"
                    );
                }
                if global == GradeSettings::default() && count == 2 && photographic {
                    refinement_grade = Some(grade);
                }
            }
        }
        let grade = refinement_grade
            .expect("the RAW fixture must support two photographic stages for refinement parity");
        let pipeline = AdjustmentLayerPipeline::new(
            calibration,
            roll,
            grade.snapshot().clone(),
            scan.info().transforms.unity,
        )
        .unwrap();
        let composition = Composition::with_crop(
            scan.area(),
            Default::default(),
            Default::default(),
            Some(Crop {
                center: [
                    f64::from(area.x) + f64::from(area.width) / 2.,
                    f64::from(area.y) + f64::from(area.height) / 2.,
                ],
                size: [1100, 300],
                angle: 0.31,
            }),
        )
        .unwrap();
        let frame = FrameRaster::new(
            composition,
            FramePoint([0., 0.]),
            FramePoint(composition.size().map(f64::from)),
            [13, 9],
        )
        .unwrap();
        let bounds = frame.bounds().unwrap();
        assert!(
            bounds.width > 1024 && bounds.height > 256,
            "exercise original-source geometry across tile seams"
        );
        let mut working = Vec::new();
        for y in bounds.y..bounds.y + bounds.height {
            for x in bounds.x..bounds.x + bounds.width {
                working.push(
                    pipeline
                        .apply(camera.sample([x, y]).unwrap(), [x, y])
                        .unwrap()
                        .rgb,
                );
            }
        }
        let generation = AtomicU64::new(0);
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            let tick = Instant::now();
            let image = refine(
                &renderer,
                &device,
                &queue,
                (&scan, None, None),
                grade.clone(),
                target,
                (&generation, 0),
                ViewRequest {
                    area: bounds,
                    output: frame.output,
                    frame: Some(frame),
                },
            )
            .unwrap()
            .unwrap();
            device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
            let refinement_ms = tick.elapsed().as_secs_f64() * 1000.;
            let actual = read_image(&device, &queue, &image);
            assert_eq!(actual.len(), (frame.output[0] * frame.output[1]) as usize);
            let rendered = CpuRenderer::new(target).unwrap().render(&working).unwrap();
            let mut worst = 0_f64;
            for y in 0..frame.output[1] {
                for x in 0..frame.output[0] {
                    let coverage = frame.footprint([x, y]).unwrap();
                    let mut expected = DVec3::ZERO;
                    for ([sx, sy], weight) in coverage.pixels(bounds).unwrap() {
                        expected += rendered
                            [((sy - bounds.y) * bounds.width + sx - bounds.x) as usize]
                            .as_dvec3()
                            * weight
                            / coverage.area();
                    }
                    let actual = actual[(y * frame.output[0] + x) as usize]
                        .truncate()
                        .as_dvec3();
                    let error = (actual - expected).abs().max_element();
                    assert!(
                        actual.is_finite() && error < 2e-5,
                        "refinement target={target:?} pixel={x},{y} actual={actual:?} expected={expected:?} error={error}"
                    );
                    worst = worst.max(error);
                }
            }
            println!(
                "local_raw_refinement target={target:?} source={}x{} output={:?} completion_ms={refinement_ms:.3} worst_absolute_error={worst:.9e}",
                bounds.width, bounds.height, frame.output
            );
        }
    });
}
