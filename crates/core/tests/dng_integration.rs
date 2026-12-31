#![cfg(all(
    feature = "raw",
    feature = "gpu",
    feature = "dng-sdk",
    feature = "project"
))]

#[cfg(all(feature = "export", feature = "ocio-reference", target_os = "macos"))]
#[path = "../../../tests/support/ocio.rs"]
mod ocio;
#[cfg(all(feature = "export", feature = "ocio-reference", target_os = "macos"))]
#[path = "../../../tests/support/reference_export.rs"]
mod reference_export;

use antitone::{
    capture::{CaptureInfo, CaptureKey, PixelCache},
    evaluation::Context,
    flat_field::reference::estimate_from_light,
    gpu::{submission::Queue, test_device},
    photographic::camera,
    processing::InputSettings,
    project::{Photo, Project, Save},
    raw::{
        Rect,
        capture::{self, Colour, Samples},
    },
    sampling::camera::reference,
    scan::{CameraReference, LoadedCapture},
};
use glam::DVec3;
use std::{path::Path, sync::Arc};

#[path = "../../../tests/support/dng_fixture.rs"]
mod dng_fixture;
#[path = "../../../tests/support/dng_opcodes.rs"]
mod dng_opcodes;
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
use dng_fixture::{Fixture, Opcode};
#[cfg(feature = "export")]
#[path = "../../../tests/support/output.rs"]
mod authored_export;
#[cfg(feature = "export")]
#[path = "dng_integration/highlight_consumers.rs"]
mod highlight_consumers;
#[path = "dng_integration/highlights.rs"]
mod highlights;
#[cfg(feature = "export")]
#[path = "../../../tests/support/render_fixture.rs"]
mod render_fixture;

#[cfg(all(feature = "export", feature = "ocio-reference", target_os = "macos"))]
#[path = "dng_integration/exports.rs"]
mod exports;

fn record(path: &Path) -> Photo {
    let mut photo = Photo::from_capture(path.into());
    photo.orientation = Some(Default::default());
    photo
}

fn gpu() -> (Context, Queue) {
    let (device, queue) = test_device();
    (Context::new(&device, Default::default()), queue)
}

fn originals(source: &LoadedCapture, context: &Context, queue: &Queue) -> Vec<[f32; 4]> {
    let area = source.area();
    camera::read(
        context,
        queue,
        camera::camera_source(source).unwrap(),
        area,
        [area.width, area.height],
        || false,
    )
    .unwrap()
}

#[test]
fn captured_opcodes_and_camera_basis_survive_the_decoder_and_file() {
    let mut fixture = Fixture {
        marker: Some((30, 28, 4160)),
        ..Default::default()
    };
    fixture.lists[1].push(Opcode::gain(0.5, 1));
    fixture.lists[2].push(Opcode::warp(&[[1., 0.02, 0., 0., 0., 0.]], [0.5, 0.5]));
    let file = fixture.write();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let header = scan.raw().header();
    assert!(matches!(header.colour, Colour::Profile(_)));
    assert_eq!(scan.area(), Rect::from([3, 5, 48, 46]));
    assert_eq!(header.corrections.linear.len(), 1);
    assert_eq!(header.corrections.reconstructed.len(), 1);
    let neutral = scan.info().transforms.unity * DVec3::ONE;
    assert!((neutral - DVec3::ONE).abs().max_element() < 2e-6);
    let light = camera::camera_source(&scan).unwrap();
    drop(scan);
    drop(file);
    std::thread::spawn(move || {
        let (context, queue) = gpu();
        let pixels = camera::read(
            &context,
            &queue,
            light,
            [12, 12, 1, 1].into(),
            [1, 1],
            || false,
        )
        .unwrap();
        let [r, g, b, _] = pixels[0].map(f64::from);
        let expected = DVec3::new(0.125, 0.1875, 0.25);
        assert!((DVec3::new(r, g, b) - expected).abs().max_element() < 1e-7);
    })
    .join()
    .unwrap();
}

#[test]
fn lossless_jpeg_14bit_preserves_sensor_and_developed_pixels() {
    let fixture = |lossless_jpeg| {
        Fixture {
            bits: 14,
            lossless_jpeg,
            ramp: true,
            marker: Some((30, 28, 65)),
            ..Default::default()
        }
        .write()
    };
    let plain = fixture(false);
    let compressed = fixture(true);
    let a = LoadedCapture::open(plain.path()).unwrap();
    let b = LoadedCapture::open(compressed.path()).unwrap();
    assert_eq!(a.info(), b.info());
    fn sites(source: &LoadedCapture) -> &[u16] {
        let Samples::Mosaic { sites, .. } = source.raw().samples() else {
            panic!("expected a mosaic")
        };
        sites
    }
    assert_eq!(sites(&a)[28 * 64 + 30], 65);
    assert_eq!(sites(&a), sites(&b));
    let (context, queue) = gpu();
    assert_eq!(
        originals(&a, &context, &queue),
        originals(&b, &context, &queue)
    );
}

#[test]
fn linear_rgb_header_describes_the_admitted_continuous_camera_source() {
    let file = Fixture {
        orientation: 6,
        ..Fixture::lossless_linear_rgb()
    }
    .write();
    let header = capture::inspect(file.path()).unwrap();
    assert!(matches!(header.colour, Colour::Profile(_)));
    assert_eq!(header.geometry.active, [6, 4, 56, 56].into());
    assert_eq!(header.geometry.crop, [3, 5, 48, 46].into());
    assert_eq!(
        antitone::raw::photo_orientation_from_libraw_flip(header.capture_flip().unwrap()).unwrap(),
        antitone::geometry::Orientation {
            turns: antitone::geometry::QuarterTurns::One,
            ..Default::default()
        }
    );

    let scan = LoadedCapture::open(file.path()).unwrap();
    assert_eq!(*scan.info(), CaptureInfo::from(&header));
    let Samples::CameraRgb(rgb) = scan.raw().samples() else {
        panic!("expected linear RGB")
    };
    assert_eq!(rgb[0], [256, 384, 512]);
    let (context, queue) = gpu();
    let light = CameraReference::new(&scan, &context, &queue).unwrap();
    // The response table squares the stored codes and divides by 64 before black removal.
    assert_eq!(
        light.sample([12, 12]).unwrap(),
        DVec3::new(960., 2240., 4032.) / 4096.
    );
}

#[test]
fn measurements_use_repaired_in_range_and_sensor_black_bad_pixel_markers() {
    let (context, queue) = gpu();
    for code in [1000, 64] {
        let mut fixture = Fixture {
            marker: Some((30, 28, code)),
            ..Default::default()
        };
        let plain = fixture.write();
        fixture.lists[0].push(Opcode::bad_pixels(code.into(), 2));
        let repaired = fixture.write();
        let area = Rect::from([24, 24, 1, 1]);
        let original = LoadedCapture::open(plain.path()).unwrap();
        let red = CameraReference::new(&original, &context, &queue)
            .unwrap()
            .sample([24, 24])
            .unwrap()
            .x;
        assert_eq!(red, (f64::from(code) - 64.) / 4096.);
        let scan = LoadedCapture::open(repaired.path()).unwrap();
        let measured = reference(&scan, None, area, &context, &queue).unwrap();
        assert!(
            (measured - DVec3::new(0.25, 0.375, 0.5))
                .abs()
                .max_element()
                < 1e-7
        );
    }
}

#[test]
fn developed_white_remains_usable_for_reference_and_flat_field_estimation() {
    let file = Fixture {
        signal: [4096; 3],
        ..Default::default()
    }
    .write();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let (context, queue) = gpu();
    let measure = || reference(&scan, None, scan.area(), &context, &queue).unwrap();
    assert_eq!(measure(), DVec3::ONE);

    let light = camera::camera_source(&scan).unwrap();
    let field = estimate_from_light(&context, &queue, light, scan.area(), || false).unwrap();
    for gain in field.nodes() {
        assert!((*gain - DVec3::ONE).abs().max_element() < 1e-12);
    }
    assert_eq!(measure(), DVec3::ONE);
}

#[test]
fn zero_signal_is_sampled_but_cannot_define_a_reference_or_flat_field() {
    let file = Fixture {
        signal: [0; 3],
        ..Default::default()
    }
    .write();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let (context, queue) = gpu();
    assert!(matches!(
        reference(&scan, None, scan.area(), &context, &queue),
        Err(antitone::Error::UnusableSample(_))
    ));
    let camera = CameraReference::new(&scan, &context, &queue).unwrap();
    assert_eq!(camera.sample([24, 24]).unwrap(), DVec3::ZERO);
    let light = camera::camera_source(&scan).unwrap();
    assert!(matches!(
        estimate_from_light(&context, &queue, light, scan.area(), || false),
        Err(antitone::Error::UnusableSample(_))
    ));
}

#[test]
fn sdk_project_roundtrip_reacquires_as_shot_transform_and_rejects_stale_bindings() {
    let file = Fixture {
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Default::default()
    }
    .write();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let transforms = scan.info().transforms;
    let viewed = transforms.as_shot.unwrap() * DVec3::new(0.5, 1., 2. / 3.);
    assert!((viewed - DVec3::splat(viewed.y)).abs().max_element() < 2e-6);
    assert_ne!(transforms.as_shot.unwrap(), transforms.unity);
    let photo = record(file.path());
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Project::default()
    };
    let id = project.add_photo(photo).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("sdk.antitone");
    project.save(&path, Save::New).unwrap();
    let loaded = Project::load(&path).unwrap();
    let photo = loaded.photo(id).unwrap();

    let antitone::project::Source::Capture(capture) = &photo.source;
    let reopened = LoadedCapture::open(&capture.path).unwrap();
    assert_eq!(reopened.info(), scan.info());
    let key = CaptureKey::new(file.path(), reopened.info());
    let store = PixelCache::new(u64::MAX);
    store.publish_capture(key.clone(), scan.clone()).unwrap();
    assert!(Arc::ptr_eq(&store.get(&key).unwrap(), &scan));
    let mut recipe = loaded
        .image_recipe_for_capture(id, &reopened, None)
        .unwrap();
    recipe.neutral.source.require_capture(&reopened).unwrap();
    let mut wrong = reopened.info().clone();
    wrong.transforms.as_shot = Some(transforms.unity);
    let stale = CaptureKey::new(file.path(), &wrong);
    assert_ne!(stale, key);
    assert!(store.get(&stale).is_none());
    assert!(store.publish_capture(stale, scan.clone()).is_err());
    recipe.neutral.source = antitone::source_recipe::SourceRecipe::capture(
        wrong.into(),
        recipe.neutral.source.correction().cloned(),
    );
    assert!(recipe.neutral.source.require_capture(&reopened).is_err());
}

#[test]
fn sdk_flat_reference_uses_camera_coordinates_without_saved_opcode_fingerprints() {
    let plain = Fixture::default().write();
    let mut fixture = Fixture::default();
    fixture.lists[1].push(Opcode::gain(0.5, 1));
    let gained = fixture.write();
    let a = LoadedCapture::open(plain.path()).unwrap();
    let b = LoadedCapture::open(gained.path()).unwrap();
    assert_eq!(a.info(), b.info());
    let (context, queue) = gpu();
    let measure =
        |source: &LoadedCapture| reference(source, None, source.area(), &context, &queue).unwrap();
    let plain_light = measure(&a);
    assert!(plain_light.min_element() > 0.);
    assert!((measure(&b) * 2. - plain_light).abs().max_element() < 1e-7);
    let area = a.area();
    let map = antitone::flat_field::FlatField::from_nodes(
        [area.x, area.y, area.width, area.height],
        [2, 2],
        vec![DVec3::ONE; 4],
    )
    .unwrap();
    let settings = antitone::flat_field::FlatFieldSettings::new(plain.path(), Arc::new(map));
    assert_eq!(
        settings.reference_name,
        plain.path().file_name().unwrap().to_string_lossy()
    );
    assert_eq!(
        settings
            .map
            .gain([f64::from(area.x) + 0.5, f64::from(area.y) + 0.5])
            .unwrap(),
        DVec3::ONE
    );
}

#[test]
fn large_corner_gain_keeps_picture_samples_usable() {
    let mut fixture = Fixture::default();
    let mut gain = Opcode::gain(1., 1);
    // Apply the large gain only at the far corner of the gain map.
    let last = gain.data.len() - 4;
    gain.data[last..].copy_from_slice(&32_f32.to_be_bytes());
    fixture.lists[1].push(gain);
    let file = fixture.write();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let (context, queue) = gpu();
    let camera = CameraReference::new(&scan, &context, &queue).unwrap();
    let pixel = camera.sample([4, 6]).unwrap();
    let bright = camera.sample([48, 48]).unwrap();
    assert!(bright.is_finite() && bright.min_element() > 1., "{bright}");
    assert!(
        pixel.is_finite()
            && pixel.min_element() > 0.
            && pixel.max_element() < 1.
            && pixel.max_element() - pixel.min_element() > 0.05,
        "{pixel:?}"
    );
    let interpretation = antitone::processing::InputPipeline::new(
        antitone::processing::Calibration {
            dmin: DVec3::splat(0.7),
        },
        scan.info().transforms.unity,
    )
    .unwrap();
    assert!(interpretation.apply(pixel).unwrap().rgb.is_finite());
}

#[test]
fn shared_source_open_rejects_required_instructions_before_any_libraw_fallback() {
    let mut fixture = Fixture::default();
    fixture.lists[1].push(Opcode::unknown(false));
    let file = fixture.write();
    assert!(capture::inspect(file.path()).is_err());
    assert!(capture::decode(file.path()).is_err());
    assert!(LoadedCapture::open(file.path()).is_err());
}

#[test]
fn header_open_does_not_accept_missing_sensor_payload_as_a_completed_source() {
    let file = Fixture::default().write();
    let mut bytes = std::fs::read(file.path()).unwrap();
    bytes.truncate(bytes.len() - 64 * 64 * 2);
    std::fs::write(file.path(), bytes).unwrap();
    assert!(capture::inspect(file.path()).is_ok());
    assert!(capture::decode(file.path()).is_err());
    assert!(LoadedCapture::open(file.path()).is_err());
}

fn camera_roundtrip(path: &Path) {
    let (context, queue) = gpu();
    let started = std::time::Instant::now();
    let scan = LoadedCapture::open(path).unwrap();
    let header = scan.raw().header();
    assert!(matches!(header.colour, Colour::Profile(_)));
    let info = scan.info().clone();
    let area = scan.area();
    let point = [area.x + area.width / 2, area.y + area.height / 2];
    let sample = |source: &LoadedCapture| {
        CameraReference::new(source, &context, &queue)
            .unwrap()
            .sample(point)
            .unwrap()
    };
    let before = sample(&scan);
    assert!(before.is_finite());
    let proxy = camera::proxy(&context, &queue, &scan).unwrap();
    let [w, h] = proxy.dimensions();
    assert_eq!(proxy.encoded().len(), w as usize * h as usize);
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Project::default()
    };
    let id = project.add_photo(record(path)).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let destination = directory.path().join("camera.antitone");
    project.save(&destination, Save::New).unwrap();
    println!(
        "{} geometry={:?} retained_bytes={} proxy={w}x{h} cold_seconds={:.3}",
        path.display(),
        header.geometry,
        scan.retained_bytes(),
        started.elapsed().as_secs_f64()
    );
    drop(scan);
    let loaded = Project::load(&destination).unwrap();
    serde_json::to_value(&loaded).unwrap();
    let photo = loaded.photo(id).unwrap();
    let antitone::project::Source::Capture(capture) = &photo.source;
    let reopened = LoadedCapture::open(&capture.path).unwrap();
    assert_eq!(reopened.info(), &info);
    assert_eq!(sample(&reopened), before);
    let key = CaptureKey::new(&capture.path, &info);
    let store = PixelCache::new(u64::MAX);
    store
        .publish_capture(key.clone(), reopened.clone())
        .unwrap();
    assert!(Arc::ptr_eq(&store.get(&key).unwrap(), &reopened));
}

#[test]
#[ignore = "read-only supplied cameras; set ANTITONE_DNG_SAMPLE_DIR, full-resolution cold development"]
fn supplied_cameras_share_editor_source_and_saved_project_contracts() {
    let directory =
        std::env::var_os("ANTITONE_DNG_SAMPLE_DIR").expect("set ANTITONE_DNG_SAMPLE_DIR");
    for name in [
        "leica-m9.dng",
        "ricoh-gr-iii.dng",
        "ricoh-gr-iiix.dng",
        "leica-q2.dng",
    ] {
        camera_roundtrip(&Path::new(&directory).join(name));
    }
}

#[test]
#[ignore = "read-only supplied M9; full-resolution decode, bounded proxy/measurement outputs"]
fn supplied_m9_shared_source_and_project_roundtrip() {
    let path = std::env::var_os("ANTITONE_M9_SAMPLE").expect("set ANTITONE_M9_SAMPLE");
    let path = Path::new(&path);
    let header = capture::inspect(path).unwrap();
    let active = header.geometry.active;
    assert_eq!([active.width, active.height], [5216, 3472]);
    assert_eq!(header.developed_area(), Rect::from([2, 2, 5212, 3468]));
    camera_roundtrip(path);
}
