#![cfg(all(feature = "raw", any(target_os = "macos", target_os = "windows")))]

#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
#[path = "../../../tests/support/ocio.rs"]
mod ocio;
#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
#[path = "../../../tests/support/reference_export.rs"]
mod reference_export;
#[cfg(feature = "gpu")]
use antitone::{
    evaluation::Context,
    gpu::{submission::Queue, test_device},
    photographic::camera,
    sampling::camera::reference,
    scan::CapturedSource,
};
use antitone::{
    raw::{
        Rect,
        capture::{self, Samples},
    },
    source::SourceInfo,
};
use glam::DVec3;
use std::{fs, path::PathBuf};

const PATCHES: [[u16; 3]; 12] = [
    [3000, 3000, 3000],
    [128, 128, 128],
    [1000, 1000, 1000],
    [2400, 1200, 600],
    [1200, 2400, 600],
    [600, 1200, 2400],
    [3200, 3200, 3200],
    [600, 1000, 1800],
    [256, 256, 256],
    [512, 512, 512],
    [1024, 1024, 1024],
    [2048, 2048, 2048],
];

fn fixture() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng")
}

#[test]
fn authored_dng_inspection_and_decode_preserve_sensor_measurements() {
    let path = fixture();
    let original = fs::read(&path).unwrap();
    let header = capture::inspect(&path).unwrap();
    assert_eq!(header.make, "Antitone");
    assert_eq!(header.model, "Authored Bayer patches");
    assert_eq!(header.geometry.raster, [256, 192]);
    assert_eq!(header.geometry.active, Rect::from([0, 0, 256, 192]));
    assert_eq!(header.geometry.crop, Rect::from([8, 8, 240, 176]));
    assert_eq!(header.colour.capture_balance(), Some([1.; 3]));

    let capture = capture::decode(&path).unwrap();
    assert_eq!(capture.header().geometry, header.geometry);
    let info = SourceInfo::from(&header);
    assert_eq!(SourceInfo::from(capture.header()), info);
    let matrix = info.transforms.unity;
    assert!(matrix.determinant().abs() > 0.1);
    assert!((matrix * DVec3::ONE - DVec3::ONE).abs().max_element() < 2e-6);
    let levels = &capture.calibration().levels;
    assert!(!levels.is_empty());
    assert!(levels.iter().all(|l| (l.black, l.white) == (64., 4095.)));

    let Samples::Mosaic { sites, pattern } = capture.samples() else {
        panic!("authored RGGB must remain a mosaic")
    };
    assert_eq!(pattern.period(), 2);
    assert_eq!(sites.len(), 256 * 192);
    // Compare every recorded code, including the margins outside the default crop.
    let strip = &original[original.len() - sites.len() * 2..];
    for (i, &code) in strip.as_chunks::<2>().0.iter().enumerate() {
        assert_eq!(sites[i], u16::from_le_bytes(code));
    }
    for (index, patch) in PATCHES.iter().enumerate() {
        for (dx, dy, channel) in [(0, 0, 0), (1, 0, 1), (0, 1, 1), (1, 1, 2)] {
            let x = index % 4 * 64 + 32 + dx;
            let y = index / 4 * 64 + 32 + dy;
            assert_eq!(pattern.at(x as u32, y as u32).channel(), channel);
            assert_eq!(sites[y * 256 + x], patch[channel] + 64);
        }
    }
    assert_eq!(fs::read(path).unwrap(), original);
}

#[cfg(feature = "gpu")]
fn gpu() -> (Context, Queue) {
    let (device, queue) = test_device();
    (Context::new(&device, Default::default()), queue)
}

#[cfg(feature = "gpu")]
#[test]
fn authored_dng_as_shot_metadata_changes_interpretation_not_unclipped_camera_light() {
    let mut bytes = fs::read(fixture()).unwrap();
    let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    let count = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
    let neutral = (0..count)
        .map(|i| ifd + 2 + i * 12)
        .find(|&i| u16::from_le_bytes(bytes[i..i + 2].try_into().unwrap()) == 50728)
        .expect("authored AsShotNeutral");
    assert_eq!(
        u16::from_le_bytes(bytes[neutral + 2..neutral + 4].try_into().unwrap()),
        5
    );
    let offset = u32::from_le_bytes(bytes[neutral + 8..neutral + 12].try_into().unwrap()) as usize;
    assert_eq!(&bytes[offset..offset + 8], &[1, 0, 0, 0, 1, 0, 0, 0]);
    // Red's declared neutral becomes 1/2, so viewing must compensate for it.
    bytes[offset + 4..offset + 8].copy_from_slice(&2u32.to_le_bytes());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("nonunity-as-shot.dng");
    fs::write(&path, &bytes).unwrap();

    let scan = CapturedSource::open(&path).unwrap();
    let neutral = DVec3::new(0.5, 1., 1.);
    let transforms = scan.info().transforms;
    let viewed = transforms.as_shot.unwrap() * neutral;
    assert!((viewed - DVec3::splat(viewed.y)).abs().max_element() < 2e-6);
    assert_ne!(transforms.as_shot.unwrap(), transforms.unity);

    let (context, queue) = gpu();
    let originals = |scan: &CapturedSource| {
        let area = scan.area();
        camera::read(
            &context,
            &queue,
            camera::camera_source(scan).unwrap(),
            area,
            [area.width, area.height],
            || false,
        )
        .unwrap()
    };
    let unmodified = CapturedSource::open(&fixture()).unwrap();
    assert_eq!(originals(&scan), originals(&unmodified));
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[cfg(feature = "gpu")]
#[test]
fn authored_dng_originals_and_area_means_follow_the_offset_crop() {
    let scan = CapturedSource::open(&fixture()).unwrap();
    let area = scan.area();
    assert_eq!(area, Rect::from([8, 8, 240, 176]));
    let (context, queue) = gpu();
    let light = camera::camera_source(&scan).unwrap();
    let read = |size| camera::read(&context, &queue, light.clone(), area, size, || false).unwrap();
    let pixels = read([240, 176]);
    assert_eq!(pixels.len(), 240 * 176);
    let pixel = |x: usize, y: usize| {
        let [r, g, b, _] = pixels[y * 240 + x].map(f64::from);
        DVec3::new(r, g, b)
    };
    for (index, patch) in PATCHES.iter().enumerate() {
        let p = pixel(index % 4 * 64 + 24, index / 4 * 64 + 24);
        let expected = DVec3::from_array(patch.map(f64::from)) / 4031.;
        assert!(
            (p - expected).abs().max_element() < 1e-6,
            "{index}: {p:?} != {expected:?}"
        );
    }

    // Every reduced pixel covers a disjoint 4x4 box, including boxes on the ramps.
    let reduced = read([60, 44]);
    assert_eq!(reduced.len(), 60 * 44);
    for (i, &[r, g, b, _]) in reduced.iter().enumerate() {
        let mut sum = DVec3::ZERO;
        for dy in 0..4 {
            for dx in 0..4 {
                sum += pixel(4 * (i % 60) + dx, 4 * (i / 60) + dy);
            }
        }
        let mean = DVec3::new(r.into(), g.into(), b.into());
        assert!((mean - sum / 16.).abs().max_element() < 1e-6, "box {i}");
    }
    let measure = |region| reference(&scan, None, region, &context, &queue);
    let patch = Rect::from([24, 24, 16, 16]);
    let mean = measure(patch).unwrap();
    assert!((mean - DVec3::splat(3000. / 4031.)).abs().max_element() < 1e-6);
    assert!(measure(Rect::from([7, 8, 1, 1])).is_err());
    assert_eq!(measure(patch).unwrap(), mean);
    assert_eq!(read([60, 44]), reduced);
}

#[cfg(feature = "gpu")]
#[test]
fn authored_negative_uses_measured_film_base_and_dense_light() {
    use antitone::processing::{Calibration, Characteristic, InputPipeline, NegativeInput};
    let scan = CapturedSource::open(&fixture()).unwrap();
    let (context, queue) = gpu();
    let measure = |area: [u32; 4]| reference(&scan, None, area.into(), &context, &queue).unwrap();
    let calibration = Calibration {
        dmin: measure([24, 24, 16, 16]),
    }
    .validate()
    .unwrap();
    let dense = measure([88, 24, 16, 16]);
    assert!((dense - DVec3::splat(128. / 4031.)).abs().max_element() < 1e-6);
    assert!(dense.cmplt(calibration.dmin * 10_f64.powf(-0.15)).all());
    for gamma in [0.1, 0.65, 1., 3.] {
        let inversion = InputPipeline::new(
            NegativeInput {
                calibration,
                characteristic: Characteristic {
                    gamma,
                    ..Default::default()
                },
                kind: Default::default(),
            },
            scan.info().transforms.unity,
        )
        .unwrap();
        assert!(
            inversion
                .apply(calibration.dmin)
                .unwrap()
                .rgb
                .abs()
                .max_element()
                <= 2e-12
        );
        let speed_point = inversion
            .apply(calibration.dmin * 10_f64.powf(-0.15))
            .unwrap();
        let dense = inversion.apply(dense).unwrap();
        assert!(dense.rgb.is_finite() && dense.rgb.cmpgt(speed_point.rgb).all());
    }
}

#[cfg(feature = "gpu")]
#[test]
fn authored_measurements_accept_sensor_white_but_reject_unusable_black_without_mutation() {
    let original = fs::read(fixture()).unwrap();
    let ifd = u32::from_le_bytes(original[4..8].try_into().unwrap()) as usize;
    let entries = u16::from_le_bytes(original[ifd..ifd + 2].try_into().unwrap()) as usize;
    let strip = (0..entries)
        .map(|i| ifd + 2 + i * 12)
        .find(|i| u16::from_le_bytes(original[*i..*i + 2].try_into().unwrap()) == 273)
        .unwrap();
    let offset = u32::from_le_bytes(original[strip + 8..strip + 12].try_into().unwrap()) as usize;
    let directory = tempfile::tempdir().unwrap();
    let (context, queue) = gpu();
    for code in [4095u16, 64u16, 32u16] {
        let mut bytes = original.clone();
        for y in 16..48 {
            for x in 16..48 {
                let at = offset + (y * 256 + x) * 2;
                bytes[at..at + 2].copy_from_slice(&code.to_le_bytes());
            }
        }
        let path = directory.path().join(format!("{code}.dng"));
        fs::write(&path, &bytes).unwrap();
        let scan = CapturedSource::open(&path).unwrap();
        let proxy = || camera::proxy(&context, &queue, &scan).unwrap().expand();
        let before = proxy();
        let inner = Rect::from([24, 24, 16, 16]);
        let measured = reference(&scan, None, inner, &context, &queue);
        let sample = antitone::scan::CameraReference::new(&scan, &context, &queue)
            .unwrap()
            .sample([32, 32])
            .unwrap();
        let expected = (f64::from(code) - 64.) / 4031.;
        assert!(
            (sample - DVec3::splat(expected)).abs().max_element() < 1e-6,
            "{sample:?}"
        );
        if code == 4095 {
            assert!((measured.unwrap() - DVec3::ONE).abs().max_element() < 1e-6);
        } else {
            assert!(matches!(measured, Err(antitone::Error::UnusableSample(_))));
        }
        assert_eq!(proxy(), before);
        assert_eq!(fs::read(path).unwrap(), bytes);
    }
    assert_eq!(fs::read(fixture()).unwrap(), original);
}

#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
fn authored_export_image() -> (antitone::export::ImageSize, Vec<DVec3>) {
    use antitone::{
        export::ImageSize,
        processing::{Calibration, InputSettings, Pipeline},
    };
    let scan = CapturedSource::open(&fixture()).unwrap();
    let (context, queue) = gpu();
    let camera = antitone::scan::CameraReference::new(&scan, &context, &queue).unwrap();
    let calibration = Calibration {
        dmin: reference(&scan, None, [24, 24, 16, 16].into(), &context, &queue).unwrap(),
    };
    let roll = antitone::processing::FilmBaseline::default();
    let input = InputSettings::negative(calibration);
    let pipeline = Pipeline::new(input, roll, scan.info().transforms.unity).unwrap();
    let mut working = Vec::new();
    for y in scan.area().y..scan.area().y + scan.area().height {
        for x in scan.area().x..scan.area().x + scan.area().width {
            working.push(pipeline.apply(camera.sample([x, y]).unwrap()).unwrap().rgb);
        }
    }
    assert!(working.iter().any(|v| v.max_element() > 1.));
    // Add a signed grading probe: the authored camera patches alone need not
    // produce a negative component, especially after conversion to AP0.
    working[0] = DVec3::new(-0.5, 0.04, 0.15);
    assert!((antitone::color::ap1_to_ap0() * working[0]).min_element() < 0.);
    let size = ImageSize {
        width: scan.area().width,
        height: scan.area().height,
    };
    (size, working)
}

#[cfg(all(feature = "gpu", feature = "export", feature = "ocio-reference"))]
#[test]
fn authored_dng_negative_exports_reopen_as_rgb16_tiff_and_ap0_exr() {
    use crate::ocio::CpuRenderer;
    use antitone::{
        color::ap1_to_ap0,
        export::{self, ExrPrecision, Overwrite},
        profiles,
        rendering::OutputTarget,
    };
    use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
    use tiff::{
        decoder::{Decoder, DecodingResult},
        tags::Tag,
    };
    let (size, working) = authored_export_image();
    let pixel = |x: u32, y: u32| Ok(working[(y * size.width + x) as usize]);
    let directory = tempfile::tempdir().unwrap();
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let path = directory.path().join(format!("{target:?}.tif"));
        crate::reference_export::tiff(&path, size, target, Overwrite::Refuse, pixel).unwrap();
        let mut decoder = Decoder::new(fs::File::open(path).unwrap()).unwrap();
        assert_eq!(decoder.dimensions().unwrap(), (size.width, size.height));
        assert_eq!(
            decoder.get_tag_u16_vec(Tag::BitsPerSample).unwrap(),
            vec![16; 3]
        );
        assert_eq!(
            decoder.get_tag_u8_vec(Tag::Unknown(34675)).unwrap(),
            profiles::icc(target)
        );
        let DecodingResult::U16(actual) = decoder.read_image().unwrap() else {
            panic!("not RGB16")
        };
        let expected: Vec<_> = target
            .encode_u16(&CpuRenderer::new(target).unwrap().render(&working).unwrap())
            .unwrap()
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(actual, expected);
    }
    for precision in [ExrPrecision::Half, ExrPrecision::Full] {
        let path = directory.path().join(format!("{precision:?}.exr"));
        export::exr(&path, size, precision, Overwrite::Refuse, pixel).unwrap();
        let image = read_first_flat_layer_from_file(path).unwrap();
        assert_eq!(
            image.layer_data.size,
            exr::math::Vec2(size.width as usize, size.height as usize)
        );
        assert_eq!(
            image.attributes.chromaticities.unwrap().white,
            exr::math::Vec2(0.32168, 0.33767)
        );
        for channel in &image.layer_data.channel_data.list {
            let index = match channel.name.to_string().as_str() {
                "R" => 0,
                "G" => 1,
                "B" => 2,
                _ => panic!("unexpected channel"),
            };
            for (i, p) in working.iter().enumerate() {
                let expected = (ap1_to_ap0() * *p)[index];
                match (&channel.sample_data, precision) {
                    (FlatSamples::F16(data), ExrPrecision::Half) => {
                        assert_eq!(data[i], half::f16::from_f64(expected))
                    }
                    (FlatSamples::F32(data), ExrPrecision::Full) => {
                        assert_eq!(data[i], expected as f32)
                    }
                    _ => panic!("wrong channel precision"),
                }
            }
        }
    }
}

#[cfg(all(
    feature = "gpu",
    feature = "export",
    feature = "ocio-reference",
    target_os = "macos"
))]
#[test]
#[ignore = "independent macOS ImageIO reference; compiles with Apple Clang"]
fn authored_dng_tiffs_reopen_with_independent_imageio_storage_and_profiles() {
    use antitone::{
        export::{ImageSize, Overwrite},
        rendering::OutputTarget,
    };
    use std::{path::Path, process::Command};
    let directory = tempfile::tempdir().unwrap();
    let root = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."));
    let checker = directory.path().join("tiff-reference");
    let compiled = Command::new("/usr/bin/clang++")
        .args(["-std=c++17", "-O2"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/raw_dng/tiff_reference.mm"))
        .args([
            "-framework",
            "Foundation",
            "-framework",
            "CoreGraphics",
            "-framework",
            "ImageIO",
            "-o",
        ])
        .arg(&checker)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let check = |path: &Path, width: u32, height: u32, profile: &Path| {
        Command::new(&checker)
            .arg(path)
            .arg(width.to_string())
            .arg(height.to_string())
            .arg(profile)
            .output()
            .unwrap()
    };
    let (size, working) = authored_export_image();
    let small = ImageSize {
        width: 7,
        height: 19,
    };
    let mut synthetic = Vec::new();
    for y in 0..small.height {
        for x in 0..small.width {
            synthetic.push(DVec3::new(
                f64::from(x) * 0.2 - 0.1,
                f64::from(y) * 0.1,
                0.18,
            ));
        }
    }
    for (size, working) in [(size, working), (small, synthetic)] {
        for (suffix, other, target) in [
            ("srgb", "display-p3", OutputTarget::Srgb),
            ("display-p3", "srgb", OutputTarget::DisplayP3),
        ] {
            let path = directory
                .path()
                .join(format!("{}x{}-{suffix}.tif", size.width, size.height));
            let profile = root.join(format!("assets/profiles/antitone-{suffix}-v1.icc"));
            crate::reference_export::tiff(&path, size, target, Overwrite::Refuse, |x, y| {
                Ok(working[(y * size.width + x) as usize])
            })
            .unwrap();
            let result = check(&path, size.width, size.height, &profile);
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            println!("{}", String::from_utf8_lossy(&result.stdout).trim());
            assert!(String::from_utf8_lossy(&result.stdout).contains("pinned_ICC=exact"));
            let wrong_size = check(&path, size.width + 1, size.height, &profile);
            assert_eq!(wrong_size.status.code(), Some(3), "{wrong_size:?}");
            let wrong_profile = check(
                &path,
                size.width,
                size.height,
                &root.join(format!("assets/profiles/antitone-{other}-v1.icc")),
            );
            assert_eq!(wrong_profile.status.code(), Some(4), "{wrong_profile:?}");
        }
    }
    let profile = root.join("assets/profiles/antitone-srgb-v1.icc");
    let malformed = directory.path().join("malformed.tif");
    fs::write(&malformed, b"not a TIFF").unwrap();
    assert_eq!(check(&malformed, 1, 1, &profile).status.code(), Some(2));
    let rgb8 = directory.path().join("rgb8.tif");
    tiff::encoder::TiffEncoder::new(fs::File::create(&rgb8).unwrap())
        .unwrap()
        .write_image::<tiff::encoder::colortype::RGB8>(1, 1, &[64, 128, 192])
        .unwrap();
    assert_eq!(check(&rgb8, 1, 1, &profile).status.code(), Some(3));
    let multiple = directory.path().join("multiple.tif");
    let mut encoder =
        tiff::encoder::TiffEncoder::new(fs::File::create(&multiple).unwrap()).unwrap();
    for _ in 0..2 {
        encoder
            .write_image::<tiff::encoder::colortype::RGB16>(1, 1, &[0; 3])
            .unwrap();
    }
    drop(encoder);
    assert_eq!(check(&multiple, 1, 1, &profile).status.code(), Some(2));
    assert_eq!(check(&rgb8, 0, 1, &profile).status.code(), Some(1));
    assert_eq!(
        check(&rgb8, 1, 1, &directory.path().join("missing.icc"))
            .status
            .code(),
        Some(1)
    );
}
