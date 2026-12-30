//! Compare tiled original-grid reconstruction of an authored RAW against explicitly composed stages.

use crate::evaluation::{Context, Region, Tiling, Value, diagnostics};
use crate::geometry::Composition;
use crate::gpu::submission::Queue;
use crate::grade::GradingSnapshot;
use crate::photographic::stages::grading::Grading;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::photographic::test_support::evaluation_reference::{grade, interpret};
use crate::photographic::test_support::pixel_comparison::max_error;
use crate::photographic::test_support::{block_readback, render_context};
use crate::processing::FilmBaseline;
use crate::processing::InputSettings;
use crate::reconstruction::integration_tests::evaluation_boundaries::reduced;
use crate::rendering::OutputTarget;
use glam::DMat3;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

struct Case {
    scan: Arc<crate::scan::CapturedSource>,
    matrix: DMat3,
    grading: Arc<Grading>,
    sigma: f64,
    input: AuthoredPhotograph,
    demand: crate::refinement::ViewRequest,
}

fn case(device: &wgpu::Device, scan: Arc<crate::scan::CapturedSource>, size: [u32; 2]) -> Case {
    let area = scan.area();
    let composition = Composition::new(area, Default::default(), Default::default()).unwrap();
    let matrix = InputSettings::Digital {}
        .positive_matrix(scan.info().transforms.as_shot.unwrap(), None)
        .unwrap();
    let roll = FilmBaseline {
        exposure: -0.3,
        ..Default::default()
    };
    let snapshot = GradingSnapshot::new(vec![crate::adjustment_layers::AdjustmentLayer::global(
        crate::grade::GradeSettings {
            tone: crate::grade::ToneSettings {
                contrast: 1.2,
                ..Default::default()
            },
            saturation: crate::grade::SaturationSettings {
                amount: 0.9,
                ..Default::default()
            },
            ..Default::default()
        },
    )])
    .unwrap();
    let film = crate::photographic::stages::grain::GrainSettings {
        enabled: true,
        amount: 0.,
        size: crate::photographic::stages::grain::MAX_SIZE,
        image_sigma: crate::photographic::stages::grain::MAX_SIZE,
        ..Default::default()
    };
    let sigma = film
        .parameters(composition.crop().size)
        .unwrap()
        .unwrap()
        .image_mtf_sigma;
    let input = AuthoredPhotograph::from(Arc::new(
        AuthoredPhotograph::new(
            &device.limits(),
            InputSettings::Digital {},
            roll,
            snapshot.clone(),
            matrix,
            area,
        )
        .unwrap(),
    ))
    .with_definition(
        crate::photographic::graph::authoring::Assembly::emulation(
            film,
            Default::default(),
            composition.crop().size,
            19,
        )
        .unwrap(),
    );
    Case {
        scan,
        matrix,
        grading: Arc::new(Grading::new(&device.limits(), roll, snapshot, area).unwrap()),
        sigma,
        input,
        demand: crate::refinement::ViewRequest {
            area,
            output: size,
            frame: None,
        },
    }
}

impl Case {
    fn reference(
        &self,
        device: &wgpu::Device,
        renderer: &crate::render_fixture::RenderFixture,
        mut checkpoint: impl FnMut(Value) -> Value,
    ) -> Value {
        let input = interpret(
            device,
            crate::photographic::camera::camera_source(&self.scan).unwrap(),
            self.matrix,
        )
        .unwrap();
        let graded = grade(checkpoint(input), self.grading.clone()).unwrap();
        let mtf = crate::gaussian::operation::blur(checkpoint(graded), self.sigma).unwrap();
        let display = renderer
            .drt
            .get(OutputTarget::Srgb)
            .apply(checkpoint(mtf))
            .unwrap();
        let display = checkpoint(display);
        let domain = reduced(display.domain(), self.demand.output);
        crate::reconstruction::reconstruct(display, domain).unwrap()
    }
}

fn regional(
    device: &wgpu::Device,
    queue: &Queue,
    renderer: &Arc<crate::render_fixture::RenderFixture>,
    case: &Case,
) -> Arc<crate::rendering::preview::DisplayTexture> {
    crate::refinement::refine(
        renderer,
        device,
        queue,
        (&case.scan, None, None),
        case.input.clone(),
        OutputTarget::Srgb,
        (&AtomicU64::new(1), 1),
        case.demand,
    )
    .unwrap()
    .unwrap()
}

#[test]
fn immutable_programs_are_reused_without_retaining_the_native_source() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::dng_fixture::Fixture {
        side: 128,
        ..Default::default()
    }
    .write();
    let scan = crate::scan::CapturedSource::open(file.path()).unwrap();
    let lease = Arc::downgrade(&scan);
    let sensor = Arc::downgrade(scan.capture());
    let area = scan.area();
    let mut count = 0;
    let mut result = None;
    for exposure in [0., 0.5] {
        let input = AuthoredPhotograph::from(Arc::new(
            AuthoredPhotograph::new(
                &device.limits(),
                InputSettings::Digital {},
                FilmBaseline {
                    exposure,
                    ..Default::default()
                },
                GradingSnapshot::new(vec![]).unwrap(),
                InputSettings::Digital {}
                    .positive_matrix(scan.info().transforms.as_shot.unwrap(), None)
                    .unwrap(),
                area,
            )
            .unwrap(),
        ));
        result = crate::refinement::refine(
            &renderer,
            &device,
            &queue,
            (&scan, None, None),
            input,
            OutputTarget::Srgb,
            (&std::sync::atomic::AtomicU64::new(1), 1),
            crate::refinement::ViewRequest {
                area,
                output: [31, 29],
                frame: None,
            },
        )
        .unwrap();
        let programs = renderer.evaluation.compiled_program_count();
        assert!(programs > 0);
        if exposure == 0. {
            count = programs;
        } else {
            assert_eq!(
                programs, count,
                "changing captured constants reuses shader programs"
            );
        }
    }
    drop(scan);
    assert!(
        lease.upgrade().is_none() && sensor.upgrade().is_none(),
        "compiled programs and delivered pixels do not retain original leases"
    );
    assert!(result.is_some());
}

#[test]
fn authored_native_source_and_real_grade_mtf_display_match_regional_execution() {
    let (device, queue, renderer) = render_context();
    let file = crate::dng_fixture::Fixture {
        side: 256,
        bits: 16,
        ramp: true,
        ..Default::default()
    }
    .write();
    let scan = crate::scan::CapturedSource::open(file.path()).unwrap();
    let case = case(&device, scan, [73, 59]);
    let original = regional(&device, &queue, &renderer, &case);
    let original = crate::rendering::preview::readback::image_pixels(&device, &queue, &original);
    assert!(original.iter().flatten().all(|v| v.is_finite()));
    let expected = original
        .iter()
        .map(|p| glam::DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64))
        .collect::<Vec<_>>();
    let context = renderer.evaluation();
    let tile = [29, 19];
    for separated in [false, true] {
        let root = case.reference(&device, &renderer, |root| {
            if separated {
                block_readback::checkpoint(context, &queue, root, tile)
            } else {
                root
            }
        });
        let area = root.domain().finite().unwrap();
        let actual = block_readback::read(context, &queue, root, area, tile);
        let error = max_error(&expected, &actual);
        assert!(
            error < 2e-5,
            "checkpoint correspondence separated={separated} error={error}"
        );
    }
}

// Use a GPU sink so ordinary composed timings do not include mapping the final image.
fn gpu_capture(context: &Context, queue: &Queue, root: Value, tile: [u32; 2]) -> wgpu::Buffer {
    let area = root.domain().finite().unwrap();
    let grid = root.domain().grid;
    let request = context
        .request(root, Region { bounds: area, grid }, Tiling { tile })
        .unwrap()
        .without_retention();
    let output = crate::photographic::raster::buffer(
        context.device(),
        [area.width, area.height],
        "native comparison output",
    )
    .unwrap();
    context
        .evaluate(
            queue,
            &request,
            || false,
            |encoder, image, pixels| {
                assert!(area.contains_region(image.region));
                for y in 0..image.region.height {
                    let x = image.region.x;
                    let output_y = image.region.y + y as i32;
                    let dst = area.index([x, output_y]) as u64 * 16;
                    let row_bytes = u64::from(image.region.width) * 16;
                    encoder.copy_buffer_to_buffer(
                        pixels,
                        u64::from(y) * row_bytes,
                        &output,
                        dst,
                        row_bytes,
                    );
                }
                Ok(())
            },
        )
        .unwrap()
        .expect("uncancelled evaluation");
    output
}

#[test]
#[ignore = "isolated authored native-source comparison of GPU capture versus regional execution"]
fn native_evaluation_resource_comparison() {
    use std::sync::atomic::Ordering;

    let mode = std::env::var("ANTITONE_EVALUATION_CASE").unwrap_or_else(|_| "evaluation".into());
    assert!(mode == "evaluation" || mode == "composed" || mode == "regional");
    let (device, queue, renderer) = render_context();
    let file = crate::dng_fixture::Fixture {
        side: 768,
        bits: 16,
        ramp: true,
        ..Default::default()
    }
    .write();
    let scan = crate::scan::CapturedSource::open(file.path()).unwrap();
    let case = case(&device, scan, [147, 113]);
    let peak = Arc::new(AtomicU64::new(0));
    let submissions = Arc::new(AtomicU64::new(0));
    let submitted = submissions.clone();
    let _submissions_observation = queue.observe_submissions(move || {
        submitted.fetch_add(1, Ordering::Relaxed);
    });
    let (observed, observed_device) = (peak.clone(), device.clone());
    let _encoded_resources_observation = queue.observe_encoded_resources(move || {
        observed.fetch_max(
            crate::sys::allocated_resource_bytes(&observed_device).unwrap_or(0) as u64,
            Ordering::Relaxed,
        );
    });
    let context = renderer.evaluation();
    let composed = (mode == "composed").then(|| case.reference(&device, &renderer, |root| root));
    let tile = [96, 19];
    println!(
        "evaluation_initial implementation={mode} device={:?}",
        crate::sys::allocated_resource_bytes(&device)
    );
    for run in 0..6 {
        peak.store(0, Ordering::Relaxed);
        submissions.store(0, Ordering::Relaxed);
        let start = std::time::Instant::now();
        let (captured, measurements) = diagnostics::record(|| {
            if mode == "regional" {
                return NativeCapture::Regional(regional(&device, &queue, &renderer, &case));
            }
            // This branch includes the cost of explicit host checkpoints rather than
            // changing an internal planner policy. No checkpoint is reused across runs.
            let root = composed.clone().unwrap_or_else(|| {
                case.reference(&device, &renderer, |root| {
                    block_readback::checkpoint(context, &queue, root, tile)
                })
            });
            NativeCapture::Buffer(gpu_capture(context, &queue, root, tile))
        });
        let allocation = measurements.buffer_allocations();
        println!(
            "evaluation_compare implementation={mode} run={run} seconds={:.9} retained={:?} encoded_peak={} buffers={} buffer_bytes={}",
            start.elapsed().as_secs_f64(),
            crate::sys::allocated_resource_bytes(&device),
            peak.load(Ordering::Relaxed),
            allocation.count,
            allocation.bytes,
        );
        for (phase, timing) in measurements.phases() {
            println!(
                "evaluation_phase implementation={mode} run={run} {phase:?} calls={} seconds={:.9}",
                timing.calls,
                timing.elapsed.as_secs_f64()
            );
        }
        println!(
            "evaluation_submissions implementation={mode} run={run} count={}",
            submissions.load(Ordering::Relaxed)
        );
        if run == 0
            && let Some(path) = std::env::var_os("ANTITONE_EVALUATION_OUTPUT")
        {
            let inspection = queue.unobserved();
            let pixels = match &captured {
                NativeCapture::Regional(result) => {
                    crate::rendering::preview::readback::image_pixels(&device, &inspection, result)
                }
                NativeCapture::Buffer(result) => {
                    crate::evaluation_gpu::read_rgba32f(&device, &inspection, result)
                }
            };
            std::fs::write(path, bytemuck::cast_slice(&pixels)).unwrap();
        }
    }
    drop((composed, case, renderer));
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(queue.unobserved().submit([])),
            timeout: Some(std::time::Duration::from_secs(10)),
        })
        .unwrap();
    println!(
        "evaluation_retired implementation={mode} device={:?}",
        crate::sys::allocated_resource_bytes(&device)
    );
}

enum NativeCapture {
    Regional(Arc<crate::rendering::preview::DisplayTexture>),
    Buffer(wgpu::Buffer),
}
