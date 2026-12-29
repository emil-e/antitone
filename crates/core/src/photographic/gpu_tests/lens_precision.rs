#![cfg(all(
    feature = "raw",
    feature = "gpu",
    feature = "ocio-reference",
    target_os = "macos"
))]
use crate::photographic::graph::test_support::CameraFixture;
use antitone::grade::GradeSettings;

use antitone as api;
use glam::{DMat3, DVec3};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use {
    crate::gpu::{
        flat::GpuFlatField,
        parameters::ProcessingParameters,
        source::{ProcessingSource, SourceGeometry},
    },
    api::{
        flat_field::FlatField,
        lens::EmbeddedLensGeometry,
        ocio::CpuRenderer,
        processing::{Calibration, FilmBaseline},
        raw::capture::{self, Correction},
        rendering::OutputTarget,
        scan::CapturedSource,
    },
};

struct Dataset {
    label: String,
    size: [u32; 2],
    light: Vec<[f32; 4]>,
    calibration: Option<Calibration>,
    matrix: DMat3,
    flat: bool,
    spatial: bool,
}

fn quantized(pixel: [f32; 4], fractional_bits: u32) -> [f32; 4] {
    let scale = 65535. * f64::from(1u32 << fractional_bits);
    pixel.map(|v| ((f64::from(v) * scale).round() / scale) as f32)
}

fn camera(p: [f32; 4]) -> DVec3 {
    DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)
}

fn sample(
    gpu: &Gpu,
    scan: &Arc<CapturedSource>,
    geometry: Option<&EmbeddedLensGeometry>,
    tile: bool,
    label: &str,
    calibration: Option<Calibration>,
) -> Dataset {
    let area = scan.area();
    let image = crate::scan::CameraReference::new(scan, &gpu.context, &gpu.queue).unwrap();
    let dimensions = geometry.map_or([area.width, area.height], EmbeddedLensGeometry::size);
    let size = if tile { [384, 384] } else { [256, 171] };
    let mut light = Vec::new();
    for y in 0..size[1] {
        for x in 0..size[0] {
            let position = if tile {
                [
                    dimensions[0] / 2 - size[0] / 2 + x,
                    dimensions[1] / 2 - size[1] / 2 + y,
                ]
            } else {
                [
                    ((2 * x + 1) as u64 * dimensions[0] as u64 / (2 * size[0]) as u64) as u32,
                    ((2 * y + 1) as u64 * dimensions[1] as u64 / (2 * size[1]) as u64) as u32,
                ]
            };
            let pixel = if let Some(geometry) = geometry {
                let positions = geometry.sample_positions(position[0], position[1]).unwrap();
                let mut pixel = [0.; 4];
                for (c, p) in positions.iter().enumerate() {
                    let left = p.x.floor() as u32;
                    let top = p.y.floor() as u32;
                    let u = p.x - left as f64;
                    let v = p.y - top as f64;
                    let channel = |x, y| image.sample([x, y]).unwrap()[c];
                    let right = p.x.ceil() as u32;
                    let bottom = p.y.ceil() as u32;
                    let p00 = channel(left, top);
                    let p10 = channel(right, top);
                    let p01 = channel(left, bottom);
                    let p11 = channel(right, bottom);
                    pixel[c] = ((p00 * (1. - u) + p10 * u) * (1. - v)
                        + (p01 * (1. - u) + p11 * u) * v) as f32;
                }
                pixel
            } else {
                image
                    .sample([area.x + position[0], area.y + position[1]])
                    .unwrap()
                    .as_vec3()
                    .extend(0.)
                    .to_array()
            };
            light.push(pixel);
        }
    }
    Dataset {
        label: label.into(),
        size,
        light,
        calibration,
        matrix: if calibration.is_some() {
            scan.info().transforms.unity
        } else {
            scan.info().transforms.as_shot.unwrap()
        },
        flat: false,
        spatial: false,
    }
}

fn synthetic(near_base: bool) -> Dataset {
    let size = [512, 128];
    let dmin = DVec3::new(30000.25, 24000.5, 18000.75);
    let calibration = Calibration {
        dmin: dmin / 65535.,
    };
    let mut light = Vec::new();
    for y in 0..size[1] {
        for x in 0..size[0] {
            let mut p = [0.; 4];
            for c in 0..3 {
                let value = if near_base {
                    dmin[c] + (x as f64 / 511. - 0.5) * 16.
                } else {
                    (1.25f64.ln() + (dmin[c].ln() - 1.25f64.ln()) * x as f64 / 511.).exp()
                };
                // A bilinear blend of four declared integer neighbours, not arbitrary fractional data.
                let a = value.floor();
                let u = (x % 31) as f64 / 31.;
                let v = (y % 29) as f64 / 29.;
                p[c] = (((a * (1. - u) + (a + 1.) * u) * (1. - v)
                    + ((a + 1.) * (1. - u) + (a + 2.) * u) * v)
                    / 65535.) as f32;
            }
            light.push(p);
        }
    }
    Dataset {
        label: if near_base {
            "synthetic-near-base"
        } else {
            "synthetic-dense-through-base"
        }
        .into(),
        size,
        light,
        calibration: Some(calibration),
        matrix: DMat3::IDENTITY,
        flat: false,
        spatial: false,
    }
}

enum ProcessingCase {
    Source(ProcessingParameters, Option<Arc<GpuFlatField>>),
    Layers(antitone::photographic::test_inputs::AuthoredPhotograph),
}

struct Gpu {
    device: wgpu::Device,
    queue: crate::gpu::submission::Queue,
    kernel: CameraFixture,
    context: crate::evaluation::Context,
}

impl Gpu {
    async fn new() -> Self {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        println!("precision adapter={:?}", adapter.get_info());
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let kernel = CameraFixture::new(&device).await.unwrap();
        Self {
            context: crate::evaluation::Context::new(&device, Default::default()),
            device,
            queue,
            kernel,
        }
    }

    fn validate(
        &self,
        source: &ProcessingSource,
        output: &wgpu::Buffer,
        parameters: &ProcessingCase,
        expected: &[DVec3],
    ) {
        self.time(source, output, parameters);
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("precision GPU verification"),
            size: output.size(),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_buffer_to_buffer(output, 0, &readback, 0, output.size());
        self.queue.submit([encoder.finish()]);
        let (send, receive) = std::sync::mpsc::channel();
        readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| send.send(r).unwrap());
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        receive.recv().unwrap().unwrap();
        let mapped = readback.slice(..).get_mapped_range().unwrap();
        let actual: &[[f32; 4]] = bytemuck::cast_slice(&mapped);
        for i in (0..expected.len()).step_by(257) {
            for (c, value) in actual[i][..3].iter().enumerate() {
                assert!(
                    (*value as f64 - expected[i][c]).abs() <= 2e-5 + 2e-4 * expected[i][c].abs(),
                    "precision GPU pixel={i} channel={c}, actual={value} expected={}",
                    expected[i][c]
                );
            }
        }
    }

    fn time(
        &self,
        source: &ProcessingSource,
        output: &wgpu::Buffer,
        parameters: &ProcessingCase,
    ) -> f64 {
        let start = Instant::now();
        let mut encoder = self.device.create_command_encoder(&Default::default());
        match parameters {
            ProcessingCase::Source(parameters, field) => self.kernel.encode_with_field(
                &self.device,
                &mut encoder,
                source,
                output,
                *parameters,
                field.clone(),
            ),
            ProcessingCase::Layers(grade) => self
                .kernel
                .encode_grade(&self.device, &mut encoder, source, output, grade)
                .unwrap(),
        }
        let submission = self.queue.submit([encoder.finish()]);
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            })
            .unwrap();
        start.elapsed().as_secs_f64() * 1000.
    }
}

fn ppm(path: &Path, size: [u32; 2], pixels: &[[f64; 3]]) {
    let mut file = fs::File::create(path).unwrap();
    write!(file, "P6\n{} {}\n255\n", size[0], size[1]).unwrap();
    for pixel in pixels {
        file.write_all(&pixel.map(|v| (v * 255.).round() as u8))
            .unwrap();
    }
}

fn benchmark(
    gpu: &Gpu,
    dataset: &Dataset,
    output: &wgpu::Buffer,
    parameters: &ProcessingCase,
    sources: &[(&str, &ProcessingSource)],
    exposure: f64,
) {
    for &(_, source) in sources {
        gpu.time(source, output, parameters);
    }
    let mut times = vec![Vec::new(); sources.len()];
    for round in 0..7 {
        for offset in 0..sources.len() {
            let i = (round + offset) % sources.len();
            times[i].push(gpu.time(sources[i].1, output, parameters));
        }
    }
    for ((name, _), values) in sources.iter().zip(&mut times) {
        values.sort_by(f64::total_cmp);
        println!(
            "precision gpu={} flat={} ev={exposure} format={name} samples=7 median_ms={:.6} excludes=upload_readback_rendering includes=encode_submit_completion warmed=true",
            dataset.label, dataset.flat, values[3]
        );
    }
}

fn report(dataset: &Dataset, gpu: &Gpu, output_dir: &Path, csv: &mut fs::File) {
    let target = OutputTarget::Srgb;
    let renderer = CpuRenderer::new(target).unwrap();
    let fits_rgb16 = dataset
        .light
        .iter()
        .flatten()
        .all(|&v| (0. ..=1.).contains(&v));
    let codes16: Vec<_> = dataset
        .light
        .iter()
        .map(|p| p.map(|v| (f64::from(v) * 65535.).round() as u16))
        .collect();
    let geometry = dataset.flat.then(|| {
        SourceGeometry::new([0, 0, dataset.size[0], dataset.size[1]], dataset.size).unwrap()
    });
    let float_source =
        ProcessingSource::new_continuous(&gpu.device, &dataset.light, dataset.matrix, geometry)
            .unwrap();
    let integer_source = fits_rgb16
        .then(|| ProcessingSource::new(&gpu.device, &codes16, dataset.matrix, geometry).unwrap());
    let rounded: Vec<_> = dataset.light.iter().map(|&p| quantized(p, 0)).collect();
    let rounded_float_source =
        ProcessingSource::new_continuous(&gpu.device, &rounded, dataset.matrix, geometry).unwrap();
    let gain = if dataset.flat {
        DVec3::new(0.9, 1.1, 1.05)
    } else {
        DVec3::ONE
    };
    let nodes = if dataset.spatial {
        [
            DVec3::new(0.8, 1.1, 0.9),
            DVec3::new(1.2, 0.9, 1.1),
            DVec3::new(0.9, 0.85, 1.15),
            DVec3::new(1.1, 1.15, 0.85),
        ]
    } else {
        [gain; 4]
    };
    // The spatial field has unity gain at its centre, where the film base is measured.
    // The constant field separately controls scale invariance and corrected-path timing.
    let reference_gain = if dataset.spatial { DVec3::ONE } else { gain };
    let calibration = dataset.calibration.map(|cal| Calibration {
        dmin: cal.dmin * reference_gain,
    });
    let gain_at = |index: usize| {
        if !dataset.spatial {
            return gain;
        }
        let u = (index % dataset.size[0] as usize) as f64 / dataset.size[0] as f64
            + 0.5 / dataset.size[0] as f64;
        let v = (index / dataset.size[0] as usize) as f64 / dataset.size[1] as f64
            + 0.5 / dataset.size[1] as f64;
        (nodes[0] * (1. - u) + nodes[1] * u) * (1. - v) + (nodes[2] * (1. - u) + nodes[3] * u) * v
    };
    let field = if dataset.flat {
        Some(Arc::new(
            GpuFlatField::new(
                &gpu.device,
                Arc::new(
                    FlatField::from_nodes(
                        [0, 0, dataset.size[0], dataset.size[1]],
                        [2, 2],
                        nodes.to_vec(),
                    )
                    .unwrap(),
                ),
            )
            .unwrap(),
        ))
    } else {
        None
    };
    let output = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("precision timing output"),
        size: dataset.light.len() as u64 * 16,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let fractional = dataset
        .light
        .iter()
        .filter(|&&p| quantized(p, 0) != p)
        .count();
    let white_changes = dataset
        .light
        .iter()
        .filter(|p| {
            p[..3]
                .iter()
                .any(|&v| v < 1. && (f64::from(v) * 65535.).round() >= 65535.)
        })
        .count();
    println!(
        "precision source={} pixels={} fractional={} white_crossings={} fits_rgb16={fits_rgb16} gpu_source_bytes=f32:{},u16:{:?}",
        dataset.label,
        dataset.light.len(),
        fractional,
        white_changes,
        float_source.byte_len(),
        integer_source.as_ref().map(ProcessingSource::byte_len)
    );
    let exposures: &[f64] = if dataset.calibration.is_some() {
        &[0., 2., 4., 8.]
    } else {
        &[0., 2., 4.]
    };
    for &exposure in exposures {
        let roll = FilmBaseline::default();
        let photo = GradeSettings {
            exposure,
            ..Default::default()
        };
        let pipeline = calibration.map(|cal| {
            antitone::grade::GradingSnapshot::new(vec![
                antitone::adjustment_layers::AdjustmentLayer::global(photo),
            ])
            .and_then(|layers| {
                antitone::adjustment_layers::AdjustmentLayerPipeline::new(
                    cal,
                    roll,
                    layers,
                    dataset.matrix,
                )
            })
            .unwrap()
        });
        let evaluate = |i, p| match &pipeline {
            Some(pipeline) => pipeline.apply(camera(p) * gain_at(i), [0, 0]).unwrap().rgb,
            None => dataset.matrix * camera(p) * exposure.exp2(),
        };
        let reference: Vec<_> = dataset
            .light
            .iter()
            .enumerate()
            .map(|(i, &p)| evaluate(i, p))
            .collect();
        let reference_render = renderer.render(&reference).unwrap();
        let encoded = |rgb: glam::Vec3| rgb.to_array().map(|v| target.encode(v as f64).unwrap());
        let reference_encoded: Vec<_> = reference_render.into_iter().map(encoded).collect();
        if exposure == 0. || exposure == 8. {
            ppm(
                &output_dir.join(format!("{}-ev{exposure}-f32.ppm", dataset.label)),
                dataset.size,
                &reference_encoded,
            );
        }
        for bits in [0, 8] {
            let candidate: Vec<_> = dataset
                .light
                .iter()
                .enumerate()
                .map(|(i, &p)| evaluate(i, quantized(p, bits)))
                .collect();
            let rendered = renderer.render(&candidate).unwrap();
            let encoded_candidate: Vec<_> = rendered.into_iter().map(encoded).collect();
            let mut errors = Vec::new();
            let mut ap1_max = 0f64;
            let mut camera_max = 0f64;
            let mut worst = (0usize, 0f64);
            let mut changed8 = 0usize;
            let mut changed8_max = 0f64;
            for (i, p) in dataset.light.iter().enumerate() {
                ap1_max = ap1_max.max((candidate[i] - reference[i]).abs().max_element());
                let q = quantized(*p, bits);
                for c in 0..3 {
                    let error = (encoded_candidate[i][c] - reference_encoded[i][c]).abs() * 65535.;
                    errors.push(error);
                    if error > worst.1 {
                        worst = (i, error);
                    }
                    let quant8 = ((encoded_candidate[i][c] * 255.).round()
                        - (reference_encoded[i][c] * 255.).round())
                    .abs();
                    changed8 += usize::from(quant8 != 0.);
                    changed8_max = changed8_max.max(quant8);
                    camera_max = camera_max.max(f64::from((p[c] - q[c]).abs()) * 65535.);
                }
            }
            assert!(!errors.is_empty());
            errors.sort_by(f64::total_cmp);
            let max = *errors.last().unwrap();
            let p99 = errors[(errors.len() - 1) * 99 / 100];
            let p999 = errors[(errors.len() - 1) * 999 / 1000];
            let rms = (errors.iter().map(|v| v * v).sum::<f64>() / errors.len() as f64).sqrt();
            let above1 = errors.iter().filter(|&&v| v > 1.).count();
            let above8bit = errors.iter().filter(|&&v| v > 257.).count();
            let name = match (fits_rgb16, bits) {
                (true, 0) => "rgb16",
                (true, _) => "q16_8",
                (false, 0) => "whole-code",
                (false, _) => "code-q8",
            };
            println!(
                "precision image={} ev={exposure} storage={name} camera_max_code={camera_max:.9} ap1_max_abs={ap1_max:.9e} display_rgb16_rms={rms:.6} p99={p99:.6} p999={p999:.6} max={max:.6} above1={above1}/{} above_one_8bit={above8bit}",
                dataset.label,
                errors.len()
            );
            writeln!(csv, "{},{exposure},{name},{camera_max},{ap1_max},{rms},{p99},{p999},{max},{above1},{above8bit},{}", dataset.label, errors.len()).unwrap();
            println!(
                "precision outlier={} ev={exposure} storage={name} pixel={} input={:?} ap1_f32={:?} ap1_candidate={:?} encoded_f32={:?} encoded_candidate={:?} quantized8_changed={changed8}/{} quantized8_max_difference={changed8_max}",
                dataset.label,
                worst.0,
                dataset.light[worst.0],
                reference[worst.0],
                candidate[worst.0],
                reference_encoded[worst.0],
                encoded_candidate[worst.0],
                errors.len()
            );
            if bits == 0 && (exposure == 0. || exposure == 8.) {
                ppm(
                    &output_dir.join(format!("{}-ev{exposure}-{name}.ppm", dataset.label)),
                    dataset.size,
                    &encoded_candidate,
                );
                let difference: Vec<_> = reference_encoded
                    .iter()
                    .zip(&encoded_candidate)
                    .map(|(a, b)| std::array::from_fn(|c| ((a[c] - b[c]).abs() * 32.).min(1.)))
                    .collect();
                ppm(
                    &output_dir.join(format!("{}-ev{exposure}-difference-x32.ppm", dataset.label)),
                    dataset.size,
                    &difference,
                );
            }
        }
        let parameters = match calibration {
            Some(cal) => antitone::grade::GradingSnapshot::new(vec![
                antitone::adjustment_layers::AdjustmentLayer::global(photo),
            ])
            .and_then(|snapshot| {
                antitone::photographic::test_inputs::AuthoredPhotograph::new(
                    &gpu.device.limits(),
                    cal,
                    roll,
                    snapshot,
                    dataset.matrix,
                    [0, 0, dataset.size[0], dataset.size[1]].into(),
                )
            })
            .map(|grade| ProcessingCase::Layers(grade.with_flat_field(field.clone()))),
            None => ProcessingParameters::source_inspection(exposure)
                .map(|parameters| ProcessingCase::Source(parameters, field.clone())),
        };
        match parameters {
            Ok(parameters) => {
                let mut sources = vec![("f32-fractional", &float_source)];
                if let Some(integer) = &integer_source {
                    sources.push(("u16-packed", integer));
                }
                sources.push(("f32-rounded", &rounded_float_source));
                benchmark(gpu, dataset, &output, &parameters, &sources, exposure);
                gpu.validate(&float_source, &output, &parameters, &reference);
                let rounded_reference: Vec<_> = dataset
                    .light
                    .iter()
                    .enumerate()
                    .map(|(i, &p)| evaluate(i, quantized(p, 0)))
                    .collect();
                if let Some(integer) = &integer_source {
                    gpu.validate(integer, &output, &parameters, &rounded_reference);
                }
                gpu.validate(
                    &rounded_float_source,
                    &output,
                    &parameters,
                    &rounded_reference,
                );
            }
            Err(error) => println!(
                "precision gpu={} ev={exposure} unsupported={error}",
                dataset.label
            ),
        }
    }
}

#[test]
fn rgb16_rounding_adds_a_half_code_bound_but_changes_fractional_samples() {
    let dataset = synthetic(false);
    let mut changed = 0;
    for p in dataset.light {
        let q = quantized(p, 0);
        for c in 0..3 {
            let code = f64::from(p[c]) * 65535.;
            let rounded = (f64::from(q[c]) * 65535.).round();
            assert!((code - rounded).abs() <= 0.5);
            assert_eq!(q[c], (rounded / 65535.) as f32);
            changed += usize::from(p[c] != q[c]);
        }
    }
    assert!(changed > 0);
}

#[test]
#[ignore = "bounded read-only f32/RGB16 storage study; requires supplied RAW samples and OCIO; run in release"]
fn supplied_raw_storage_precision_study() {
    let root =
        PathBuf::from(std::env::var_os("ANTITONE_RAW_SAMPLES").expect("set ANTITONE_RAW_SAMPLES"));
    let output_dir = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../.cache/lens-precision"
    ));
    fs::create_dir_all(&output_dir).unwrap();
    let mut csv = fs::File::create(output_dir.join("metrics.csv")).unwrap();
    writeln!(csv, "dataset,ev,storage,camera_max_code,ap1_max_abs,display16_rms,display16_p99,display16_p999,display16_max,above1,above_one_8bit,channels").unwrap();
    let gpu = pollster::block_on(Gpu::new());
    for dataset in [synthetic(false), synthetic(true)] {
        report(&dataset, &gpu, &output_dir, &mut csv);
    }
    let profiles: Vec<_> = ["DSC00638.ARW", "DSC00632.ARW"]
        .into_iter()
        .map(|name| {
            let header = capture::inspect(&root.join("non-scans").join(name)).unwrap();
            let [Correction::Radial(lens)] = header.corrections.reconstructed.as_slice() else {
                panic!("expected Sony optical correction for {name}");
            };
            // Reframe the same per-channel sampling map on the film capture.
            let (distortion, ca): (Vec<_>, Vec<_>) = lens
                .scale_knots()
                .map(|s| (s.y, glam::DVec2::new(s.x, s.z) / s.y))
                .unzip();
            api::lens::EmbeddedLensProfile::from_knots(&distortion, &ca, &[]).unwrap()
        })
        .collect();
    let (train, calibration) = crate::raw_test_support::train_raw::load(&gpu.context, &gpu.queue);
    println!(
        "precision real_film_calibration={calibration:?}; adapted-lens scans have no usable profile: borrowed Sony warps below are diagnostic resampling only, not calibrated lens correction"
    );
    for (i, profile) in profiles.iter().enumerate() {
        let geometry = EmbeddedLensGeometry::new(profile.clone(), train.area()).unwrap();
        for tile in [false, true] {
            let label = format!(
                "film-train-borrowed{}-{}",
                if i == 0 { 24 } else { 70 },
                if tile { "detail" } else { "global" }
            );
            let mut data = sample(
                &gpu,
                &train,
                Some(&geometry),
                tile,
                &label,
                Some(calibration),
            );
            report(&data, &gpu, &output_dir, &mut csv);
            if i == 0 {
                data.flat = true;
                data.label.push_str("-flat");
                report(&data, &gpu, &output_dir, &mut csv);
                data.spatial = true;
                data.label.push_str("-spatial");
                report(&data, &gpu, &output_dir, &mut csv);
            }
        }
    }
    drop(train);
    let dense = CapturedSource::open(&root.join("DSC04378.ARW")).unwrap();
    let geometry = EmbeddedLensGeometry::new(profiles[0].clone(), dense.area()).unwrap();
    for tile in [false, true] {
        let mut data = sample(
            &gpu,
            &dense,
            Some(&geometry),
            tile,
            if tile {
                "film-dmax-borrowed24-detail"
            } else {
                "film-dmax-borrowed24-global"
            },
            Some(calibration),
        );
        report(&data, &gpu, &output_dir, &mut csv);
        if tile {
            data.flat = true;
            data.spatial = true;
            data.label.push_str("-flat-spatial");
            report(&data, &gpu, &output_dir, &mut csv);
        }
    }
    drop(dense);
    for name in ["DSC00638", "DSC00632", "DSC00666", "DSC00635"] {
        let scan =
            CapturedSource::open(&root.join("non-scans").join(format!("{name}.ARW"))).unwrap();
        report(
            &sample(&gpu, &scan, None, false, name, None),
            &gpu,
            &output_dir,
            &mut csv,
        );
    }
    println!("precision results={}", output_dir.display());
}
