use antitone::processing::{Calibration, Characteristic, InputPipeline, NegativeInput};
use glam::{DMat3, DVec3};
use std::f64::consts::{LN_10, PI};

// Reflected-light meter (K = 12.5), ideal lens, B&W speed point at Dmin + 0.10.
const SPEED_LIGHT: f64 = 0.18 * 4. * 0.8 / (PI * 12.5);

fn calibration() -> Calibration {
    Calibration {
        dmin: DVec3::new(0.75, 0.48, 0.22),
    }
}

// Use the single B&W record to probe the characteristic without folding
// scanner calibration or the colour-record matrices into its expectations.
fn monochrome(calibration: Calibration, characteristic: Characteristic) -> InputPipeline {
    InputPipeline::new(
        NegativeInput {
            calibration,
            characteristic,
            kind: antitone::processing::NegativeKind::BlackAndWhite,
        },
        DMat3::IDENTITY,
    )
    .unwrap()
}

/// Forward transmission for one exposure in the analytic, pre-tail domain.
fn transmission(shape: Characteristic, exposure: f64) -> f64 {
    let Characteristic {
        gamma,
        toe,
        shoulder,
    } = shape;
    let speed = 10_f64.powf(toe * 0.10 / (gamma - shoulder * 0.10)) - 1.;
    let q = (speed * (exposure / SPEED_LIGHT).powf(toe)).ln_1p();
    (-gamma * q / (toe + shoulder * q / LN_10)).exp()
}

fn close(a: DVec3, b: DVec3) {
    for c in 0..3 {
        assert!(
            (a[c] - b[c]).abs() <= 2e-12 + 2e-11 * b[c].abs(),
            "{a:?} != {b:?}"
        );
    }
}

#[test]
fn material_defaults_select_distinct_characteristics() {
    let colour = Characteristic {
        gamma: 0.60,
        toe: 2.5,
        shoulder: 0.,
    };
    assert_eq!(Characteristic::colour(), colour);
    assert_eq!(NegativeInput::from(calibration()).characteristic, colour);
    let mono = Characteristic {
        gamma: 0.65,
        ..colour
    };
    assert_eq!(Characteristic::black_and_white(), mono);
    assert_eq!(
        NegativeInput::black_and_white(calibration()).characteristic,
        mono
    );
}

#[test]
fn dmin_and_iso_speed_point_hold_across_film_response_shapes() {
    let cal = calibration();
    for toe in [1., 1.125, 2.5, 3.875, 4.] {
        for shoulder in [0., 0.005, 0.02] {
            let shape = Characteristic {
                toe,
                shoulder,
                ..Characteristic::black_and_white()
            };
            let inv = monochrome(cal, shape);
            assert_eq!(inv.apply(cal.dmin).unwrap().rgb, DVec3::ZERO);
            let speed_point = cal.dmin * 10_f64.powf(-0.10);
            close(
                inv.apply(speed_point).unwrap().rgb,
                DVec3::splat(SPEED_LIGHT),
            );
            for e in [0.002, 0.02, 0.2, 1., 2.] {
                let scan = cal.dmin * transmission(shape, e);
                close(inv.apply(scan).unwrap().rgb, DVec3::splat(e));
            }
            let mut previous = DVec3::ZERO;
            for i in 0..=256 {
                let t = (-6. * i as f64 / 256.).exp();
                let v = inv.apply(cal.dmin * t).unwrap().rgb;
                assert!(v.is_finite() && v.cmpge(previous).all());
                let recovered = transmission(shape, v.x);
                assert!((t.log10() - recovered.log10()).abs() <= 2e-12);
                previous = v;
            }
            let zero = inv.apply(DVec3::ZERO).unwrap();
            let below = inv.apply(DVec3::splat(-1.)).unwrap();
            assert_eq!(zero.rgb, below.rgb);
            assert!(zero.rgb.is_finite() && zero.rgb.cmpgt(previous).all());
        }
    }
}

#[test]
fn monochrome_measures_total_transmission_before_density_and_ignores_camera_colour() {
    let cal = Calibration {
        dmin: DVec3::new(0.75, 0.1875, 0.0625),
    };
    let neg = NegativeInput::black_and_white(cal);
    let matrix = DMat3::from_diagonal(DVec3::new(0.2, 2., 1.5));
    let pipeline = InputPipeline::new(neg, matrix).unwrap();
    // Equal totals despite very different channel ratios and single-channel
    // overshoot. Both a mean of ratios and a mean of densities would disagree.
    let half = pipeline.apply(cal.dmin * 0.5).unwrap().rgb;
    assert!(half.x > SPEED_LIGHT);
    assert_eq!(half, DVec3::splat(half.x));
    for scan in [
        DVec3::new(0.125, 0.125, 0.25),
        DVec3::Y * 0.5,
        DVec3::X * 0.5,
    ] {
        assert_eq!(pipeline.apply(scan).unwrap().rgb, half);
    }
    assert_eq!(pipeline.apply(DVec3::Y).unwrap().rgb, DVec3::ZERO);
}

#[test]
fn measured_density_has_no_pedestal_and_stops_at_film_base() {
    let cal = calibration();
    for toe in [1., 2.5, 4.] {
        let shape = Characteristic {
            toe,
            shoulder: 0.02,
            ..Characteristic::black_and_white()
        };
        let inv = monochrome(cal, shape);
        for epsilon in [-1e-7, -1e-12, 0., 1e-12, 1e-7] {
            let t = 1. + epsilon;
            let v = inv.apply(cal.dmin * t).unwrap().rgb;
            assert!(v.is_finite());
            if epsilon < 0. {
                assert!(v.min_element() > 0.);
                assert!((transmission(shape, v.x) - t).abs() < 1e-14);
            } else {
                assert_eq!(v, DVec3::ZERO);
            }
        }
    }
}

#[test]
fn invalid_shapes_and_nonfinite_samples_have_no_photographic_interpretation() {
    for mut neg in [
        NegativeInput::from(calibration()),
        NegativeInput::black_and_white(calibration()),
    ] {
        let pipeline = InputPipeline::new(neg, DMat3::IDENTITY).unwrap();
        assert!(pipeline.apply(DVec3::splat(f64::NAN)).is_err());
        for (toe, shoulder) in [
            (0.99, 0.),
            (4.01, 0.),
            (f64::NAN, 0.),
            (2.5, -0.001),
            (2.5, 0.0201),
            (2.5, f64::INFINITY),
        ] {
            neg.characteristic.toe = toe;
            neg.characteristic.shoulder = shoulder;
            assert!(InputPipeline::new(neg, DMat3::IDENTITY).is_err());
        }
    }
}

#[test]
fn inversion_is_independent_of_camera_units_and_source_quantization() {
    let calibration = Calibration {
        dmin: DVec3::new(0.8, 0.4, 0.2),
    };
    for mut neg in [
        NegativeInput::from(calibration),
        NegativeInput::black_and_white(calibration),
    ] {
        neg.characteristic.shoulder = 0.02;
        let reference = InputPipeline::new(neg, DMat3::IDENTITY).unwrap();
        for scale in [1e-8, 0.25, 1., 65535., 1e8] {
            let mut scaled = neg;
            scaled.calibration.dmin *= scale;
            let inversion = InputPipeline::new(scaled, DMat3::IDENTITY).unwrap();
            for sample in [
                calibration.dmin * 1.1,
                calibration.dmin,
                calibration.dmin * 0.05,
                calibration.dmin * 0.005,
                DVec3::new(0.1, 0.04, 0.06),
                DVec3::splat(1e-12),
                DVec3::ZERO,
            ] {
                close(
                    inversion.apply(sample * scale).unwrap().rgb,
                    reference.apply(sample).unwrap().rgb,
                );
            }
        }
    }
}

#[test]
fn zero_light_has_a_finite_tangent_continuation_not_a_source_code_floor() {
    // For toe=gamma=1 and no shoulder, the response is (1/s - 1) divided by
    // its speed-point value scaled by the gray-to-speed exposure ratio.
    let divisor = (10_f64.powf(0.10) - 1.) / SPEED_LIGHT;
    let calibration = Calibration { dmin: DVec3::ONE };
    let inversion = monochrome(
        calibration,
        Characteristic {
            gamma: 1.,
            toe: 1.,
            shoulder: 0.,
        },
    );
    let white = 65536.;
    let join = 1. / (1. + divisor * white);
    let slope = white + 1. / divisor;
    for fraction in [1., 0.75, 0.5, 0.25, 0.] {
        close(
            inversion.apply(DVec3::splat(join * fraction)).unwrap().rgb,
            DVec3::splat(white + slope * (1. - fraction)),
        );
    }
    let epsilon = join * 1e-5;
    let at = inversion.apply(DVec3::splat(join)).unwrap().rgb.x;
    let left = inversion.apply(DVec3::splat(join - epsilon)).unwrap().rgb.x;
    let right = inversion.apply(DVec3::splat(join + epsilon)).unwrap().rgb.x;
    assert!(((left - at) / (at - right) - 1.).abs() < 2e-5);
}

#[test]
fn strongest_shoulder_joins_the_transmission_tangent_before_the_rational_pole() {
    let cal = Calibration { dmin: DVec3::ONE };
    let shape = Characteristic {
        toe: 2.5,
        shoulder: 0.02,
        gamma: 0.1,
    };
    let inversion = monochrome(cal, shape);
    let join_light = 65536.;
    let join = cal.dmin * transmission(shape, join_light);
    let pole = (-shape.gamma * LN_10 / shape.shoulder).exp();
    assert!(join.min_element() > pole);

    close(inversion.apply(join).unwrap().rgb, DVec3::splat(join_light));
    let epsilon = 1e-6;
    let left = inversion.apply(join * (1. - epsilon)).unwrap().rgb.x;
    let right = inversion.apply(join * (1. + epsilon)).unwrap().rgb.x;
    let left_slope = (left - join_light) / epsilon;
    assert!(left_slope > 0.);
    assert!((left_slope / ((join_light - right) / epsilon) - 1.).abs() < 1e-4);
    close(
        inversion.apply(join * 0.5).unwrap().rgb,
        (inversion.apply(join).unwrap().rgb + inversion.apply(DVec3::ZERO).unwrap().rgb) * 0.5,
    );
    let at_pole = inversion.apply(DVec3::splat(pole)).unwrap().rgb;
    assert!(at_pole.is_finite() && at_pole.cmpgt(DVec3::splat(left)).all());
}
