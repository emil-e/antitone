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
#[path = "../../../tests/support/working_precision.rs"]
mod working_precision;

use antitone::grade::GradeSettings;
use antitone::{
    adjustment_layers::AdjustmentLayerPipeline,
    colour_treatments::{Lut3D, LutAsset, LutChain},
    export::{ExrPrecision, Overwrite},
    geometry::{Composition, Orientation},
    grade::GradingSnapshot,
    processing::{Calibration, FilmBaseline, InputSettings},
    rendering::OutputTarget,
    scan::{CameraReference, CapturedSource},
};
use authored_export::{Format, Request};
use glam::DVec3;
use std::{path::Path, sync::Arc};

fn context() -> (
    wgpu::Device,
    antitone::gpu::submission::Queue,
    Arc<crate::render_fixture::RenderFixture>,
) {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) =
            antitone::gpu::submission::request_device(&adapter, &Default::default())
                .await
                .unwrap();
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        (device, queue, renderer)
    })
}

fn fixture<'a>(
    renderer: &'a render_fixture::RenderFixture,
    queue: &'a antitone::gpu::submission::Queue,
) -> (
    Arc<CapturedSource>,
    CameraReference<'a>,
    Calibration,
    FilmBaseline,
    GradingSnapshot,
    Composition,
) {
    let scan = CapturedSource::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let camera = CameraReference::new(&scan, renderer.evaluation(), queue).unwrap();
    // Use the developed film-base plateau. The nominal 3000/4031 ratio exceeds
    // the f32 sample slightly, creating spurious density in scalar inversion.
    let calibration = Calibration {
        dmin: camera.sample([24, 24]).unwrap(),
    };
    let grade = GradingSnapshot::new(vec![antitone::adjustment_layers::AdjustmentLayer::global(
        GradeSettings::default(),
    )])
    .unwrap();
    let composition =
        Composition::new(scan.area(), Orientation::default(), Orientation::default()).unwrap();
    (
        scan,
        camera,
        calibration,
        FilmBaseline::default(),
        grade,
        composition,
    )
}

fn cube(
    name: &str,
    minimum: [f32; 3],
    maximum: [f32; 3],
    map: impl Fn([f32; 3]) -> [f32; 3],
) -> Arc<LutAsset> {
    let mut nodes = vec![];
    for b in [minimum[2], maximum[2]] {
        for g in [minimum[1], maximum[1]] {
            for r in [minimum[0], maximum[0]] {
                nodes.push(map([r, g, b]));
            }
        }
    }
    Arc::new(LutAsset::new(
        name.into(),
        Arc::new(Lut3D::new(2, minimum, maximum, nodes).unwrap()),
    ))
}

fn look(minimum: [f32; 3], maximum: [f32; 3]) -> Arc<LutAsset> {
    cube("Test scene look", minimum, maximum, |v| v.map(|c| c + 0.02))
}

fn repairs(
    scan: &CapturedSource,
    renderer: &crate::render_fixture::RenderFixture,
    queue: &antitone::gpu::submission::Queue,
    calibration: Calibration,
) -> (
    Vec<antitone::repair::Repair>,
    Vec<Arc<antitone::repair::EvaluatedRepair>>,
) {
    use antitone::repair::{Repair, RepairId, RepairMask, RepairOrigin};
    let repair = Repair {
        id: RepairId(1),
        origin: RepairOrigin::Manual,
        mask: RepairMask::new([126, 62], [5, 5], vec![true; 25]).unwrap(),
        offset: [-64, 0],
    };
    let input = InputSettings::negative(calibration.validate().unwrap());
    let evaluated = vec![Arc::new(
        antitone::repair_source::evaluate(
            &antitone::scan::ImageSource::new(
                scan,
                input,
                None,
                None,
                renderer.evaluation(),
                queue,
            )
            .unwrap(),
            &repair,
        )
        .unwrap(),
    )];
    (vec![repair], evaluated)
}

fn graded_pixel(
    camera: &CameraReference<'_>,
    pipeline: &AdjustmentLayerPipeline,
    repairs: &[Arc<antitone::repair::EvaluatedRepair>],
    point: [u32; 2],
) -> Result<DVec3, antitone::Error> {
    let pixel = if let Some(repair) = repairs.iter().find(|r| r.mask().contains(point)) {
        let neutral = antitone::processing::InvertedPixel {
            rgb: DVec3::from_array(repair.pixel(point, [0.; 3]).map(f64::from)),
        };
        pipeline.grade_neutral(neutral, point)?
    } else {
        pipeline.apply(camera.sample(point)?, point)?
    };
    Ok(pixel.rgb)
}

fn rgb16(path: &Path) -> Vec<u16> {
    let mut decoder = tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
    let tiff::decoder::DecodingResult::U16(values) = decoder.read_image().unwrap() else {
        panic!("not RGB16")
    };
    values
}
#[test]
fn tiff_applies_one_scene_look_before_each_selected_output_and_records_identity() {
    compare_tiff(false, look([-2.; 3], [2.; 3]));
}

#[test]
fn repaired_tiff_applies_the_scene_look_after_neutral_replacement_and_matches_scalar_ocio() {
    compare_tiff(true, look([-2.; 3], [2.; 3]));
}

#[test]
fn every_colour_medium_paper_only_tiff_matches_scalar_for_both_outputs_without_another_negative() {
    use antitone::colour_treatments::colour_film::{Model, Paper, Selection};
    for paper in Paper::all() {
        let selection = Selection {
            negative: None,
            paper,
        };
        let asset = Model::new(selection, &std::sync::atomic::AtomicBool::new(false))
            .unwrap()
            .bake(
                antitone::colour_treatments::authoring::DEFAULT_GRID,
                &std::sync::atomic::AtomicBool::new(false),
            )
            .unwrap();
        compare_tiff(false, Arc::new(asset));
    }
}

fn compare_tiff(repaired: bool, asset: Arc<LutAsset>) {
    let (device, queue, renderer) = context();
    let (scan, camera, calibration, roll, grade, composition) = fixture(&renderer, &queue);
    let (instructions, repairs) = if repaired {
        repairs(&scan, &renderer, &queue, calibration)
    } else {
        (vec![], vec![])
    };
    let pipeline = AdjustmentLayerPipeline::new(
        InputSettings::negative((calibration).validate().unwrap()),
        roll,
        grade.clone(),
        scan.info().transforms.unity,
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let actual = directory.path().join("gpu.tif");
        let expected = directory.path().join("cpu.tif");
        let bypass = directory.path().join("none.tif");
        for (path, selected) in [(&actual, Some(asset.clone())), (&bypass, None)] {
            authored_export::write(
                &renderer,
                &device,
                &queue,
                Request {
                    calculation: None,
                    source: &scan,
                    reference_ev: None,
                    field: None,
                    input: InputSettings::negative(calibration),
                    baseline: roll,
                    grade: grade.clone(),
                    composition,
                    format: Format::Tiff(target),
                    repairs: &instructions,
                    luts: selected.into(),
                },
                path,
                Overwrite::Confirmed,
            )
            .unwrap();
        }
        crate::reference_export::tiff_composed(
            &expected,
            composition,
            target,
            Overwrite::Confirmed,
            |x, y| {
                let value = graded_pixel(&camera, &pipeline, &repairs, [x, y])?;
                asset.lut().apply(value)
            },
        )
        .unwrap();
        let actual_values = rgb16(&actual);
        let expected_values = rgb16(&expected);
        assert!(
            actual_values
                .iter()
                .zip(&expected_values)
                .all(|(a, b)| a.abs_diff(*b) <= 1)
        );
        assert_ne!(actual_values, rgb16(&bypass));
    }
}

#[test]
fn half_and_full_exr_apply_the_lut_then_reproduction_in_working_rgb() {
    compare_exr(false);
}

#[test]
fn repaired_half_and_full_exr_apply_treatments_to_the_graded_replacement() {
    compare_exr(true);
}

fn compare_exr(repaired: bool) {
    let (device, queue, renderer) = context();
    let (scan, camera, calibration, roll, grade, composition) = fixture(&renderer, &queue);
    let (instructions, repairs) = if repaired {
        repairs(&scan, &renderer, &queue, calibration)
    } else {
        (vec![], vec![])
    };
    let pipeline = AdjustmentLayerPipeline::new(
        InputSettings::negative(calibration),
        roll,
        grade.clone(),
        scan.info().transforms.unity,
    )
    .unwrap();

    // On the logarithmic ACEScct branch this cube clamps AP1 to [1/32, 1]
    // and doubles red. Swapping afterwards moves that gain to green.
    let red = cube(
        "One stop of red",
        [(9.72 - 5.) / 17.52; 3],
        [9.72 / 17.52; 3],
        |[r, g, b]| [r + 1. / 17.52, g, b],
    );
    let swap = cube("Swap red and green", [0.; 3], [1.; 3], |[r, g, b]| {
        [g, r, b]
    });
    let treatments = LutChain {
        lut: Some(red),
        reproduction: Some(swap),
    };
    let [width, height] = composition.size();
    let ap0 = antitone::color::ap1_to_ap0();
    let mut plain = Vec::new();
    let mut treated = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let point = composition.source_pixel([x, y]).unwrap();
            let rgb = graded_pixel(&camera, &pipeline, &repairs, point).unwrap();
            plain.push(ap0 * rgb);
            let clipped = rgb.map(|v| v.clamp(1. / 32., 1.));
            treated.push(ap0 * DVec3::new(clipped.y, 2. * clipped.x, clipped.z));
        }
    }

    let directory = tempfile::tempdir().unwrap();
    for precision in [ExrPrecision::Half, ExrPrecision::Full] {
        for (name, luts, expected) in [
            ("plain", LutChain::default(), &plain),
            ("treated", treatments.clone(), &treated),
        ] {
            let path = directory.path().join(format!("{name}.exr"));
            authored_export::write(
                &renderer,
                &device,
                &queue,
                Request {
                    calculation: None,
                    source: &scan,
                    reference_ev: None,
                    field: None,
                    input: InputSettings::negative(calibration),
                    baseline: roll,
                    grade: grade.clone(),
                    composition,
                    format: Format::Exr(precision),
                    repairs: &instructions,
                    luts,
                },
                &path,
                Overwrite::Confirmed,
            )
            .unwrap();
            assert_exr(&path, composition.size(), precision, expected);
        }
    }
}

fn assert_exr(path: &Path, [width, height]: [u32; 2], precision: ExrPrecision, expected: &[DVec3]) {
    use exr::prelude::{FlatSamples, Vec2, read_first_flat_layer_from_file};

    let image = read_first_flat_layer_from_file(path).unwrap();
    assert_eq!(image.layer_data.size, Vec2(width as usize, height as usize));
    let chroma = image.attributes.chromaticities.unwrap();
    assert_eq!(chroma.white, Vec2(0.32168, 0.33767));
    assert_eq!(chroma.red, Vec2(0.7347, 0.2653));
    assert_eq!(chroma.green, Vec2(0., 1.));
    assert_eq!(chroma.blue, Vec2(0.0001, -0.077));
    assert_eq!(image.layer_data.channel_data.list.len(), 3);
    for channel in &image.layer_data.channel_data.list {
        let c = match channel.name.to_string().as_str() {
            "R" => 0,
            "G" => 1,
            "B" => 2,
            other => panic!("unexpected EXR channel {other}"),
        };
        assert_eq!(channel.sample_data.len(), expected.len());
        let epsilon = match (&channel.sample_data, precision) {
            (FlatSamples::F16(_), ExrPrecision::Half) => half::f16::EPSILON.to_f64(),
            (FlatSamples::F32(_), ExrPrecision::Full) => f64::from(f32::EPSILON),
            _ => panic!("wrong EXR precision"),
        };
        for (i, actual) in channel.sample_data.values_as_f32().enumerate() {
            let reference = expected[i][c];
            let tolerance =
                working_precision::allowance(reference) + epsilon * reference.abs() / 2.;
            assert!(
                (f64::from(actual) - reference).abs() <= tolerance,
                "{path:?} {precision:?} pixel {i} channel {c}: {actual} vs {reference}"
            );
        }
    }
}

#[test]
fn narrow_lut_renders_crop_and_full_image_and_invalid_settings_preserve_destination() {
    let (device, queue, renderer) = context();
    let (scan, camera, calibration, roll, grade, composition) = fixture(&renderer, &queue);
    let pipeline = AdjustmentLayerPipeline::new(
        InputSettings::negative((calibration).validate().unwrap()),
        roll,
        grade.clone(),
        scan.info().transforms.unity,
    )
    .unwrap();
    let [x, y] = [
        scan.area().x + scan.area().width / 2,
        scan.area().y + scan.area().height / 2,
    ];
    let scene = pipeline
        .apply(camera.sample([x, y]).unwrap(), [x, y])
        .unwrap()
        .rgb;
    let encoded = scene.to_array().map(|v| {
        if v <= 0.0078125 {
            10.5402377416545 * v + 0.0729055341958355
        } else {
            (v.log2() + 9.72) / 17.52
        }
    });
    let asset = look(
        encoded.map(|v| (v - 0.001) as f32),
        encoded.map(|v| (v + 0.001) as f32),
    );
    let crop = Composition::with_crop(
        scan.area(),
        Default::default(),
        Default::default(),
        Some(antitone::crop::Crop {
            center: [x as f64 + 0.5, y as f64 + 0.5],
            size: [1, 1],
            angle: 0.,
        }),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("crop.tif");
    authored_export::write(
        &renderer,
        &device,
        &queue,
        Request {
            calculation: None,
            source: &scan,
            reference_ev: None,
            field: None,
            input: InputSettings::negative(calibration),
            baseline: roll,
            grade: grade.clone(),
            composition: crop,
            repairs: &[],
            format: Format::Tiff(OutputTarget::Srgb),
            luts: (Some(asset.clone())).into(),
        },
        &path,
        Overwrite::Refuse,
    )
    .unwrap();
    assert_eq!(rgb16(&path).len(), 3);
    authored_export::write(
        &renderer,
        &device,
        &queue,
        Request {
            calculation: None,
            source: &scan,
            reference_ev: None,
            field: None,
            input: InputSettings::negative(calibration),
            baseline: roll,
            grade: grade.clone(),
            composition,
            repairs: &[],
            format: Format::Tiff(OutputTarget::Srgb),
            luts: (Some(asset.clone())).into(),
        },
        &path,
        Overwrite::Confirmed,
    )
    .unwrap();
    let expected = directory.path().join("reference.tif");
    crate::reference_export::tiff_composed(
        &expected,
        composition,
        OutputTarget::Srgb,
        Overwrite::Refuse,
        |x, y| {
            asset
                .lut()
                .apply(pipeline.apply(camera.sample([x, y])?, [x, y])?.rgb)
        },
    )
    .unwrap();
    assert!(
        rgb16(&path)
            .iter()
            .zip(rgb16(&expected))
            .all(|(a, b)| a.abs_diff(b) <= 1)
    );
    let original = std::fs::read(&path).unwrap();
    let invalid_calibration = Calibration { dmin: DVec3::ZERO };
    assert!(
        authored_export::write(
            &renderer,
            &device,
            &queue,
            Request {
                calculation: None,
                source: &scan,
                reference_ev: None,
                field: None,
                input: InputSettings::negative(invalid_calibration),
                baseline: roll,
                repairs: &[],
                grade,
                composition,
                format: Format::Tiff(OutputTarget::Srgb),
                luts: Some(asset).into()
            },
            &path,
            Overwrite::Confirmed
        )
        .is_err()
    );
    assert_eq!(std::fs::read(&path).unwrap(), original);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
}
