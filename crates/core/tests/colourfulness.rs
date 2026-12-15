use antitone::{grade::GradeSettings, photographic::Grade};
use glam::DVec3;
#[path = "../../../tests/support/photographic_reference/oklab.rs"]
mod reference;

fn apply(rgb: DVec3, saturation: f64, vibrance: f64) -> DVec3 {
    Grade::new(GradeSettings {
        saturation: antitone::grade::SaturationSettings {
            amount: saturation,
            vibrance,
        },
        ..Default::default()
    })
    .unwrap()
    .apply(rgb)
    .unwrap()
}

fn near(a: DVec3, b: DVec3) {
    assert!(
        (a - b).abs().max_element() < 3e-11 * (1. + b.abs().max_element()),
        "{a:?} != {b:?}"
    );
}

#[test]
fn saturation_scales_oklab_opponents_and_not_lightness() {
    for rgb in [
        reference::from_oklab(DVec3::new(0.6, 0.12, -0.04)),
        DVec3::new(0.001, 0.03, 0.2),
        DVec3::new(4., -0.02, 0.5),
        DVec3::new(-0.2, -0.01, -0.4),
    ] {
        let before = reference::to_oklab(rgb);
        for saturation in [0., 0.25, 0.7, 1., 1.3, 2.] {
            near(
                reference::to_oklab(apply(rgb, saturation, 0.)),
                DVec3::new(before.x, saturation * before.y, saturation * before.z),
            );
        }
        for vibrance in [-1., -0.5, 0., 0.5, 1.] {
            near(
                reference::to_oklab(apply(rgb, 0., vibrance)),
                DVec3::new(before.x, 0., 0.),
            );
        }
    }
}

#[test]
fn colourfulness_is_exposure_homogeneous_and_keeps_signed_neutrals_exact() {
    for saturation in [0., 0.7, 1., 2.] {
        for vibrance in [-1., 0., 1.] {
            for x in [-16., -0.18, -1e-20, -0., 0., 1e-20, 0.18, 16.] {
                let rgb = DVec3::splat(x);
                assert_eq!(apply(rgb, saturation, vibrance), rgb);
            }
            for rgb in [
                DVec3::new(0.22, 0.18, 0.14),
                DVec3::new(4., -0.02, 0.5),
                DVec3::new(-0.2, -0.01, -0.4),
            ] {
                let baseline = apply(rgb, saturation, vibrance);
                for ev in [-30_f64, -10., 10., 30.] {
                    let gain = ev.exp2();
                    near(apply(gain * rgb, saturation, vibrance) / gain, baseline);
                }
            }
        }
    }
}

#[test]
fn smooth_rgb_gradients_have_matching_slopes_across_neutral_and_channel_ties() {
    for g in [-4_f64, -0.18, 0.001, 0.18, 4.] {
        for centre in [DVec3::splat(g), DVec3::new(g, g, 0.5 * g)] {
            for direction in [
                DVec3::new(1., 0., -1.),
                DVec3::new(1., -1., 0.),
                DVec3::new(0., 1., -1.),
            ] {
                let h = g.abs() * 1e-5;
                for saturation in [0., 0.7, 1., 2.] {
                    for vibrance in [-1., 0., 1.] {
                        let middle = apply(centre, saturation, vibrance);
                        let left = apply(centre - h * direction, saturation, vibrance);
                        let right = apply(centre + h * direction, saturation, vibrance);
                        let slope_difference = (right + left - 2. * middle) / h;
                        assert!(
                            slope_difference.abs().max_element() < 0.003,
                            "cusp: {centre:?}, {direction:?}, s={saturation}, v={vibrance}: {slope_difference:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn vibrance_domain_includes_both_directions_and_rejects_nonfinite_values() {
    for vibrance in [-1., 0., 1.] {
        assert!(
            GradeSettings {
                saturation: antitone::grade::SaturationSettings {
                    vibrance,
                    ..Default::default()
                },
                ..Default::default()
            }
            .validate()
            .is_ok()
        );
    }
    for vibrance in [-1.000001, 1.000001, f64::NAN, f64::INFINITY] {
        assert!(
            GradeSettings {
                saturation: antitone::grade::SaturationSettings {
                    vibrance,
                    ..Default::default()
                },
                ..Default::default()
            }
            .validate()
            .is_err()
        );
    }
}
