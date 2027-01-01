use super::*;
use crate::gpu_scopes::{testing::histogram, trace};
use crate::grade::GradeSettings;
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::processing::Calibration;
use crate::processing::{FilmBaseline, InputSettings};
use crate::{
    color::Balance,
    geometry::{Composition, FramePoint},
    rendering::preview::readback::image_pixels as image,
};
use glam::{DMat3, DVec3};
use std::sync::atomic::AtomicU64;

#[cfg(target_os = "macos")]
mod adjustment_layer_resources;
mod colour;
mod grain;
mod identity;
mod inspection;
mod neutral_cache;
mod open_effects;
mod performance;
mod prewarm;
mod repairs;
#[cfg(target_os = "macos")]
mod resource_observation;
mod reuse;
mod sampling;
mod stage_acquisition;
mod stage_support;
mod thumbnail_allocations;
mod underlay;

async fn context() -> (
    wgpu::Device,
    crate::gpu::submission::Queue,
    Arc<crate::render_fixture::RenderFixture>,
) {
    context_with_cache_policy(Default::default()).await
}

async fn context_with_cache_policy(
    policy: crate::evaluation::CachePolicy,
) -> (
    wgpu::Device,
    crate::gpu::submission::Queue,
    Arc<crate::render_fixture::RenderFixture>,
) {
    let (device, queue) = test_device().await;
    let renderer =
        crate::render_fixture::RenderFixture::new_with_cache_policy(&device, &queue, policy)
            .await
            .unwrap();
    (device, queue, renderer)
}

async fn test_device() -> (wgpu::Device, crate::gpu::submission::Queue) {
    let instance = crate::gpu::instance();
    let adapter = instance.request_adapter(&Default::default()).await.unwrap();
    crate::gpu::submission::request_device(
        &adapter,
        &wgpu::DeviceDescriptor {
            required_limits: crate::gpu::photographic_limits(adapter.limits()),
            ..Default::default()
        },
    )
    .await
    .unwrap()
}

fn scan() -> Arc<LoadedCapture> {
    LoadedCapture::open(
        &std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap()
}

fn calibration() -> Calibration {
    Calibration {
        dmin: DVec3::new(0.19, 0.14, 0.12),
    }
}

pub(super) fn negative(gamma: f64) -> InputSettings {
    crate::processing::NegativeInput {
        characteristic: crate::processing::Characteristic {
            gamma,
            ..Default::default()
        },
        ..calibration().into()
    }
    .into()
}

fn frame(scan: &LoadedCapture) -> FrameRaster {
    FrameRaster::full(
        Composition::new(scan.area(), Default::default(), Default::default()).unwrap(),
    )
    .unwrap()
}

fn processing_input(
    device: &wgpu::Device,
    input: impl Into<crate::processing::InputInterpretation>,
    roll: FilmBaseline,
    photo: GradeSettings,
    scan: &LoadedCapture,
) -> AuthoredPhotograph {
    let input = input.into();
    let matrix = input.camera_matrix(&scan.info().transforms, None).unwrap();
    crate::photographic::test_inputs::AuthoredPhotograph::new(
        &device.limits(),
        input,
        roll,
        GradingSnapshot::new(vec![crate::adjustment_layers::AdjustmentLayer::global(
            photo,
        )])
        .unwrap(),
        matrix,
        scan.area(),
    )
    .map(Arc::new)
    .unwrap()
    .into()
}

fn independent_image(image: &Arc<PreparedRaster>) -> Arc<PreparedRaster> {
    assert!(!image.image.has_pending_work());
    PreparedRaster::from_recorded_fixture(
        image
            .fixture_display
            .clone()
            .expect("authored view fixture"),
        image.spec.clone(),
        image.definition.clone(),
        image.region,
        image
            .context()
            .import_buffer(image.pixels().clone())
            .unwrap(),
    )
    .unwrap()
}

fn read(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    source: &wgpu::Buffer,
) -> Vec<[f32; 4]> {
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: source.size(),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(source, 0, &staging, 0, source.size());
    let submission = queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    staging.map_async(wgpu::MapMode::Read, .., move |r| send.send(r).unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: None,
        })
        .unwrap();
    receive.recv().unwrap().unwrap();
    let mapped = staging.get_mapped_range(..).unwrap();
    let result = bytemuck::cast_slice(&mapped).to_vec();
    drop(mapped);
    staging.unmap();
    result
}

fn waveform(
    queue: &crate::gpu::submission::Queue,
    view: &DisplayFrame,
    requested: FrameRaster,
    settings: crate::scopes::Settings,
) -> [Vec<u32>; 2] {
    // The fixture supplies the neutral raster explicitly. Measure the display
    // calculation from that same input, without its presentation attachment.
    let product = view.product.as_ref().unwrap();
    let context = product.context();
    let evaluate = |root| {
        let job = context.request_full(root).unwrap();
        let result = context
            .record_image(job, vec![product.supplied().unwrap()])
            .unwrap();
        result.submit(queue, |_| Ok(()), || || {}).unwrap();
        result
    };
    let display = view.definition().unwrap();
    let trace = trace(
        display.clone(),
        requested.output,
        view.mapping(requested),
        settings.into(),
    )
    .unwrap();
    let result = evaluate(trace.clone());
    let pixels = evaluate(display.clone());
    let [bins, totals] = histogram(context, queue, &trace, pixels.buffer());
    let columns = &totals[1..];
    let actual = read(context.device(), queue, result.buffer());
    let (densities, luma) = actual.split_at(crate::scopes::PLANE_LEN);
    assert_eq!(luma.len(), densities.len());
    for (i, rgba) in densities.iter().enumerate() {
        assert_eq!(rgba[3], luma[i][3]);
        let total = columns[i % columns.len()].max(1) as f32;
        for (channel, &value) in rgba.iter().enumerate() {
            let count = bins[channel * crate::scopes::PLANE_LEN + i] as f32;
            let density = ((1. + count / total * 1000.).log2() * 0.18).min(1.);
            assert!((value - density).abs() < 1e-6);
        }
    }
    [bins[..4 * crate::scopes::PLANE_LEN].to_vec(), totals]
}

#[test]
fn native_graph_identity_captures_source_response_correction_and_grid() {
    pollster::block_on(async {
        let (device, _, _) = context().await;
        let scan = scan();
        let frame = frame(&scan);
        let settings = negative(0.6);
        let native = |scan: &Arc<LoadedCapture>, frame, settings: &InputSettings, field| {
            let input = AuthoredPhotograph::new(
                &device.limits(),
                settings,
                FilmBaseline::default(),
                GradingSnapshot::new(Vec::new()).unwrap(),
                scan.info().transforms.unity,
                scan.area(),
            )
            .unwrap();
            let spec = SourceRequest::for_processing(frame, &input).unwrap();
            fixtures::prefix_definitions(scan, field, &[spec])
                .unwrap()
                .remove(0)
        };
        let original = native(&scan, frame, &settings, None);
        assert!(original.same_definition(&native(&scan, frame, &settings, None)));
        let mut gamma_changed = settings.clone();
        if let InputSettings::Film {
            interpretation:
                crate::processing::FilmInterpretation::Negative {
                    characteristic: crate::processing::Characteristic { gamma, .. },
                    ..
                },
            ..
        } = &mut gamma_changed
        {
            *gamma += 0.01;
        }
        assert!(!original.same_definition(&native(&scan, frame, &gamma_changed, None)));
        let mut calibration_changed = settings.clone();
        if let InputSettings::Film {
            interpretation:
                crate::processing::FilmInterpretation::Negative {
                    dmin: Some(dmin), ..
                },
            ..
        } = &mut calibration_changed
        {
            *dmin *= 1.01;
        }
        assert!(!original.same_definition(&native(&scan, frame, &calibration_changed, None)));
        let file = crate::dng_fixture::Fixture::default().write();
        let unrelated = LoadedCapture::open(file.path()).unwrap();
        assert!(!original.same_definition(&native(&unrelated, frame, &settings, None)));
        let finer = FrameRaster {
            output: frame.output.map(|n| n * 2),
            ..frame
        };
        assert!(!original.same_definition(&native(&scan, finer, &settings, None)));
        let field = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                [
                    scan.area().x,
                    scan.area().y,
                    scan.area().width,
                    scan.area().height,
                ],
                [2, 2],
                vec![DVec3::splat(0.9); 4],
            )
            .unwrap(),
        );
        let gpu_field = Arc::new(GpuFlatField::new(&device, field.clone()).unwrap());

        assert!(!original.same_definition(&native(&scan, frame, &settings, Some(gpu_field))));
    });
}

#[test]
fn physical_view_acquisition_and_publication_preserve_original_reference_and_target_reuse() {
    pollster::block_on(async {
        let (device, queue, renderer) = context().await;
        let gate = queue.clone();
        for corrected in [false, true] {
            let scan = scan();
            let field = corrected.then(|| {
                Arc::new(
                    crate::flat_field::FlatField::from_nodes(
                        [
                            scan.area().x,
                            scan.area().y,
                            scan.area().width,
                            scan.area().height,
                        ],
                        [2, 2],
                        vec![
                            DVec3::new(0.8, 0.9, 1.),
                            DVec3::new(1.2, 1.1, 1.05),
                            DVec3::new(1., 1.1, 0.9),
                            DVec3::new(1.1, 0.95, 1.2),
                        ],
                    )
                    .unwrap(),
                )
            });

            let cal = calibration();
            let gpu_field = field
                .as_ref()
                .map(|f| Arc::new(GpuFlatField::new(&device, f.clone()).unwrap()));
            let frame = if corrected {
                FrameRaster::full(
                    Composition::new(
                        scan.area(),
                        Default::default(),
                        crate::geometry::Orientation {
                            turns: crate::geometry::QuarterTurns::One,
                            ..Default::default()
                        },
                    )
                    .unwrap(),
                )
                .unwrap()
            } else {
                frame(&scan)
            };
            let roll = FilmBaseline::default();
            let spec = SourceRequest::new(frame, cal, scan.info().transforms.unity, field).unwrap();
            let source = PreparedRaster::prefix(
                &device,
                &queue,
                renderer.clone(),
                &scan,
                gpu_field.clone(),
                spec.clone(),
                || false,
            )
            .unwrap()
            .unwrap();
            let original = read(&device, &queue, source.pixels());
            assert!(original.iter().all(|p| (p[3] as u32 & 8) != 0));
            let photo = GradeSettings {
                exposure: 0.75,
                wb: Balance {
                    warmth: 0.2,
                    tint: -0.1,
                },
                dynamic_range: Default::default(),
                contrast: crate::grade::ContrastSettings {
                    amount: 1.2,
                    ..Default::default()
                },
                saturation: crate::grade::SaturationSettings {
                    amount: 1.3,
                    ..Default::default()
                },
            };
            let input = processing_input(&device, cal, roll, photo, &scan);
            let view = DisplayFrame::new(&device, source.clone(), &input, OutputTarget::Srgb, None)
                .unwrap();
            assert!(!view.in_flight());
            let buffer = view.product.as_ref().unwrap().pixels().clone();
            let (send, wakes) = std::sync::mpsc::channel();
            let owner = Arc::downgrade(&view);
            let wake = move || {
                let _ = send.send(!owner.upgrade().unwrap().in_flight());
            };

            view.ensure_submitted(&device, &queue, &wake);
            view.ensure_submitted(&device, &queue, &wake);
            let actual = image(&device, &queue, &view.image);
            assert!(!view.in_flight());
            assert!(!gate.pending());
            assert_eq!(wakes.try_iter().collect::<Vec<_>>(), [true]);
            let generation = AtomicU64::new(9);
            let reference = crate::refinement::refine(
                &renderer,
                &device,
                &queue,
                (&scan, gpu_field.clone(), None),
                input.clone(),
                OutputTarget::Srgb,
                (&generation, 9),
                crate::refinement::ViewRequest {
                    area: frame.bounds().unwrap(),
                    output: frame.output,
                    frame: Some(frame),
                },
            )
            .unwrap()
            .unwrap();
            let expected = image(&device, &queue, &reference);
            let mut maximum = 0f32;
            for (a, b) in actual.iter().zip(expected) {
                for c in 0..3 {
                    assert!(a[c].is_finite() && b[c].is_finite());
                    maximum = maximum.max((a[c] - b[c]).abs());
                }
                assert_eq!(a[3], b[3]);
            }
            assert!(
                maximum <= 2e-5,
                "corrected={corrected} rendered max={maximum}"
            );
            let p3 = DisplayFrame::new(
                &device,
                source.clone(),
                &input,
                OutputTarget::DisplayP3,
                Some(&view),
            )
            .unwrap();
            assert_eq!(&buffer, p3.product.as_ref().unwrap().pixels());
            p3.ensure_submitted(&device, &queue, &|| {});
            image(&device, &queue, &p3.image);
            assert_eq!(original, read(&device, &queue, source.pixels()));
            let changed_cal = Calibration {
                dmin: cal.dmin * 1.01,
            };
            let changed_input = processing_input(&device, changed_cal, roll, photo, &scan);
            assert!(
                DisplayFrame::new(
                    &device,
                    source.clone(),
                    &changed_input,
                    OutputTarget::DisplayP3,
                    Some(&p3),
                )
                .is_err()
            );
            let mut zoomed = frame;
            zoomed.min = FramePoint(frame.max.0.map(|v| v * 0.25));
            zoomed.max = FramePoint(frame.max.0.map(|v| v * 0.75));
            let mapping = view.mapping(zoomed);
            assert_eq!(mapping.origin, [0.25; 2]);
            assert_eq!(mapping.x_axis, [0.5, 0.]);
            assert_eq!(mapping.y_axis, [0., 0.5]);
            // A target raster's coverage is independent of other metadata. In particular, scopes
            // must neither count an unsupported pixel nor compose the already-rotated raster again.
            // Asymmetric colour bands expose a second rotation without putting arbitrary
            // DNG samples on opposite sides of a bin boundary in f32 and f64.
            let mut partial = original.clone();
            let width = frame.output[0] as usize;
            for (i, sample) in partial.iter_mut().enumerate() {
                let rgb = if i % width < width / 3 {
                    [0.18, 0.06, 0.03]
                } else {
                    [0.04, 0.12, 0.25]
                };
                sample[..3].copy_from_slice(&rgb);
            }
            partial.last_mut().unwrap()[3] = 0.;
            let partial = Arc::new(PreparedRaster::from_neutral_samples(
                source.spec.clone(),
                renderer.clone(),
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: None,
                    contents: bytemuck::cast_slice(&partial),
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                }),
            ));
            let partial =
                DisplayFrame::new(&device, partial, &input, OutputTarget::Srgb, None).unwrap();
            partial.ensure_submitted(&device, &queue, &|| {});
            let actual = image(&device, &queue, &partial.image);
            assert_eq!(actual.last().unwrap()[3], 0.);
            let settings = crate::scopes::Settings {
                target: OutputTarget::Srgb,
                ..Default::default()
            };
            let [bins, totals] = waveform(&queue, &partial, frame, settings);
            let (expected_bins, expected_columns, expected_counts) =
                crate::scopes::reference(frame.output, &actual, settings).unwrap();
            assert_eq!(expected_counts.valid, frame.output[0] * frame.output[1] - 1);
            assert_eq!(&totals[1..], &expected_columns);
            assert_eq!(bins, expected_bins);

            let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let signal = stopped.clone();
            let _submissions_observation = gate.observe_submissions(move || {
                signal.store(true, std::sync::atomic::Ordering::SeqCst)
            });
            let cold = crate::render_fixture::RenderFixture::new_with_cache_policy(
                &device,
                &queue,
                crate::evaluation::CachePolicy { generated_bytes: 0 },
            )
            .await
            .unwrap();
            let cancelled =
                PreparedRaster::prefix(&device, &queue, cold, &scan, gpu_field, spec, || {
                    stopped.load(std::sync::atomic::Ordering::SeqCst)
                })
                .unwrap();
            assert!(cancelled.is_none());
            assert_eq!(original, read(&device, &queue, source.pixels()));
        }
    });
}
