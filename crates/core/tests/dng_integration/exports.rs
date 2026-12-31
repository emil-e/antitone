use super::*;
use authored_export::{Format, Request};
#[path = "../../../../tests/support/working_precision.rs"]
mod working_precision;
use antitone::{
    adjustment_layers::AdjustmentLayerPipeline,
    export::{ExrPrecision, Overwrite},
    processing::{Calibration, InputSettings},
    rendering::OutputTarget,
};
use tiff::decoder::{Decoder, DecodingResult};

fn tiff_pixels(path: &Path) -> Vec<u16> {
    let mut decoder = Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
    let DecodingResult::U16(values) = decoder.read_image().unwrap() else {
        panic!("expected RGB16 TIFF")
    };
    values
}

#[test]
fn cold_sdk_project_exports_reopen_as_scalar_corresponding_tiff_and_ap0_exr() {
    let mut fixture = Fixture {
        marker: Some((24, 24, 65)),
        ..Default::default()
    };
    fixture.lists[1].push(Opcode::gain(0.5, 1));
    let file = fixture.write();
    let header = capture::inspect(file.path()).unwrap();
    let calibration = Calibration {
        dmin: DVec3::splat(0.75),
    };
    let mut project = Project {
        input: InputSettings::negative(calibration),
        ..Project::default()
    };
    let id = project.add_photo(record(file.path())).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let project_path = directory.path().join("sdk.antitone");
    project.save(&project_path, Save::New).unwrap();
    let loaded = Project::load(&project_path).unwrap();
    serde_json::to_value(&loaded).unwrap();
    let photo = loaded.photo(id).unwrap();
    let antitone::project::Source::Capture(capture) = &photo.source;
    let scan = LoadedCapture::open(&capture.path).unwrap();
    assert_eq!(CaptureInfo::from(&header), *scan.info());
    let (device, queue) = test_device();
    let renderer =
        pollster::block_on(crate::render_fixture::RenderFixture::new(&device, &queue)).unwrap();
    let camera = CameraReference::new(&scan, renderer.evaluation(), &queue).unwrap();
    // One red site (24,24) is one code above black, then halved by list 2.
    // The active origin is (6,4); test the measured channel, independently
    // of how the neighbouring sites are reconstructed.
    let area = scan.area();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let channel = [0, 1, 1, 2][((y % 2) * 2 + x % 2) as usize];
            let signal = if [x, y] == [18, 20] {
                1.
            } else {
                f64::from(fixture.signal[channel])
            };
            let actual = camera.sample([x, y]).unwrap();
            assert_eq!(
                actual[channel],
                0.5 * signal / 4096.,
                "measured site ({x}, {y})"
            );
        }
    }

    let calibration = loaded.calibration().unwrap().unwrap();
    let recipe = loaded.image_recipe_for_capture(id, &scan, None).unwrap();
    let composition = recipe.composition;
    let grade = recipe.grade;
    let oracle_input = InputSettings::negative(calibration);
    let oracle = AdjustmentLayerPipeline::new(
        oracle_input,
        recipe.baseline,
        grade.clone(),
        scan.info().transforms.unity,
    )
    .unwrap();
    let expected_pixel = |x, y| oracle.apply(camera.sample([x, y])?, [x, y]).map(|p| p.rgb);
    for (extension, format) in [
        ("tif", Format::Tiff(OutputTarget::Srgb)),
        ("exr", Format::Exr(ExrPrecision::Full)),
    ] {
        let actual_path = directory.path().join(format!("gpu.{extension}"));
        let expected_path = directory.path().join(format!("scalar.{extension}"));
        authored_export::write(
            &renderer,
            &device,
            &queue,
            Request {
                source: &scan,
                reference_ev: None,
                field: None,
                input: InputSettings::negative(calibration),
                baseline: recipe.baseline,
                grade: grade.clone(),
                repairs: &[],
                composition,
                calculation: None,
                format,
                luts: Default::default(),
            },
            &actual_path,
            Overwrite::Refuse,
        )
        .unwrap();
        match format {
            Format::Tiff(target) => {
                crate::reference_export::tiff_composed(
                    &expected_path,
                    composition,
                    target,
                    Overwrite::Refuse,
                    expected_pixel,
                )
                .unwrap();
                let actual = tiff_pixels(&actual_path);
                let expected = tiff_pixels(&expected_path);
                assert_eq!(actual.len(), expected.len());
                assert!(actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 1));
            }
            Format::Exr(precision) => {
                use exr::prelude::*;
                crate::reference_export::exr_composed(
                    &expected_path,
                    composition,
                    precision,
                    Overwrite::Refuse,
                    expected_pixel,
                )
                .unwrap();
                let actual = read_first_flat_layer_from_file(&actual_path).unwrap();
                let expected = read_first_flat_layer_from_file(&expected_path).unwrap();
                assert_eq!(actual.layer_data.size, expected.layer_data.size);
                assert!(actual.attributes.chromaticities.is_some());
                assert_eq!(
                    actual.attributes.chromaticities,
                    expected.attributes.chromaticities
                );
                assert_eq!(actual.layer_data.channel_data.list.len(), 3);
                for (a, b) in actual
                    .layer_data
                    .channel_data
                    .list
                    .iter()
                    .zip(&expected.layer_data.channel_data.list)
                {
                    assert_eq!(a.name, b.name);
                    let (FlatSamples::F32(actual), FlatSamples::F32(expected)) =
                        (&a.sample_data, &b.sample_data)
                    else {
                        panic!("expected full-precision scene-linear AP0")
                    };
                    assert_eq!(actual.len(), expected.len());
                    for (a, b) in actual.iter().zip(expected) {
                        let expected = f64::from(*b);
                        assert!(
                            (f64::from(*a) - expected).abs()
                                <= working_precision::allowance(expected)
                                    + f64::from(f32::EPSILON) * expected.abs()
                        );
                    }
                }
            }
        }
    }
}
