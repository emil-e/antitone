use super::{GrainPreset, GrainSettings};
use crate::{
    export::{ExrPrecision, Overwrite},
    geometry::Composition,
    gpu_export::{
        authored::{Format, Request, write},
        tests::{context, exr_pixels, tiff_pixels},
    },
    grade::GradingSnapshot,
    processing::InputSettings,
    rendering::OutputTarget,
    scan::LoadedCapture,
};
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use crate::{frame_raster::FrameRaster, photographic::test_inputs::AuthoredPhotograph};
use std::{path::Path, sync::Arc};

#[test]
fn seeded_film_precedes_the_look_in_tiff_and_both_exr_precisions() {
    let (device, queue, renderer) = context();
    let scan = LoadedCapture::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let composition =
        Composition::new(scan.area(), Default::default(), Default::default()).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let film = GrainPreset::ThirtyFiveMm.settings();
    let seed = (1 << 60) + 17;
    let write_file =
        |name: &str,
         settings,
         seed,
         format,
         look: Option<std::sync::Arc<crate::colour_treatments::LutAsset>>| {
            let path = directory.path().join(name);
            write(
                &renderer,
                &device,
                &queue,
                Request {
                    source: &scan,
                    reference_ev: None,
                    field: None,
                    input: InputSettings::Digital {},
                    baseline: Default::default(),
                    grade: GradingSnapshot::new(vec![]).unwrap(),
                    repairs: &[],
                    composition,
                    format,
                    luts: look.into(),
                    calculation: Some(std::sync::Arc::new({
                        let definition = crate::photographic::graph::authoring::Assembly::film(
                            settings,
                            composition.crop().size,
                            seed,
                        )
                        .unwrap();
                        move |input| definition.compose(input)
                    })),
                },
                &path,
                Overwrite::Refuse,
            )
            .unwrap();
            path
        };
    let constant = [0.4, 0.2, 0.3];
    let look = Arc::new(crate::colour_treatments::LutAsset::new(
        "constant stage-order witness".into(),
        Arc::new(
            crate::colour_treatments::Lut3D::new(2, [-16.; 3], [16.; 3], vec![constant; 8])
                .unwrap(),
        ),
    ));
    let clean_tiff = write_file(
        "clean-look.tif",
        GrainSettings::default(),
        seed,
        Format::Tiff(OutputTarget::Srgb),
        Some(look.clone()),
    );
    let film_tiff = write_file(
        "film-look.tif",
        film,
        seed,
        Format::Tiff(OutputTarget::Srgb),
        Some(look.clone()),
    );
    assert!(
        tiff_pixels(&clean_tiff) == tiff_pixels(&film_tiff),
        "a constant look erases upstream film; downstream grain would survive"
    );
    let clean_plain = write_file(
        "clean.tif",
        GrainSettings::default(),
        seed,
        Format::Tiff(OutputTarget::Srgb),
        None,
    );
    let film_plain = write_file(
        "film.tif",
        film,
        seed,
        Format::Tiff(OutputTarget::Srgb),
        None,
    );
    assert!(
        tiff_pixels(&clean_plain) != tiff_pixels(&film_plain),
        "plain TIFF must include film"
    );
    for (name, precision) in [("half", ExrPrecision::Half), ("full", ExrPrecision::Full)] {
        let plain = write_file(
            &format!("film-{name}.exr"),
            film,
            seed,
            Format::Exr(precision),
            None,
        );
        let looked = write_file(
            &format!("look-{name}.exr"),
            film,
            seed,
            Format::Exr(precision),
            Some(look.clone()),
        );
        let clean = write_file(
            &format!("clean-{name}.exr"),
            GrainSettings::default(),
            seed,
            Format::Exr(precision),
            None,
        );
        let reseeded = write_file(
            &format!("seed-{name}.exr"),
            film,
            seed + 1,
            Format::Exr(precision),
            None,
        );
        let actual = exr_pixels(&plain);
        assert!(actual.iter().flatten().all(|v| v.is_finite()));
        let ap1 = glam::DVec3::from_array(
            constant.map(|v| crate::photographic::stages::look::decode(f64::from(v))),
        );
        let expected = (crate::color::ap1_to_ap0() * ap1)
            .to_array()
            .map(|v| match precision {
                ExrPrecision::Half => half::f16::from_f64(v).to_f32(),
                ExrPrecision::Full => v as f32,
            });
        for pixel in exr_pixels(&looked) {
            for c in 0..3 {
                assert!(
                    (pixel[c] - expected[c]).abs() < 1e-6,
                    "a constant look must erase upstream film in {precision:?} EXR: {pixel:?} vs {expected:?}"
                );
            }
        }
        assert!(
            actual != exr_pixels(&clean),
            "film is not a display-only overlay"
        );
        assert!(
            actual != exr_pixels(&reseeded),
            "persistent source seed reaches authoritative export"
        );
    }
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn original_reference_film_matches_authoritative_tiff_at_native_scale() {
    use std::sync::atomic::AtomicU64;
    let (device, queue, renderer) = context();
    let scan = LoadedCapture::open(
        &Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let film = GrainPreset::ThirtyFiveMm.settings();
    let seed = (1 << 60) + 17;
    let stack = GradingSnapshot::new(vec![
        crate::adjustment_layers::AdjustmentLayer {
            mask: crate::adjustment_layers::AdjustmentLayerCoverage::Linear {
                start: crate::geometry::SourcePoint([scan.area().x as f64, scan.area().y as f64]),
                end: crate::geometry::SourcePoint([
                    (scan.area().x + scan.area().width) as f64,
                    (scan.area().y + scan.area().height) as f64,
                ]),
            },
            grade: crate::grade::GradeSettings {
                exposure: 0.7,
                contrast: crate::grade::ContrastSettings {
                    amount: 0.85,
                    ..Default::default()
                },
                ..Default::default()
            },
            enabled: true,
            invert: false,
            strength: 0.8,
        },
        crate::adjustment_layers::AdjustmentLayer::global(crate::grade::GradeSettings {
            contrast: crate::grade::ContrastSettings {
                amount: 1.15,
                ..Default::default()
            },
            saturation: crate::grade::SaturationSettings {
                amount: 0.9,
                ..Default::default()
            },
            ..Default::default()
        }),
    ])
    .unwrap();
    let grade = Arc::new(
        AuthoredPhotograph::new(
            &device.limits(),
            InputSettings::Digital {},
            Default::default(),
            stack.clone(),
            scan.info().transforms.as_shot.unwrap(),
            scan.area(),
        )
        .unwrap(),
    );
    let input = crate::photographic::test_inputs::AuthoredPhotograph::from(grade);
    let generation = AtomicU64::new(1);
    let directory = tempfile::tempdir().unwrap();
    for crop in [
        None,
        Some(crate::crop::Crop {
            center: [
                scan.area().x as f64 + scan.area().width as f64 / 2.,
                scan.area().y as f64 + scan.area().height as f64 / 2.,
            ],
            size: [scan.area().width - 64, scan.area().height - 64],
            angle: 0.13,
        }),
    ] {
        let composition =
            Composition::with_crop(scan.area(), Default::default(), Default::default(), crop)
                .unwrap();
        let frame = FrameRaster::full(composition).unwrap();
        let input = input.clone().with_definition(
            crate::photographic::graph::authoring::Assembly::film(
                film,
                composition.crop().size,
                seed,
            )
            .unwrap(),
        );
        let view = crate::refinement::refine(
            &renderer,
            &device,
            &queue,
            (&scan, None, None),
            input.clone(),
            OutputTarget::Srgb,
            (&generation, 1),
            crate::refinement::ViewRequest {
                area: frame.bounds().unwrap(),
                output: frame.output,
                frame: Some(frame),
            },
        )
        .unwrap()
        .unwrap();
        let actual = crate::rendering::preview::readback::image_pixels(&device, &queue, &view);
        let path = directory.path().join(if crop.is_some() {
            "cropped.tif"
        } else {
            "whole.tif"
        });
        write(
            &renderer,
            &device,
            &queue,
            Request {
                source: &scan,
                reference_ev: None,
                field: None,
                input: InputSettings::Digital {},
                baseline: Default::default(),
                grade: stack.clone(),
                repairs: &[],
                composition,
                format: Format::Tiff(OutputTarget::Srgb),
                luts: Default::default(),
                calculation: Some(std::sync::Arc::new({
                    let definition = crate::photographic::graph::authoring::Assembly::film(
                        film,
                        composition.crop().size,
                        seed,
                    )
                    .unwrap();
                    move |input| definition.compose(input)
                })),
            },
            &path,
            Overwrite::Refuse,
        )
        .unwrap();
        let expected = tiff_pixels(&path);
        assert_eq!(expected.len(), actual.len() * 3);
        for (i, pixel) in actual.iter().enumerate() {
            for c in 0..3 {
                let v = pixel[c].clamp(0., 1.) as f64;
                let encoded = if v <= 0.0031308 {
                    12.92 * v
                } else {
                    1.055 * v.powf(1. / 2.4) - 0.055
                };
                let code = (encoded * 65535.).round() as i32;
                assert!(
                    (code - i32::from(expected[i * 3 + c])).abs() <= 2,
                    "reference/export pixel {i}, channel {c}, cropped={}",
                    crop.is_some()
                );
            }
        }
    }
}
