use super::reference::{contrast_mix, decode, encode, from_oklab, saturation, to_oklab};
use antitone::color::AP1_TO_XYZ;
use glam::DVec3;

const FOOT: f64 = 1. / 32768.;

fn near(a: DVec3, b: DVec3) {
    assert!(
        (a - b).abs().max_element() <= 2e-12 * (1. + b.abs().max_element()),
        "{a:?} != {b:?}"
    );
}

fn inputs() -> Vec<DVec3> {
    let mut out = vec![DVec3::new(1., -0.4, 0.02), DVec3::new(-1., -0.2, -0.01)];
    let w = AP1_TO_XYZ.transpose().y_axis;
    for l in [-1., -1e-12, 0., 1e-12, 0.0078125, 0.18, 1., 16., 1e10] {
        out.push(DVec3::splat(l));
        out.push(DVec3::new(l + 0.02, l - 0.02 * w.x / w.y, l));
    }
    out
}

#[test]
fn identity_is_exact_for_contrast_mix_and_saturation() {
    for rgb in inputs() {
        for mix in [0., 0.25, 0.5, 0.75, 1.] {
            assert_eq!(contrast_mix(rgb, 1., 0.18, mix).unwrap(), rgb);
        }
        assert_eq!(saturation(rgb, 1., 0.).unwrap(), rgb);
    }
}

#[test]
fn saturation_reference_preserves_oklab_lightness_and_hue() {
    for rgb in inputs() {
        let before = to_oklab(rgb);
        for amount in [0., 0.7, 1.3, 2.] {
            let after = to_oklab(saturation(rgb, amount, 0.).unwrap());
            near(
                after,
                DVec3::new(before.x, amount * before.y, amount * before.z),
            );
        }
    }
}

#[test]
fn invalid_values_and_overflow_reject_without_clamps() {
    for amount in [f64::NAN, f64::INFINITY, -1., 3.] {
        assert!(contrast_mix(DVec3::ONE, amount, 0.18, 0.).is_err());
        assert!(saturation(DVec3::ONE, amount, 0.).is_err());
    }
    assert!(contrast_mix(DVec3::splat(f64::MAX), 1.5, 0.18, 0.).is_err());
    assert!(saturation(DVec3::splat(f64::NAN), 1., 0.).is_err());
}

#[test]
fn oklab_d65_white_and_neutrals_have_zero_opponents() {
    for x in [-1., 0., 0.18, 1., 16.] {
        let rgb = DVec3::splat(x);
        let lab = to_oklab(rgb);
        assert!((lab - DVec3::new(x.cbrt(), 0., 0.)).abs().max_element() < 2e-14);
        assert!((from_oklab(lab) - rgb).abs().max_element() < 1e-13);
    }
}

#[test]
fn css_reference_srgb_red_fixture_matches_xyz_conversion() {
    // Fixture evaluated from CSS Color 4's reference conversion, including its
    // 64-bit matrix update; older rounded direct-sRGB matrices differ here.
    let xyz = DVec3::new(0.4123907992659595, 0.21263900587151036, 0.01933081871559185);
    let actual = super::reference::oklab::xyz_d65_to_oklab(xyz);
    let expected = DVec3::new(0.6279553645, 0.2248630710, 0.1258462751);
    assert!((actual - expected).abs().max_element() < 1e-10);
}

#[test]
fn acescc_positive_codes_and_signed_extension_roundtrip() {
    assert_eq!(encode(0.), (9.72 - 16.) / 17.52);
    assert!((encode(FOOT) - (9.72 - 15.) / 17.52).abs() < 1e-16);
    for x in [-1e10, -1., -1e-12, 0., 1e-12, FOOT, 0.18, 1., 1e10] {
        assert!((decode(encode(x)) - x).abs() < 2e-14 * (1. + x.abs()));
    }
}

#[test]
fn contrast_endpoints_share_the_neutral_curve() {
    for x in [-1., 0., FOOT, 0.18, 16.] {
        for amount in [0.4, 1., 2.] {
            let rgb = DVec3::splat(x);
            assert_eq!(
                contrast_mix(rgb, amount, 0.18, 0.).unwrap(),
                contrast_mix(rgb, amount, 0.18, 1.).unwrap()
            );
        }
    }
}
