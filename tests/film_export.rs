#![cfg(all(feature = "export", feature = "ocio-reference", target_os = "macos"))]

#[path = "support/ocio.rs"]
mod ocio;
use ocio::CpuRenderer;
#[path = "support/reference_export.rs"]
mod reference_export;
use antitone::adjustment_layers::AdjustmentLayerSettings;
use antitone::{
    color::{Balance, ap1_to_ap0},
    export::{self, ExrPrecision, ImageSize, Overwrite},
    processing::{Calibration, DEFAULT_GAMMA, InputSettings, Response, RollSettings},
    rendering::OutputTarget,
};
use exr::prelude::*;
use glam::DVec3;
use std::fs::File;
use tiff::decoder::{Decoder, DecodingResult};

#[test]
fn film_exports_reopen_with_unchanged_target_and_ap0_pixels() {
    let directory = tempfile::tempdir().unwrap();
    let response = Response {
        toe: 2.543210987654321,
        shoulder: 0.003210987654321,
    };
    let cal = Calibration {
        dmin: DVec3::new(0.1685663501546697, 0.13359162596075455, 0.11715123642832656),
        dmax: DVec3::new(0.008061, 0.003409, 0.001442),
    };
    let roll = RollSettings {
        exposure: 2.345678901,
        ..RollSettings::default()
    };
    let input = InputSettings::Film {
        interpretation: antitone::processing::FilmInterpretation::Negative {
            dmin: Some(cal.dmin),
            dmax: Some(cal.dmax),
            response,
            gamma: DEFAULT_GAMMA,
            balance: Balance::default(),
        },
        noise_reduction: Default::default(),
    };
    let photo = AdjustmentLayerSettings {
        contrast: 1.2,
        saturation: 1.3,
        ..AdjustmentLayerSettings::default()
    };
    let pipeline = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(photo),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            input,
            roll,
            layers,
            glam::DMat3::IDENTITY,
        )
    })
    .unwrap();
    let scans = [
        cal.dmin * (1. - 1e-12),
        cal.dmin * (1. + 1e-12),
        cal.dmin * 0.5,
        cal.dmax,
        DVec3::ZERO,
    ];
    let working: Vec<_> = scans
        .into_iter()
        .map(|s| pipeline.apply(s, [0, 0]).unwrap().rgb)
        .collect();
    let size = ImageSize {
        width: 5,
        height: 1,
    };
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let path = directory.path().join(format!("{target:?}.tif"));
        crate::reference_export::tiff(&path, size, target, Overwrite::Refuse, |x, _| {
            Ok(working[x as usize])
        })
        .unwrap();
        let mut decoder = Decoder::new(File::open(&path).unwrap()).unwrap();
        let expected: Vec<_> = target
            .encode_u16(&CpuRenderer::new(target).unwrap().render(&working).unwrap())
            .unwrap()
            .into_iter()
            .flatten()
            .collect();
        let DecodingResult::U16(actual) = decoder.read_image().unwrap() else {
            panic!("not RGB16")
        };
        assert_eq!(actual, expected);
    }
    let path = directory.path().join("film.exr");
    export::exr(
        &path,
        size,
        ExrPrecision::Full,
        Overwrite::Refuse,
        |x, _| Ok(working[x as usize]),
    )
    .unwrap();
    let image = read_first_flat_layer_from_file(&path).unwrap();
    for channel in &image.layer_data.channel_data.list {
        let c = match channel.name.to_string().as_str() {
            "R" => 0,
            "G" => 1,
            "B" => 2,
            _ => panic!("unexpected channel"),
        };
        let FlatSamples::F32(values) = &channel.sample_data else {
            panic!("not full float")
        };
        for (i, w) in working.iter().enumerate() {
            assert_eq!(values[i], (ap1_to_ap0() * *w)[c] as f32);
        }
    }
}
