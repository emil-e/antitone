use super::*;
use crate::{
    color::Balance,
    photographic::test_support::{block_readback, render_context},
    processing::{Characteristic, InputPipeline, NegativeKind},
};
use glam::DVec3;

struct CameraLight(Vec<[f32; 4]>);

impl Source for CameraLight {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(CellRegion::new([9, 13], [self.0.len() as u32, 1])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        assert_eq!(region, self.domain().finite().unwrap());
        Ok(self.0.clone())
    }
}

fn read(context: &Context, queue: &crate::gpu::submission::Queue, image: Value) -> Vec<DVec3> {
    let bounds = image.domain().finite().unwrap();
    block_readback::read(context, queue, image, bounds, [bounds.width, 1])
        .into_iter()
        .map(|[r, g, b, coverage]| {
            assert_eq!(coverage, 0.);
            let rgb = DVec3::new(r.into(), g.into(), b.into());
            assert!(rgb.is_finite());
            rgb
        })
        .collect()
}

#[test]
fn silver_combines_light_before_the_log_and_extends_the_inverse_to_zero_light() {
    let (_, queue, renderer) = render_context();
    let calibration = Calibration {
        dmin: DVec3::new(0.25, 1., 0.75),
    };
    let input = NegativeInput {
        characteristic: Characteristic {
            gamma: 1.,
            toe: 1.,
            shoulder: 0.,
        },
        ..NegativeInput::black_and_white(calibration)
    };
    let camera = source(Arc::new(CameraLight(vec![
        [0.75, 0., 0.25, 0.],
        [0.125, 0.5, 0.375, 0.],
        [0.5, 1.5, 0., 0.],
        [0., 0., 0., 0.],
        [2., 2., 2., 0.],
    ])));
    let non_neutral = DMat3::from_diagonal(DVec3::new(2., 1., 0.5));
    let image = positive(camera, input, non_neutral).unwrap();
    let values = read(renderer.evaluation(), &queue, image);

    // With unit toe and gamma the unscaled inverse is 1/T - 1. Its
    // tangent at exposure E reaches 2E + 1/divisor at zero transmission.
    let divisor = crate::photographic::test_inputs::silver_divisor(1.);
    let endpoint = 2. * 65536. + divisor.recip();
    for (rgb, expected) in values
        .iter()
        .zip([divisor.recip(), divisor.recip(), 0., endpoint, 0.])
    {
        assert_eq!(rgb.x, rgb.y);
        assert_eq!(rgb.y, rgb.z);
        assert!(
            (rgb.x - expected).abs() <= 2e-6 * expected,
            "{rgb:?} != {expected}"
        );
    }
}

#[test]
fn scanner_measurements_clip_each_channel_independently_before_characterization() {
    let (_, queue, renderer) = render_context();
    let calibration = Calibration {
        dmin: DVec3::new(1e-37, 0.5, 1.),
    };
    let samples = [
        [64., 0.25, 0.125, 0.],
        [1e-37, 0.25, 0.125, 0.],
        [64., 0.75, 1.5, 0.],
        [0., 0.5, 1., 0.],
        [0., 0., 0., 0.],
    ];
    let camera = source(Arc::new(CameraLight(samples.to_vec())));
    let matrix = crate::photographic::graph::test_support::matrix();
    for capture_setup in [
        CaptureSetup::default(),
        CaptureSetup::CameraRgb {},
        CaptureSetup::ScannerWhite {},
        CaptureSetup::ScannerRgb {},
    ] {
        let image =
            corrected_densities(camera.clone(), calibration, capture_setup, matrix).unwrap();
        assert_eq!(
            camera.domain().finite().unwrap(),
            image.domain().finite().unwrap()
        );
        assert_eq!(camera.domain().grid, image.domain().grid);
        let densities = read(renderer.evaluation(), &queue, image);
        assert_eq!(
            densities[0], densities[1],
            "the first channel exceeds its base"
        );
        assert!(
            densities[0].length() > 0.5,
            "the other two measurements survive"
        );
        assert_eq!(densities[2], DVec3::ZERO);
        assert!(densities[3].max_element() > 10.);
        assert!(densities[4].min_element() > 10.);
        for (sample, actual) in samples.into_iter().zip(densities) {
            let [r, g, b, _] = sample;
            let scan = DVec3::new(r.into(), g.into(), b.into());
            let expected =
                crate::processing::corrected_densities(scan, calibration, capture_setup, matrix)
                    .unwrap();
            let tolerance = 2e-5 * expected.abs().max_element().max(1.);
            assert!(
                actual.abs_diff_eq(expected, tolerance),
                "{actual:?} != {expected:?}"
            );
        }
    }
}

#[test]
fn ordered_rgb_uses_channel_sums_even_when_the_single_capture_light_changes() {
    use crate::{
        image_recipe::NeutralRecipe,
        source_recipe::{Inputs, SourceRecipe},
    };

    let (_, queue, renderer) = render_context();
    let matrix = crate::capture::camera_basis::srgb_to_ap1();
    let info = crate::capture::CaptureInfo::synthetic([9, 13, 1, 1], matrix.to_cols_array_2d());
    let capture = Inputs::Capture(info.into());
    let triple = SourceRecipe::from_bindings(Inputs::Rgb(Box::new(std::array::from_fn(|_| {
        capture.clone()
    }))))
    .unwrap();
    // The identical viewing transform must not identify a single capture as RGB sums.
    let single = SourceRecipe::from_bindings(capture).unwrap();
    assert_eq!(single.transforms().unity, triple.transforms().unity);

    // Independent least-squares fit to the mean of the per-camera, per-band
    // densities: net APD (.57, .44, .28) predicts these three transmissions.
    let transmission = [0.32500329307643744, 0.38048905701043784, 0.5205856387104351];
    let calibration = Calibration { dmin: DVec3::ONE };
    let light = crate::photographic::graph::source::rgb(transmission.map(|v| {
        let v = v as f32;
        source(Arc::new(CameraLight(vec![[
            v * 0.25,
            v * 0.5,
            v * 0.25,
            0.,
        ]])))
    }))
    .unwrap();
    let render = |source: &SourceRecipe, capture_setup| {
        let negative = NegativeInput {
            calibration,
            kind: NegativeKind::Colour {
                capture_setup,
                gamma_balance: Balance::default(),
            },
            characteristic: Characteristic::colour(),
        };
        let recipe = NeutralRecipe::new(source.clone(), negative.into(), None);
        InputTransform::from_recipe(&recipe)
            .unwrap()
            .positive(light.clone())
            .unwrap()
    };
    let rgb = CaptureSetup::CameraRgb {};
    let white = CaptureSetup::default();
    let summed = render(&triple, white);
    for setup in [
        rgb,
        CaptureSetup::ScannerWhite {},
        CaptureSetup::ScannerRgb {},
    ] {
        assert!(summed.same_definition(&render(&triple, setup)));
    }
    assert!(!summed.same_definition(&render(&single, rgb)));
    let separated = render(&single, CaptureSetup::ScannerRgb {});
    assert!(!separated.same_definition(&summed));
    assert!(!separated.same_definition(&render(&single, rgb)));
    assert!(!render(&single, white).same_definition(&render(&single, rgb)));
    let density = crate::processing::corrected_densities(
        DVec3::from_array(transmission),
        calibration,
        rgb,
        triple.scan_basis(),
    )
    .unwrap();
    assert!(density.abs_diff_eq(DVec3::new(0.57, 0.44, 0.28), 1e-10));
    // Apply the colour reference characteristic and the two film-basis
    // matrices to that APD patch, independently of scanner inversion.
    let expected = DVec3::new(0.121547120179, 0.093502798667, 0.057398346279);
    let actual = read(renderer.evaluation(), &queue, summed)[0];
    assert!(actual.abs_diff_eq(expected, 2e-6), "{actual:?}");
}

#[test]
fn balanced_colour_reaches_signed_hdr_working_light_without_a_pixel_black_cutoff() {
    let (_, queue, renderer) = render_context();
    let calibration = Calibration { dmin: DVec3::ONE };
    let matrix = crate::photographic::graph::test_support::matrix();
    let samples = [
        [1.5, 1., 0.01, 0.],
        [1., 1., 0.01, 0.],
        [0.16, 0.35, 0.21, 0.],
        [1., 1., 1., 0.],
        [0., 0., 0., 0.],
    ];
    let camera = source(Arc::new(CameraLight(samples.to_vec())));
    for capture_setup in [CaptureSetup::default(), CaptureSetup::CameraRgb {}] {
        let input = NegativeInput {
            calibration,
            kind: NegativeKind::Colour {
                capture_setup,
                gamma_balance: Balance {
                    warmth: 0.4,
                    tint: 0.12,
                },
            },
            characteristic: Characteristic {
                gamma: 0.7,
                toe: 2.5,
                shoulder: 0.02,
            },
        };
        let image = positive(camera.clone(), input, matrix).unwrap();
        let colours = read(renderer.evaluation(), &queue, image);
        assert_eq!(colours[0], colours[1]);
        assert!(colours[0].z > 1., "dense blue survives: {:?}", colours[0]);
        assert!(colours[0].y < 0., "signed AP1 survives: {:?}", colours[0]);
        assert_eq!(colours[3], DVec3::ZERO);
        assert!(colours[4].max_element() > 65536.);
        let reference = InputPipeline::new(input, matrix).unwrap();
        for (sample, actual) in samples.into_iter().zip(colours) {
            let [r, g, b, _] = sample;
            let expected = reference
                .apply(DVec3::new(r.into(), g.into(), b.into()))
                .unwrap()
                .rgb;
            let tolerance = 2e-5 * expected.abs().max_element();
            assert!(
                actual.abs_diff_eq(expected, tolerance),
                "{actual:?} != {expected:?}"
            );
        }
    }
}
