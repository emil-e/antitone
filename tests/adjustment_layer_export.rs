#![cfg(all(
    feature = "project",
    feature = "export",
    feature = "ocio-reference",
    target_os = "macos"
))]

#[path = "support/ocio.rs"]
mod ocio;
use ocio::CpuRenderer;
#[path = "support/reference_export.rs"]
mod reference_export;
use antitone::adjustment_layers::AdjustmentLayerSettings;
use antitone::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage, AdjustmentLayerPipeline},
    color::ap1_to_ap0,
    crop::Crop,
    export::{ExrPrecision, Overwrite},
    frame_raster::FrameRaster,
    geometry::{
        Composition, Flips, PhotoOrientation, QuarterTurns, RollOrientation, SourcePoint,
        SourceRegion,
    },
    processing::{Calibration, InputSettings, RollSettings},
    project::{AdjustmentLayers, Development, Project, Save, Source, SourceDevelopment, SourceId},
    rendering::OutputTarget,
    sampling::weighted_mean_iter,
};
use exr::prelude::*;
use glam::{DMat3, DVec3};
use tiff::decoder::{Decoder, DecodingResult};
#[path = "support/photographic_reference/colour.rs"]
mod reference;

#[test]
fn persisted_locals_export_at_source_centres_before_rotated_reconstruction() {
    let directory = tempfile::tempdir().unwrap();
    let area = SourceRegion {
        x: 10,
        y: 20,
        width: 6,
        height: 6,
    };
    let calibration = Calibration {
        dmin: DVec3::splat(0.2),
        dmax: DVec3::splat(0.02),
    };
    let mut project = Project {
        input: InputSettings::negative(calibration),
        ..Project::default()
    };
    let mut layers = AdjustmentLayers::with_global(AdjustmentLayerSettings {
        contrast: 1.15,
        ..AdjustmentLayerSettings::default()
    });
    layers
        .add(
            "Linear exposure".into(),
            AdjustmentLayer {
                mask: AdjustmentLayerCoverage::Linear {
                    start: SourcePoint([10., 20.]),
                    end: SourcePoint([16., 20.]),
                },
                photo: AdjustmentLayerSettings {
                    exposure: 2.,
                    ..AdjustmentLayerSettings::default()
                },
                enabled: true,
                invert: false,
                strength: 1.,
            },
        )
        .unwrap();
    layers
        .add(
            "Radial saturation".into(),
            AdjustmentLayer {
                mask: AdjustmentLayerCoverage::Radial {
                    center: SourcePoint([13., 23.]),
                    radii: [4., 2.],
                    angle: 0.,
                    feather: 1.,
                },
                photo: AdjustmentLayerSettings {
                    saturation: 2.,
                    vibrance: 0.4,
                    ..AdjustmentLayerSettings::default()
                },
                enabled: true,
                invert: false,
                strength: 1.,
            },
        )
        .unwrap();
    let id = project
        .add_source(Source {
            id: SourceId(0),
            capture_time: None,
            development_mode: antitone::project::DevelopmentMode::Unity,
            path: "read-only-not-loaded.ARW".into(),
            development: SourceDevelopment {
                decode: Development::new([1.; 4]),
                dimensions: [20, 30],
                active_area: [10, 20, 6, 6],
                camera_model: "test-camera".into(),
                camera_to_ap1: DMat3::IDENTITY.to_cols_array_2d(),
            },

            adjustment_layers: Some(layers),
            repairs: Default::default(),
            orientation: PhotoOrientation {
                turns: QuarterTurns::One,
                flips: Flips {
                    horizontal: true,
                    vertical: false,
                },
            },
            crop: Some(Crop {
                center: [13., 23.],
                size: [3, 2],
                angle: std::f64::consts::FRAC_PI_4,
            }),
        })
        .unwrap();
    let path = directory.path().join("grade.json");
    project.save(&path, Save::New).unwrap();
    let loaded = Project::load(&path).unwrap();
    let source = loaded.source(id).unwrap();
    let composition = Composition::with_crop(
        area,
        RollOrientation::default(),
        source.orientation,
        source.crop,
    )
    .unwrap();
    let grade = source.grade_snapshot().unwrap();
    let spatial = AdjustmentLayerPipeline::new(
        InputSettings::negative(calibration),
        loaded.roll,
        grade,
        DMat3::IDENTITY,
    )
    .unwrap();
    let global = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(
            source.adjustment_layers.as_ref().unwrap().layers[0]
                .adjustment
                .photo,
        ),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            InputSettings::negative(calibration),
            RollSettings::default(),
            layers,
            DMat3::IDENTITY,
        )
    })
    .unwrap();
    let camera = |x: u32, y: u32| {
        DVec3::new(
            0.3 + f64::from(x - 10) * 0.01,
            0.02 + f64::from(y - 20) * 0.02,
            0.001 + f64::from(x - 10) * 0.025,
        )
    };
    // Independent coverage/exposure/saturation oracle, not the local evaluator.
    let expected_pixel = |x: u32, y: u32| {
        let rgb = global.apply(camera(x, y), [x, y]).unwrap().rgb;
        let t = (f64::from(x) + 0.5 - 10.) / 6.;
        let exposure = 2. * t * t * (3. - 2. * t);
        let rgb = rgb * exposure.exp2();
        let rx = (f64::from(x) + 0.5 - 13.) / 4.;
        let ry = (f64::from(y) + 0.5 - 23.) / 2.;
        let t = (1. - (rx * rx + ry * ry).sqrt()).clamp(0., 1.);
        let weight = t * t * (3. - 2. * t);
        reference::saturation(rgb, 1. + weight, 0.4 * weight).unwrap()
    };
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let actual = spatial.apply(camera(x, y), [x, y]).unwrap().rgb;
            let expected = expected_pixel(x, y);
            for c in 0..3 {
                assert!((actual[c] - expected[c]).abs() <= 2e-12 + 2e-11 * expected[c].abs());
            }
        }
    }
    let raster = FrameRaster::full(composition).unwrap();
    let [width, height] = composition.size();
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let path = directory.path().join(format!("local-{target:?}.tif"));
        crate::reference_export::tiff_composed(
            &path,
            composition,
            target,
            Overwrite::Refuse,
            |x, y| spatial.apply(camera(x, y), [x, y]).map(|pixel| pixel.rgb),
        )
        .unwrap();
        let mut decoder = Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
        assert_eq!(decoder.dimensions().unwrap(), (width, height));
        let DecodingResult::U16(actual) = decoder.read_image().unwrap() else {
            panic!()
        };
        let renderer = CpuRenderer::new(target).unwrap();
        let mut expected = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let pixels: Vec<_> = raster
                    .footprint([x, y])
                    .unwrap()
                    .pixels(area)
                    .unwrap()
                    .collect();
                let rgb: Vec<_> = pixels
                    .iter()
                    .map(|([sx, sy], _)| expected_pixel(*sx, *sy))
                    .collect();
                let rendered = renderer.render(&rgb).unwrap();
                let mean = weighted_mean_iter(
                    rendered
                        .iter()
                        .zip(&pixels)
                        .map(|(rgb, (_, w))| Ok((rgb.as_dvec3(), *w))),
                )
                .unwrap()
                .as_vec3();
                expected.extend(target.encode_u16(&[mean]).unwrap()[0]);
            }
        }
        assert_eq!(actual, expected);
    }
    for precision in [ExrPrecision::Half, ExrPrecision::Full] {
        let path = directory.path().join(format!("local-{precision:?}.exr"));
        crate::reference_export::exr_composed(
            &path,
            composition,
            precision,
            Overwrite::Refuse,
            |x, y| spatial.apply(camera(x, y), [x, y]).map(|pixel| pixel.rgb),
        )
        .unwrap();
        let image = read_first_flat_layer_from_file(path).unwrap();
        let mut signed = false;
        let mut hdr = false;
        for channel in &image.layer_data.channel_data.list {
            let c = match channel.name.to_string().as_str() {
                "R" => 0,
                "G" => 1,
                "B" => 2,
                _ => panic!(),
            };
            for y in 0..height {
                for x in 0..width {
                    let expected = ap1_to_ap0()
                        * weighted_mean_iter(
                            raster
                                .footprint([x, y])
                                .unwrap()
                                .pixels(area)
                                .unwrap()
                                .map(|([sx, sy], w)| Ok((expected_pixel(sx, sy), w))),
                        )
                        .unwrap();
                    signed |= expected[c] < 0.;
                    hdr |= expected[c] > 1.;
                    let i = (y * width + x) as usize;
                    match &channel.sample_data {
                        FlatSamples::F16(values) => {
                            assert_eq!(values[i], half::f16::from_f64(expected[c]))
                        }
                        FlatSamples::F32(values) => assert_eq!(values[i], expected[c] as f32),
                        _ => panic!(),
                    }
                }
            }
        }
        assert!(
            signed && hdr,
            "fixture must exercise signed/HDR AP0: signed={signed}, hdr={hdr}"
        );
    }
}
