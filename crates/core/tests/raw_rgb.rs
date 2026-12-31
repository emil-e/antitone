#![cfg(feature = "raw")]
use antitone::raw::capture;
#[cfg(feature = "gpu")]
use antitone::{
    evaluation::Context,
    gpu::test_device,
    scan::{CameraReference, LoadedCapture},
};
#[cfg(feature = "gpu")]
use glam::DVec3;
use std::fs;

#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[cfg(all(feature = "gpu", feature = "export", feature = "project"))]
#[path = "../../../tests/support/output.rs"]
mod output;
#[cfg(all(feature = "gpu", feature = "export", feature = "project"))]
#[path = "../../../tests/support/render_fixture.rs"]
mod render_fixture;
#[path = "../../../tests/support/sony_ycc_fixture.rs"]
mod sony_ycc;

#[cfg(feature = "gpu")]
fn recorded_light(y: u16) -> f64 {
    // Neutral Cb/Cr gives identical decoder codes, with black 1024 and white 17536.
    f64::from(y - 1024) / (17536. - 1024.)
}

#[cfg(feature = "gpu")]
#[test]
fn prebalanced_rgb_removes_the_applied_gains_once_before_optional_shading() {
    let (device, queue) = test_device();
    let context = Context::new(&device, Default::default());
    for shading in [false, true] {
        let file = sony_ycc::source_with_profile(Some([2048, 1024, 1536]), shading);
        let original = fs::read(file.path()).unwrap();
        let scan = LoadedCapture::open(file.path()).unwrap();
        let capture = scan.raw();
        assert!(matches!(capture.samples(), capture::Samples::CameraRgb(_)));
        assert_eq!(capture.calibration().applied_balance, Some([2., 1., 1.5]));
        assert_eq!(scan.area(), [0, 0, 128, 64].into());
        let camera = CameraReference::new(&scan, &context, &queue).unwrap();
        let gain = if shading { 2_f64.sqrt() } else { 1. };
        for y in 0..64 {
            for x in 0..128 {
                let code = sony_ycc::LUMINANCE[(x / 64) as usize];
                let expected = DVec3::new(0.5, 1., 2. / 3.) * recorded_light(code) * gain;
                let actual = camera.sample([x, y]).unwrap();
                // Only f32 normalization and the optional half-stop gain round these samples.
                assert!(
                    (actual - expected).abs().max_element() < 2e-7,
                    "{x},{y}: {actual:?} != {expected:?}"
                );
            }
        }
        assert_eq!(fs::read(file.path()).unwrap(), original);
    }
}

#[test]
fn non_cfa_admission_does_not_bypass_decode_failure() {
    let source = sony_ycc::source();
    let mut bytes = fs::read(source.path()).unwrap();
    // Damage the first tile's lossless JPEG marker while retaining an admissible TIFF header.
    let jpeg = bytes.windows(2).position(|b| b == [255, 216]).unwrap();
    bytes[jpeg] = 0;
    let broken = fixture_path::FixturePath::write("broken.arw", &bytes);
    let header = capture::inspect(broken.path()).unwrap();
    assert_eq!(header.geometry.raster, [128, 64]);
    assert!(capture::decode(broken.path()).is_err());
}

#[test]
fn prebalanced_raw_without_recoverable_capture_balance_is_rejected() {
    let source = sony_ycc::source_with_balance(None);
    let error = capture::inspect(source.path())
        .err()
        .expect("missing capture WB");
    assert!(
        error
            .to_string()
            .contains("no usable as-shot white balance")
    );
}

#[cfg(all(feature = "gpu", feature = "export", feature = "project"))]
#[test]
fn digital_export_restores_the_as_shot_balance_of_prebalanced_camera_light() {
    use antitone::{
        color::ap1_to_ap0,
        export::{ExrPrecision, Overwrite},
        geometry::Composition,
        processing::InputSettings,
    };
    use output::{Format, Request};
    let (device, queue) = test_device();
    let renderer = pollster::block_on(render_fixture::RenderFixture::new(&device, &queue)).unwrap();
    let fixture = sony_ycc::source();
    let directory = tempfile::tempdir().unwrap();
    let scan = LoadedCapture::open(fixture.path()).unwrap();
    let composition =
        Composition::new(scan.area(), Default::default(), Default::default()).unwrap();
    let path = directory.path().join("prebalanced.exr");
    output::write(
        &renderer,
        &device,
        &queue,
        Request {
            source: &scan,
            reference_ev: None,
            field: None,
            input: InputSettings::Digital {},
            baseline: Default::default(),
            grade: antitone::grade::GradingSnapshot::new(vec![]).unwrap(),
            repairs: &[],
            composition,
            format: Format::Exr(ExrPrecision::Full),
            luts: Default::default(),
            calculation: None,
        },
        &path,
        Overwrite::Refuse,
    )
    .unwrap();
    let image = exr::prelude::read_first_flat_layer_from_file(path).unwrap();
    assert_eq!(image.layer_data.channel_data.list.len(), 3);
    // The Digital transform must reapply exactly the gains removed during development.
    // Use the unbalanced basis with the authored neutral, not the as-shot transform under test.
    let matrix = ap1_to_ap0() * scan.info().transforms.unity;
    for channel in &image.layer_data.channel_data.list {
        let c = match channel.name.to_string().as_str() {
            "R" => 0,
            "G" => 1,
            "B" => 2,
            _ => panic!("unexpected EXR channel"),
        };
        let exr::prelude::FlatSamples::F32(values) = &channel.sample_data else {
            panic!("full-precision scene output expected")
        };
        for (tile, y) in sony_ycc::LUMINANCE.into_iter().enumerate() {
            let expected = (matrix * DVec3::splat(recorded_light(y)))[c];
            let actual = f64::from(values[32 * 128 + tile * 64 + 32]);
            assert!((actual - expected).abs() <= 2e-6, "{actual} != {expected}");
        }
    }
}

#[cfg(all(feature = "gpu", feature = "project"))]
#[test]
fn prebalanced_source_save_open_and_cold_decode_preserve_one_camera_basis_for_both_interpretations()
{
    use antitone::{
        processing::{Calibration, InputSettings},
        project::{Project, Save},
    };
    let fixture = sony_ycc::source();
    let path = fixture.path();
    let directory = tempfile::tempdir().unwrap();
    let (device, queue) = test_device();
    let samples = |source: &LoadedCapture| {
        let context = Context::new(&device, Default::default());
        let camera = CameraReference::new(source, &context, &queue).unwrap();
        [32, 96].map(|x| camera.sample([x, 32]).unwrap())
    };
    for input in [
        InputSettings::Digital {},
        InputSettings::negative(Calibration {
            dmin: DVec3::splat(0.7),
        }),
    ] {
        let scan = LoadedCapture::open(path).unwrap();
        let pixels = samples(&scan);
        let mut project = Project {
            input,
            ..Default::default()
        };
        let mut photo = antitone::project::Photo::from_capture(path.into());
        photo.orientation = Some(
            antitone::raw::photo_orientation_from_libraw_flip(scan.capture_flip().unwrap())
                .unwrap(),
        );
        photo.adjustment_layers = None;
        let id = project.add_photo(photo).unwrap();
        let recipe = project.image_recipe_for_capture(id, &scan, None).unwrap();
        let saved = directory.path().join("prebalanced.antitone");
        project.save(&saved, Save::Replace).unwrap();
        drop(scan);
        let loaded = Project::load(&saved).unwrap();
        let photo = loaded.photo(id).unwrap();
        assert_eq!(photo, project.photo(id).unwrap());
        let antitone::project::Source::Capture(capture) = &photo.source;
        let cold = LoadedCapture::open(&capture.path).unwrap();
        assert_eq!(
            loaded.image_recipe_for_capture(id, &cold, None).unwrap(),
            recipe
        );
        recipe.neutral.source.require_capture(&cold).unwrap();
        assert_eq!(samples(&cold), pixels);
        assert!(
            !fs::read_to_string(&saved)
                .unwrap()
                .contains("pre_applied_wb")
        );
    }
}
