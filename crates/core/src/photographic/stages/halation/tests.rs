use super::*;
use reference::apply;

#[test]
fn impulse_matches_authored_channel_fractions_and_discrete_taps() {
    // sigma makes the unnormalized Gaussian taps exactly 2^(-i^2), truncated at +/-4.
    let sigma = 1. / (2. * 2_f64.ln()).sqrt();
    let normalization: f64 = 1. + 2. * (0.5 + 1. / 16. + 1. / 512. + 1. / 65536.);
    let center_weight = 1. / normalization.powi(2);
    // The tail extends 20 cells. Keep the whole response inside the test image.
    let tail_weight = |d: i32| 0.5_f64.powf((f64::from(d) * 26.16 / 150.).powi(2));
    let tail_center = 1. / (-20..=20).map(tail_weight).sum::<f64>().powi(2);
    let center = 21 * 43 + 21;
    let mut input = vec![[0.; 4]; 43 * 43];
    input[center] = [1., 2., 4., 13.];
    let output = apply(&input, [43, 43], [sigma; 2], 0.2, 0);
    for (c, alpha) in [1. / 6., 14. / 139., 0.].into_iter().enumerate() {
        let peak = input[center][c];
        let direct = peak * (1. - alpha);
        for (offset, core) in [
            (0, center_weight),
            (1, center_weight * 0.5),
            (5, 0.),
            (20, 0.),
        ] {
            let weight = 0.98 * core + 0.02 * tail_center * tail_weight(offset);
            let expected = peak * alpha * weight + if offset == 0 { direct } else { 0. };
            assert!((output[center + offset as usize][c] - expected).abs() < 1e-14);
        }
        assert_eq!(output[center + 21][c], 0.);
        assert!((output.iter().map(|p| p[c]).sum::<f64>() - peak).abs() < 1e-14);
    }
    assert_eq!(output[center][3], 13.);
}

#[test]
fn constant_signed_fields_and_zero_strength_are_identity() {
    for pixel in [[0.; 4], [0.18, 2., 64., 7.], [-2., -0.1, 4., 1.]] {
        let input = vec![pixel; 35];
        for strength in [0., 0.2, 2.] {
            let output = apply(&input, [7, 5], [1.3, 0.6], strength, 0);
            for p in output {
                for c in 0..4 {
                    assert!((p[c] - pixel[c]).abs() < 1e-13);
                }
            }
        }
    }
}

#[test]
fn negative_light_is_retained_but_cannot_seed_a_halo() {
    let mut input = vec![[0.; 4]; 81];
    input[40] = [-4., -2., -1., 3.];
    assert_eq!(apply(&input, [9, 9], [1.; 2], 0.2, 0), input);
    input[39] = [8., 4., 2., 0.];
    let output = apply(&input, [9, 9], [1.; 2], 0.2, 0);
    for c in 0..2 {
        assert!(output[40][c] > input[40][c]);
        assert!(output[40][c] < 0.);
    }
    for (actual, original) in output.iter().zip(&input) {
        assert_eq!(actual[2], original[2], "blue light is not redistributed");
    }
}

#[test]
fn scale_and_support_use_declared_raster_pitch() {
    let parameters = HalationParameters {
        sigma: 7.5,
        strength: 0.2,
    };
    // Four times the wide sigma is just over 172: include the outermost tap.
    assert_eq!(parameters.support([1.; 2]), Support([173; 2]));
    assert_eq!(parameters.support([2., 4.]), Support([87, 44]));
    assert_eq!(
        HalationParameters {
            strength: 0.,
            ..parameters
        }
        .support([1.; 2]),
        Support::NONE
    );
    for (actual, expected) in parameters
        .fractions()
        .into_iter()
        .zip([1. / 6., 14. / 139., 0.])
    {
        assert!((actual - expected).abs() < 1e-16);
    }
}

#[test]
fn strength_uses_endpoints_without_changing_the_size_contract() {
    let mut settings = HalationSettings {
        enabled: true,
        strength: f64::MAX,
        ..Default::default()
    };
    let full = settings.parameters([200, 300]).unwrap().unwrap();
    assert_eq!(full.strength, 1.);
    assert_eq!(full.fractions()[0], 0.5);

    settings.size = 0.;
    assert!(settings.parameters([200, 300]).is_err());
    settings.strength = -1.;
    assert_eq!(settings.parameters([200, 300]).unwrap(), None);

    for strength in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        settings.strength = strength;
        assert_eq!(settings.parameters([200, 300]).unwrap(), None);
    }
}

#[test]
fn rejects_nonfinite_or_negative_model_parameters() {
    for (sigma, strength) in [
        (0., 0.2),
        (-1., 0.2),
        (f64::INFINITY, 0.2),
        (1., -0.1),
        (1., f64::NAN),
    ] {
        assert!(HalationParameters { sigma, strength }.validate().is_err());
    }
}
