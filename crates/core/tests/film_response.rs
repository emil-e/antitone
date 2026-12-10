#[path = "support/negative_response.rs"]
mod negative_response;

use antitone::{
    color::Balance,
    processing::{Calibration, DEFAULT_GAMMA, Inversion, NegativeInput, Response},
    sampling::{film_neutral, mean},
};
use glam::DVec3;
use negative_response::{GRAY_TO_SPEED_EXPOSURE, scan_for_positive};

fn calibration() -> Calibration {
    Calibration {
        dmin: DVec3::new(0.75, 0.48, 0.22),
    }
}

fn negative(cal: Calibration, response: Response, gamma: f64, balance: Balance) -> NegativeInput {
    NegativeInput {
        calibration: cal,
        response,
        gamma,
        gamma_balance: balance,
    }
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
fn response_defaults_are_explicit() {
    assert_eq!(
        Response::film(),
        Response {
            toe: 2.5,
            shoulder: 0.
        }
    );
    assert_eq!(DEFAULT_GAMMA, 0.60);
}

#[test]
fn dmin_and_iso_speed_point_hold_across_film_response_shapes() {
    let cal = calibration();
    for toe in [1., 1.125, 2.5, 3.875, 4.] {
        for shoulder in [0., 0.005, 0.02] {
            let neg = negative(
                cal,
                Response { toe, shoulder },
                DEFAULT_GAMMA,
                Balance::default(),
            );
            let inv = Inversion::new(neg).unwrap();
            assert_eq!(inv.apply(cal.dmin).unwrap().rgb, DVec3::ZERO);
            let speed_point = cal.dmin * 10_f64.powf(-0.15);
            close(
                inv.apply(speed_point).unwrap().rgb,
                DVec3::splat(0.18 / GRAY_TO_SPEED_EXPOSURE),
            );
            for e in [0.002, 0.02, 0.2, 1., 2.] {
                let e = DVec3::splat(e);
                close(inv.apply(scan_for_positive(neg, e)).unwrap().rgb, e);
            }
            let mut previous = DVec3::ZERO;
            for i in 0..=256 {
                let scan = cal.dmin * (-6. * i as f64 / 256.).exp();
                let v = inv.apply(scan).unwrap().rgb;
                assert!(v.is_finite() && v.cmpge(previous).all());
                let recovered = scan_for_positive(neg, v);
                for c in 0..3 {
                    let density = (cal.dmin[c] / scan[c]).log10();
                    let recovered_density = (cal.dmin[c] / recovered[c]).log10();
                    assert!((density - recovered_density).abs() <= 2e-12);
                }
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
fn signed_continuation_has_no_pedestal_or_above_base_clamp() {
    let cal = calibration();
    for toe in [1., 2.5, 4.] {
        let neg = negative(
            cal,
            Response {
                toe,
                shoulder: 0.02,
            },
            DEFAULT_GAMMA,
            Balance::default(),
        );
        let inv = Inversion::new(neg).unwrap();
        for epsilon in [-1e-7, -1e-12, 0., 1e-12, 1e-7] {
            let scan = cal.dmin * (1. + epsilon);
            let v = inv.apply(scan).unwrap();
            assert!(v.rgb.is_finite());
            for c in 0..3 {
                assert_eq!(
                    v.rgb[c].signum(),
                    if epsilon == 0. {
                        0_f64.signum()
                    } else {
                        -epsilon.signum()
                    }
                );
            }
            close(scan_for_positive(neg, v.rgb), scan);
        }
    }
}

#[test]
fn invalid_shapes_and_nonfinite_samples_have_no_photographic_interpretation() {
    let cal = calibration();
    for (toe, shoulder) in [
        (0.99, 0.),
        (4.01, 0.),
        (f64::NAN, 0.),
        (2.5, -0.001),
        (2.5, 0.0201),
        (2.5, f64::INFINITY),
    ] {
        assert!(
            Inversion::new(negative(
                cal,
                Response { toe, shoulder },
                DEFAULT_GAMMA,
                Balance::default()
            ))
            .is_err()
        );
    }
    assert!(
        Inversion::new(negative(
            cal,
            Response::film(),
            DEFAULT_GAMMA,
            Balance::default()
        ))
        .unwrap()
        .apply(DVec3::splat(f64::NAN))
        .is_err()
    );
}

#[test]
fn inversion_is_independent_of_camera_units_and_source_quantization() {
    let calibration = Calibration {
        dmin: DVec3::new(0.8, 0.4, 0.2),
    };
    let response = Response {
        toe: 2.5,
        shoulder: 0.02,
    };
    let reference =
        Inversion::new(negative(calibration, response, 0.6, Balance::default())).unwrap();
    for scale in [1e-8, 0.25, 1., 65535., 1e8] {
        let scaled = Calibration {
            dmin: calibration.dmin * scale,
        };
        let inversion =
            Inversion::new(negative(scaled, response, 0.6, Balance::default())).unwrap();
        for sample in [
            calibration.dmin * 1.1,
            calibration.dmin,
            calibration.dmin * 0.05,
            calibration.dmin * 0.005,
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

#[test]
fn zero_light_has_a_finite_tangent_continuation_not_a_source_code_floor() {
    // For toe=gamma=1 and no shoulder, the response is (1/s - 1) divided by
    // its speed-point value scaled by the gray-to-speed exposure ratio.
    let divisor = (10_f64.powf(0.15) - 1.) * GRAY_TO_SPEED_EXPOSURE / 0.18;
    let calibration = Calibration { dmin: DVec3::ONE };
    let inversion = Inversion::new(negative(
        calibration,
        Response {
            toe: 1.,
            shoulder: 0.,
        },
        1.,
        Balance::default(),
    ))
    .unwrap();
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
    let neg = negative(
        cal,
        Response {
            toe: 2.5,
            shoulder: 0.02,
        },
        0.1,
        Balance::default(),
    );
    let inversion = Inversion::new(neg).unwrap();
    let join_light = 65536.;
    let join = scan_for_positive(neg, DVec3::splat(join_light));
    let pole = (-neg.gamma * std::f64::consts::LN_10 / neg.response.shoulder).exp();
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

#[test]
fn neutral_fit_uses_actual_response_and_keeps_unrelated_settings() {
    let cal = calibration();
    for response in [
        Response::film(),
        Response {
            toe: 3.875,
            shoulder: 0.02,
        },
    ] {
        let truth = negative(
            cal,
            response,
            DEFAULT_GAMMA,
            Balance {
                warmth: 0.2,
                tint: -0.1,
            },
        );
        let patch: Vec<_> = [0.02, 0.05, 0.1, 0.25]
            .map(|e| scan_for_positive(truth, DVec3::splat(e)))
            .into();
        let initial = negative(cal, response, DEFAULT_GAMMA, Balance::default());
        let balance = film_neutral(initial, &patch, glam::DMat3::IDENTITY).unwrap();
        assert!((balance.warmth - truth.gamma_balance.warmth).abs() < 1e-8);
        assert!((balance.tint - truth.gamma_balance.tint).abs() < 1e-8);
        let fitted = negative(cal, response, DEFAULT_GAMMA, balance);
        let values: Vec<_> = patch
            .iter()
            .map(|s| Inversion::new(fitted).unwrap().apply(*s).unwrap().rgb)
            .collect();
        let rgb = mean(&values).unwrap();
        assert!((rgb.max_element() - rgb.min_element()).abs() < 1e-9);
        assert_eq!(initial.response, response);
        assert_eq!(initial.gamma, DEFAULT_GAMMA);
        assert!(film_neutral(initial, &[cal.dmin], glam::DMat3::IDENTITY).is_err());
    }
}
