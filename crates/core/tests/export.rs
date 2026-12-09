#![cfg(all(feature = "export", feature = "ocio-reference", target_os = "macos"))]

#[path = "../../../tests/support/ocio.rs"]
mod ocio;
use ocio::CpuRenderer;
#[path = "../../../tests/support/reference_export.rs"]
mod reference_export;
use antitone::{
    Error,
    color::{ap0_to_ap1, ap1_to_ap0},
    export::{self, ExrPrecision, ImageSize, Overwrite},
    profiles,
    rendering::OutputTarget,
};
use exr::prelude::*;
use glam::DVec3;
use std::fs;
use tiff::{
    decoder::{Decoder, DecodingResult},
    tags::{CompressionMethod, Predictor, Tag},
};

#[test]
fn tiff_reopens_with_exact_rendered_codes_lossless_compression_and_pinned_icc() {
    let directory = tempfile::tempdir().unwrap();
    let size = ImageSize {
        width: 7,
        height: 19,
    };
    let pixel = |x: u32, y: u32| DVec3::new(f64::from(x) * 0.2 - 0.1, f64::from(y) * 0.1, 0.18);
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let path = directory.path().join(format!("{target:?}.tif"));
        crate::reference_export::tiff(&path, size, target, Overwrite::Refuse, |x, y| {
            Ok(pixel(x, y))
        })
        .unwrap();
        let mut decoder = Decoder::new(fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(decoder.dimensions().unwrap(), (size.width, size.height));
        assert_eq!(
            decoder.get_tag_u16_vec(Tag::BitsPerSample).unwrap(),
            vec![16; 3]
        );
        assert_eq!(
            decoder.get_tag_u32(Tag::Compression).unwrap(),
            u32::from(CompressionMethod::Deflate.to_u16())
        );
        assert_eq!(
            decoder.get_tag_u32(Tag::Predictor).unwrap(),
            u32::from(Predictor::Horizontal.to_u16())
        );
        assert_eq!(
            decoder.get_tag_u8_vec(Tag::Unknown(34675)).unwrap(),
            profiles::icc(target)
        );
        assert_eq!(
            decoder.get_tag_ascii_string(Tag::Software).unwrap(),
            "Antitone 0.1"
        );
        assert!(decoder.get_tag_ascii_string(Tag::ImageDescription).is_err());
        let DecodingResult::U16(actual) = decoder.read_image().unwrap() else {
            panic!("not RGB16")
        };
        let mut input = Vec::new();
        for y in 0..size.height {
            for x in 0..size.width {
                input.push(pixel(x, y));
            }
        }
        let expected: Vec<_> = target
            .encode_u16(&CpuRenderer::new(target).unwrap().render(&input).unwrap())
            .unwrap()
            .into_iter()
            .flatten()
            .collect();
        assert_eq!(actual, expected);
    }
}

#[test]
fn exr_reopens_in_ap0_with_signed_hdr_correct_channel_precision_and_chromaticities() {
    let directory = tempfile::tempdir().unwrap();
    let inputs = [
        DVec3::ZERO,
        DVec3::ONE,
        DVec3::new(-0.1, 4.5, 0.25),
        DVec3::new(0.25, 1000.0, 0.1),
    ];
    for precision in [ExrPrecision::Half, ExrPrecision::Full] {
        let path = directory.path().join(format!("{precision:?}.exr"));
        export::exr(
            &path,
            ImageSize {
                width: 4,
                height: 1,
            },
            precision,
            Overwrite::Refuse,
            |x, _| Ok(inputs[x as usize]),
        )
        .unwrap();
        let image = read_first_flat_layer_from_file(&path).unwrap();
        let chroma = image.attributes.chromaticities.unwrap();
        assert_eq!(chroma.white, Vec2(0.32168, 0.33767));
        assert_eq!(chroma.green, Vec2(0.0, 1.0));
        assert_eq!(chroma.blue, Vec2(0.0001, -0.0770));
        assert_eq!(
            image
                .layer_data
                .attributes
                .layer_name
                .as_ref()
                .map(ToString::to_string)
                .as_deref(),
            Some("scene-linear AP0")
        );
        assert!(
            image
                .layer_data
                .attributes
                .other
                .keys()
                .all(|key| !key.to_string().starts_with("antitone"))
        );
        for channel in &image.layer_data.channel_data.list {
            let index = match channel.name.to_string().as_str() {
                "R" => 0,
                "G" => 1,
                "B" => 2,
                _ => panic!("unexpected channel"),
            };
            for (i, input) in inputs.iter().enumerate() {
                let expected = (ap1_to_ap0() * *input)[index];
                match (&channel.sample_data, precision) {
                    (FlatSamples::F16(data), ExrPrecision::Half) => {
                        assert_eq!(data[i], half::f16::from_f64(expected))
                    }
                    (FlatSamples::F32(data), ExrPrecision::Full) => {
                        assert_eq!(data[i], expected as f32)
                    }
                    _ => panic!("wrong precision"),
                }
            }
        }
    }
}

#[test]
fn export_errors_cancel_partial_output_and_never_replace_without_confirmation() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("photo.tif");
    let size = ImageSize {
        width: 4,
        height: 17,
    };
    let sentinel = b"existing file";
    fs::write(&path, sentinel).unwrap();
    assert!(
        crate::reference_export::tiff(
            &path,
            size,
            OutputTarget::Srgb,
            Overwrite::Refuse,
            |_, _| Ok(DVec3::ONE)
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), sentinel);
    let cancel = |_: u32, y: u32| {
        if y >= 9 {
            Err(Error::Export("cancelled".into()))
        } else {
            Ok(DVec3::ONE)
        }
    };
    assert!(
        crate::reference_export::tiff(
            &path,
            size,
            OutputTarget::Srgb,
            Overwrite::Confirmed,
            cancel
        )
        .is_err()
    );
    assert_eq!(fs::read(&path).unwrap(), sentinel);
    let new = directory.path().join("new.tif");
    assert!(
        crate::reference_export::tiff(&new, size, OutputTarget::Srgb, Overwrite::Refuse, cancel)
            .is_err()
    );
    assert!(!new.exists());
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    crate::reference_export::tiff(
        &path,
        size,
        OutputTarget::Srgb,
        Overwrite::Confirmed,
        |_, _| Ok(DVec3::ONE),
    )
    .unwrap();
    assert_ne!(fs::read(&path).unwrap(), sentinel);
}

#[test]
fn scene_linear_export_saturates_finite_storage_overflow_but_rejects_nonfinite_input() {
    let directory = tempfile::tempdir().unwrap();
    let size = ImageSize {
        width: 1,
        height: 1,
    };
    for (precision, limit) in [
        (ExrPrecision::Half, 65504.),
        (ExrPrecision::Full, f64::from(f32::MAX)),
    ] {
        let path = directory.path().join(format!("{precision:?}.exr"));
        let ap0 = DVec3::new(2. * limit, -2. * limit, limit * 0.5);
        export::exr(&path, size, precision, Overwrite::Refuse, |_, _| {
            Ok(ap0_to_ap1() * ap0)
        })
        .unwrap();
        let image = read_first_flat_layer_from_file(&path).unwrap();
        assert_eq!(image.layer_data.channel_data.list.len(), 3);
        for channel in &image.layer_data.channel_data.list {
            let expected = match channel.name.to_string().as_str() {
                "R" => limit,
                "G" => -limit,
                "B" => limit * 0.5,
                name => panic!("unexpected channel {name}"),
            };
            let actual = match (&channel.sample_data, precision) {
                (FlatSamples::F16(data), ExrPrecision::Half) => data[0].to_f64(),
                (FlatSamples::F32(data), ExrPrecision::Full) => f64::from(data[0]),
                _ => panic!("wrong precision"),
            };
            assert_eq!(actual, expected);
        }

        let before = fs::read(&path).unwrap();
        for bad in [f64::NAN, f64::INFINITY] {
            assert!(matches!(
                export::exr(&path, size, precision, Overwrite::Confirmed, |_, _| {
                    Ok(DVec3::new(0., 1., bad))
                }),
                Err(Error::NonFinitePixel { .. })
            ));
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }
    assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 2);
}
