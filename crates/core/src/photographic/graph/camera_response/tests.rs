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
    for illumination in [Illumination::default(), Illumination::NarrowbandRgb {}] {
        let image = corrected_densities(camera.clone(), calibration, illumination, matrix).unwrap();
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
                crate::processing::corrected_densities(scan, calibration, illumination, matrix)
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
    for illumination in [Illumination::default(), Illumination::NarrowbandRgb {}] {
        let input = NegativeInput {
            calibration,
            kind: NegativeKind::Colour {
                illumination,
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
