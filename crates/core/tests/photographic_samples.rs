//! Read-only photographic evidence through the production export engine and scalar/OCIO model.
#![cfg(all(
    feature = "raw",
    feature = "gpu",
    feature = "export",
    feature = "ocio-reference",
    target_os = "macos"
))]

#[path = "../../../tests/support/output.rs"]
mod authored_export;
#[path = "../../../tests/support/ocio.rs"]
mod ocio;
#[path = "../../../tests/support/reference_export.rs"]
mod reference_export;
#[path = "../../../tests/support/render_fixture.rs"]
mod render_fixture;
use antitone as api;
use antitone::grade::GradeSettings;
use antitone::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage, AdjustmentLayerPipeline},
    crop::Crop,
    export::Overwrite,
    flat_field::FlatField,
    geometry::{Composition, SourcePoint, SourceRegion},
    grade::GradingSnapshot,
    photographic::stages::flat_field::GpuFlatField,
    processing::{FilmBaseline, InputSettings},
    rendering::OutputTarget,
    scan::DevelopedSource,
};
use authored_export::{Format, Request};
use glam::DVec3;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};
use tiff::decoder::{Decoder, DecodingResult};
#[path = "../../../tests/support/train_raw.rs"]
mod train_raw;

fn read(path: &Path) -> ([u32; 2], Vec<u16>) {
    let mut decoder = Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
    let (w, h) = decoder.dimensions().unwrap();
    let DecodingResult::U16(pixels) = decoder.read_image().unwrap() else {
        panic!("not RGB16")
    };
    ([w, h], pixels)
}

fn output_directory(name: &str) -> PathBuf {
    let root = PathBuf::from(
        std::env::var_os("ANTITONE_PHOTO_OUTPUT").expect("set fresh ANTITONE_PHOTO_OUTPUT"),
    );
    assert!(root.is_absolute());
    std::fs::create_dir_all(&root).unwrap();
    let output = root.join(name);
    std::fs::create_dir(&output).unwrap();
    output
}

#[test]
#[ignore = "private read-only RAW; writes saturation/Vibrance comparisons with and without Reproduction"]
fn saturation_vibrance_with_film_paper_samples() {
    let output = output_directory("colourfulness");
    let (scan, calibration) = train_raw::load();
    let area = SourceRegion::from([
        scan.area().x,
        scan.area().y,
        scan.area().width,
        scan.area().height,
    ]);
    let composition = Composition::with_crop(
        area,
        Default::default(),
        Default::default(),
        Some(Crop::from_region(SourceRegion {
            x: area.x + area.width / 2 - 512,
            y: area.y + area.height / 2 - 384,
            width: 1024,
            height: 768,
        })),
    )
    .unwrap();
    let (device, queue, renderer) = pollster::block_on(async {
        let adapter = antitone::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        let (device, queue) =
            antitone::gpu::submission::request_device(&adapter, &Default::default())
                .await
                .unwrap();
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        (device, queue, renderer)
    });
    let paper = std::sync::Arc::new(
        antitone::colour_treatments::reproduction::Selection::from(
            antitone::colour_treatments::spektrafilm::Selection {
                negative: None,
                paper: Default::default(),
            },
        )
        .bake(65, &std::sync::atomic::AtomicBool::new(false))
        .unwrap(),
    );
    for (look, asset) in [("bypass", None), ("paper", Some(paper))] {
        let mut baseline: Option<Vec<u16>> = None;
        for (label, saturation, vibrance) in [
            ("baseline", 1., 0.),
            ("saturation", 1.4, 0.),
            ("vibrance", 1., 1.),
            ("mute", 1., -1.),
            ("mixed", 0.7, 1.),
        ] {
            let path = output.join(format!("{look}-{label}.tif"));
            authored_export::write(
                &renderer,
                &device,
                &queue,
                Request {
                    source: &scan,
                    reference_ev: None,
                    field: None,
                    input: InputSettings::negative(calibration),
                    baseline: FilmBaseline {
                        exposure: 2.,
                        ..Default::default()
                    },
                    grade: GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
                        saturation: antitone::grade::SaturationSettings {
                            amount: saturation,
                            vibrance,
                        },
                        ..Default::default()
                    })])
                    .unwrap(),
                    repairs: &[],
                    composition,
                    format: Format::Tiff(OutputTarget::Srgb),
                    luts: antitone::colour_treatments::LutChain {
                        reproduction: asset.clone(),
                        ..Default::default()
                    },
                    calculation: None,
                },
                &path,
                Overwrite::Refuse,
            )
            .unwrap();
            let (_, pixels) = read(&path);
            if let Some(baseline) = &baseline {
                let difference = pixels
                    .iter()
                    .zip(baseline)
                    .map(|(a, b)| a.abs_diff(*b) as f64)
                    .sum::<f64>()
                    / pixels.len() as f64;
                assert!(
                    difference > 1.,
                    "sample must distinguish {look}-{label} from identity"
                );
                println!("{look}-{label}: mean absolute RGB16 change {difference:.2}");
            } else {
                baseline = Some(pixels);
            }
        }
    }
}

#[test]
#[ignore = "private read-only RAWs; writes paired photographic TIFFs into a fresh cache directory"]
fn photographic_tiff_pairs() {
    let root =
        PathBuf::from(std::env::var_os("ANTITONE_RAW_SAMPLES").expect("set ANTITONE_RAW_SAMPLES"));
    assert!(root.is_absolute());
    let output = output_directory("paired");
    let (train, calibration) = train_raw::load();
    let wb = train.white_balance();
    drop(train);
    let (device, queue, renderer) = pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) =
            antitone::gpu::submission::request_device(&adapter, &Default::default())
                .await
                .unwrap();
        let start = Instant::now();
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        println!(
            "photographic renderer_initialization_ms={:.3} adapter={:?}",
            start.elapsed().as_secs_f64() * 1000.,
            adapter.get_info()
        );
        (device, queue, renderer)
    });
    for (name, fraction) in [
        ("DSC04520.ARW", 0.25),
        ("DSC04522.ARW", 0.5),
        ("DSC04524.ARW", 0.75),
    ] {
        let scan = DevelopedSource::open_fixture(&root.join(name), Some(wb)).unwrap();
        let area = SourceRegion::from([
            scan.area().x,
            scan.area().y,
            scan.area().width,
            scan.area().height,
        ]);
        let region = SourceRegion {
            x: area.x + ((area.width - 512) as f64 * fraction) as u32,
            y: area.y + (area.height - 384) / 2,
            width: 512,
            height: 384,
        };
        let composition = Composition::with_crop(
            area,
            Default::default(),
            Default::default(),
            Some(Crop::from_region(region)),
        )
        .unwrap();
        for corrected in [false, true] {
            let field = corrected.then(|| {
                Arc::new(
                    FlatField::from_nodes(
                        [area.x, area.y, area.width, area.height],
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
            let gpu_field = field
                .clone()
                .map(|f| Arc::new(GpuFlatField::new(&device, f).unwrap()));
            let input = InputSettings::negative((calibration).validate().unwrap());
            for (edited, colour, vibrance) in [
                ("none", 0., 0.),
                ("rgb", 0., 0.),
                ("preserve", 1., 1.),
                ("mixed", 0.5, 0.5),
            ] {
                let photo = if edited != "none" {
                    GradeSettings {
                        exposure: 2.,
                        wb: antitone::color::Balance {
                            warmth: 0.15,
                            tint: -0.1,
                        },
                        tone: antitone::grade::ToneSettings {
                            contrast: 0.8,
                            preserve_colour: colour,
                            ..Default::default()
                        },
                        saturation: antitone::grade::SaturationSettings {
                            amount: 1.2,
                            vibrance,
                        },
                    }
                } else {
                    GradeSettings::default()
                };
                let layers = if edited != "none" {
                    vec![AdjustmentLayer {
                        mask: AdjustmentLayerCoverage::Linear {
                            start: SourcePoint([region.x as f64, region.y as f64]),
                            end: SourcePoint([
                                (region.x + region.width) as f64,
                                (region.y + region.height) as f64,
                            ]),
                        },
                        grade: GradeSettings {
                            exposure: -0.5,
                            wb: antitone::color::Balance {
                                warmth: -0.1,
                                tint: 0.05,
                            },
                            tone: antitone::grade::ToneSettings {
                                contrast: 1.1,
                                preserve_colour: colour,
                                ..Default::default()
                            },
                            saturation: antitone::grade::SaturationSettings {
                                amount: 0.9,
                                vibrance,
                            },
                        },
                        enabled: true,
                        invert: false,
                        strength: 0.7,
                    }]
                } else {
                    vec![]
                };
                let grade = GradingSnapshot::new(
                    std::iter::once(antitone::adjustment_layers::AdjustmentLayer::global(photo))
                        .chain(layers)
                        .collect(),
                )
                .unwrap();
                let roll = FilmBaseline::default();
                let pipeline =
                    AdjustmentLayerPipeline::new(&input, roll, grade.clone(), scan.camera_to_ap1())
                        .unwrap();
                for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                    let label = format!("{name}-{corrected}-{edited}-{target:?}");
                    let gpu_path = output.join(format!("{label}-f32.tif"));
                    let reference_path = output.join(format!("{label}-scalar.tif"));
                    let start = Instant::now();
                    authored_export::write(
                        &renderer,
                        &device,
                        &queue,
                        Request {
                            source: &scan,
                            reference_ev: None,
                            field: gpu_field.clone(),
                            input: input.clone(),
                            baseline: roll,
                            grade: grade.clone(),
                            repairs: &[],
                            composition,
                            calculation: None,
                            format: Format::Tiff(target),
                            luts: Default::default(),
                        },
                        &gpu_path,
                        Overwrite::Refuse,
                    )
                    .unwrap();
                    let gpu_ms = start.elapsed().as_secs_f64() * 1000.;
                    crate::reference_export::tiff_composed(
                        &reference_path,
                        composition,
                        target,
                        Overwrite::Refuse,
                        |x, y| {
                            let camera = antitone::flat_field::sample_camera_light(
                                &scan,
                                field.as_deref(),
                                [x, y],
                            )?;
                            pipeline.apply(camera, [x, y]).map(|p| p.rgb)
                        },
                    )
                    .unwrap();
                    let (dimensions, actual) = read(&gpu_path);
                    let (reference_dimensions, expected) = read(&reference_path);
                    assert_eq!(dimensions, [512, 384]);
                    assert_eq!(dimensions, reference_dimensions);
                    assert_eq!(actual.len(), expected.len());
                    assert!(
                        expected.iter().min() != expected.iter().max(),
                        "uniform fixture {label}"
                    );
                    let mut errors: Vec<_> = actual
                        .iter()
                        .zip(&expected)
                        .map(|(a, b)| a.abs_diff(*b))
                        .collect();
                    errors.sort_unstable();
                    let mean =
                        errors.iter().map(|v| f64::from(*v)).sum::<f64>() / errors.len() as f64;
                    println!(
                        "photographic case={label} gpu_ms={gpu_ms:.3} rgb16_mean={mean:.6} p99={} maximum={} above_one_8bit_code={} interior_reference_channels={}/{}",
                        errors[errors.len() * 99 / 100],
                        errors.last().unwrap(),
                        errors.iter().filter(|v| **v > 257).count(),
                        expected.iter().filter(|v| **v > 257 && **v < 65278).count(),
                        expected.len()
                    );
                }
            }
        }
    }
}
