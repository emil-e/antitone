use antitone::grade::GradeSettings;
use antitone::{
    photographic::Grade,
    processing::{Calibration, FilmBaseline},
};
use glam::{DMat3, DVec3};
#[path = "../../../tests/support/photographic_reference.rs"]
mod reference;
#[path = "photographic/reference_checks.rs"]
mod reference_checks;

fn near(actual: DVec3, expected: DVec3) {
    for c in 0..3 {
        assert!(
            (actual[c] - expected[c]).abs() <= 2e-12 + 2e-11 * expected[c].abs(),
            "{actual:?} != {expected:?}"
        );
    }
}

fn inputs() -> Vec<DVec3> {
    let mut out = vec![DVec3::new(1., -0.4, 0.02), DVec3::new(4., 0.3, 0.02)];
    for value in [-1., -1e-12, 0., 1e-12, 0.0078125, 0.18, 1., 16., 1e10] {
        out.push(DVec3::splat(value));
        out.push(DVec3::new(value + 0.02, value - 0.01, value));
    }
    let v = DVec3::new(0.2, -0.1, 0.01);
    out.push(v - DVec3::splat((antitone::color::AP1_TO_XYZ * v).y));
    out
}

#[test]
fn defaults_select_rgb_contrast_and_uniform_oklab_chroma() {
    let defaults = GradeSettings::default();
    assert_eq!(defaults.contrast.preserve_colour, 0.);
    assert_eq!(defaults.saturation.vibrance, 0.);
    for photo in [
        GradeSettings {
            contrast: antitone::grade::ContrastSettings {
                amount: 1.2,
                ..defaults.contrast
            },
            ..defaults
        },
        GradeSettings {
            saturation: antitone::grade::SaturationSettings {
                amount: 1.3,
                ..defaults.saturation
            },
            ..defaults
        },
        GradeSettings {
            contrast: antitone::grade::ContrastSettings {
                amount: 1.2,
                ..defaults.contrast
            },
            saturation: antitone::grade::SaturationSettings {
                amount: 1.3,
                ..defaults.saturation
            },
            ..defaults
        },
    ] {
        let grade = Grade::new(photo).unwrap();
        for rgb in inputs() {
            let contrasted =
                reference::contrast_mix(rgb, photo.contrast.amount, photo.contrast.pivot, 0.)
                    .unwrap();
            near(
                grade.apply(rgb).unwrap(),
                reference::saturation(contrasted, photo.saturation.amount, 0.).unwrap(),
            );
        }
    }
}

#[test]
fn preserve_interpolates_oklab_opponents_without_changing_contrasted_lightness() {
    for rgb in [
        DVec3::new(0.22, 0.18, 0.14),
        DVec3::new(0.001, 0.03, 0.2),
        DVec3::new(4., -0.02, 0.5),
        DVec3::new(-0.2, -0.01, -0.4),
    ] {
        let original = reference::to_oklab(rgb);
        for contrast in [0.4, 0.8, 1.2, 1.6] {
            let contrasted = Grade::new(GradeSettings {
                contrast: antitone::grade::ContrastSettings {
                    amount: contrast,
                    ..Default::default()
                },
                ..GradeSettings::default()
            })
            .unwrap()
            .apply(rgb)
            .unwrap();
            let graded = reference::to_oklab(contrasted);
            assert!((original - graded).abs().max_element() > 1e-3);
            for preserve in [0., 0.25, 0.5, 0.75, 1.] {
                let out = Grade::new(GradeSettings {
                    contrast: antitone::grade::ContrastSettings {
                        amount: contrast,
                        preserve_colour: preserve,
                        ..Default::default()
                    },
                    ..GradeSettings::default()
                })
                .unwrap()
                .apply(rgb)
                .unwrap();
                near(
                    reference::to_oklab(out),
                    DVec3::new(
                        graded.x,
                        (1. - preserve) * graded.y + preserve * original.y,
                        (1. - preserve) * graded.z + preserve * original.z,
                    ),
                );
            }
        }
    }
}

#[test]
fn acescc_log_branches_give_power_contrast_and_keep_the_pivot() {
    for contrast in [0.4_f64, 0.8, 1.2, 1.6, 2.] {
        let grade = Grade::new(GradeSettings {
            contrast: antitone::grade::ContrastSettings {
                amount: contrast,
                ..Default::default()
            },
            ..GradeSettings::default()
        })
        .unwrap();
        for x in [0.01_f64, 0.18, 1., 16.] {
            let expected = 0.18 * (x / 0.18).powf(contrast);
            near(
                grade.apply(DVec3::splat(x)).unwrap(),
                DVec3::splat(expected),
            );
        }
    }
}

#[test]
fn signed_contrast_is_continuous_at_zero_and_the_acescc_foot() {
    for contrast in [0.4, 0.8, 1.2, 1.6] {
        let grade = Grade::new(GradeSettings {
            contrast: antitone::grade::ContrastSettings {
                amount: contrast,
                ..Default::default()
            },
            ..GradeSettings::default()
        })
        .unwrap();
        for x in [0., 1. / 32768.] {
            let a = grade.apply(DVec3::splat(x - 1e-12)).unwrap();
            let b = grade.apply(DVec3::splat(x + 1e-12)).unwrap();
            assert!((a - b).abs().max_element() < 2e-9);
        }
        let a = grade.apply(DVec3::splat(-0.02)).unwrap();
        let b = grade.apply(DVec3::splat(-0.01)).unwrap();
        assert!(a.x < b.x, "negative inputs must not collapse");
    }
}

#[test]
fn preserve_leaves_the_neutral_curve_unchanged() {
    for contrast in [0.4, 0.8, 1.2, 1.6] {
        for x in [-1., -1e-12, 0., 1e-12, 1. / 32768., 0.18, 1., 16.] {
            let baseline = Grade::new(GradeSettings {
                contrast: antitone::grade::ContrastSettings {
                    amount: contrast,
                    ..Default::default()
                },
                ..GradeSettings::default()
            })
            .unwrap()
            .apply(DVec3::splat(x))
            .unwrap();
            for preserve in [0.25, 0.5, 1.] {
                let actual = Grade::new(GradeSettings {
                    contrast: antitone::grade::ContrastSettings {
                        amount: contrast,
                        preserve_colour: preserve,
                        ..Default::default()
                    },
                    ..GradeSettings::default()
                })
                .unwrap()
                .apply(DVec3::splat(x))
                .unwrap();
                assert_eq!(actual, baseline);
            }
        }
    }
}

#[test]
fn amount_identity_is_exact_at_every_preserve_and_pivot() {
    for pivot in [0.01, 0.18, 1.] {
        for colour in [0., 0.5, 1.] {
            let grade = Grade::new(GradeSettings {
                contrast: antitone::grade::ContrastSettings {
                    pivot,
                    preserve_colour: colour,
                    ..Default::default()
                },
                ..GradeSettings::default()
            })
            .unwrap();
            for rgb in inputs() {
                assert_eq!(grade.apply(rgb).unwrap(), rgb);
            }
        }
    }
}

#[test]
fn grade_follows_exposure_and_wb_even_with_zero_or_above_base_camera_light() {
    let calibration = Calibration {
        dmin: DVec3::splat(0.2),
    };
    let roll = FilmBaseline::default();
    let matrix = DMat3::from_cols(
        DVec3::new(1.2, -0.1, -0.1),
        DVec3::new(-0.1, 1.2, -0.1),
        DVec3::new(-0.1, -0.1, 1.2),
    );
    let base = GradeSettings {
        exposure: 1.2,
        wb: antitone::color::Balance {
            warmth: 0.2,
            tint: -0.1,
        },
        ..GradeSettings::default()
    };
    let photo = GradeSettings {
        contrast: antitone::grade::ContrastSettings {
            amount: 1.2,
            ..base.contrast
        },
        saturation: antitone::grade::SaturationSettings {
            amount: 1.3,
            ..base.saturation
        },
        ..base
    };
    let pipeline = |settings| {
        let layers = antitone::grade::GradingSnapshot::new(vec![
            antitone::adjustment_layers::AdjustmentLayer::global(settings),
        ])
        .unwrap();
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(calibration, roll, layers, matrix)
            .unwrap()
    };
    let original = pipeline(base);
    let pipeline = pipeline(photo);
    let grade = Grade::new(photo).unwrap();
    for scan in [DVec3::new(0., 0.05, 0.03), DVec3::new(0.3, 0.1, 0.05)] {
        let before = original.apply(scan, [0, 0]).unwrap();
        let after = pipeline.apply(scan, [0, 0]).unwrap();
        near(after.rgb, grade.apply(before.rgb).unwrap());
    }
}

#[test]
fn dynamic_range_accepts_both_signed_endpoints_and_rejects_out_of_range_strengths() {
    for strength in [-1., 1.] {
        let photo = GradeSettings {
            dynamic_range: antitone::grade::DynamicRange {
                shadows: strength,
                highlights: -strength,
            },
            ..Default::default()
        };
        assert_eq!(photo.validate().unwrap(), photo);
    }

    for bad in [
        f64::NAN,
        f64::INFINITY,
        (-1_f64).next_down(),
        1_f64.next_up(),
    ] {
        for (shadows, highlights) in [(bad, 0.), (0., bad)] {
            let photo = GradeSettings {
                dynamic_range: antitone::grade::DynamicRange {
                    shadows,
                    highlights,
                },
                ..Default::default()
            };
            assert!(photo.validate().is_err());
        }
    }
}

#[test]
fn toe_and_shoulder_are_ordered_through_black_and_anchor_at_middle_grey() {
    use antitone::grade::ContrastSettings;

    for (toe, stops) in [(-1., 7.2_f64), (-0.5, 5.), (0.5, 3.2), (1., 2.4)] {
        let grade = Grade::new(GradeSettings {
            contrast: ContrastSettings {
                pivot: 0.75,
                toe,
                shoulder: -toe,
                ..Default::default()
            },
            ..Default::default()
        })
        .unwrap();
        let apply = |x| grade.apply(DVec3::splat(x)).unwrap().x;
        assert!(apply(0.) * toe > 0.);
        let mut previous = f64::NEG_INFINITY;
        for x in [-1e100, -1., -1e-8, 0., 1e-8, 2_f64.powi(-15)]
            .into_iter()
            .chain((-48..=48).map(|i| 0.18 * (f64::from(i) / 4.).exp2()))
        {
            let y = apply(x);
            assert!(y.is_finite() && y > previous, "Toe {toe} at {x}: {y}");
            previous = y;
        }
        near(
            grade
                .apply(DVec3::new(0.18 / 16., 0.18, 0.18 * 16.))
                .unwrap(),
            DVec3::new(0.18 * (-stops).exp2(), 0.18, 0.18 * stops.exp2()),
        );
    }
    for bad in [
        f64::NAN,
        f64::INFINITY,
        (-1_f64).next_down(),
        1_f64.next_up(),
    ] {
        for (toe, shoulder) in [(bad, 0.), (0., bad)] {
            let grade = GradeSettings {
                contrast: ContrastSettings {
                    toe,
                    shoulder,
                    ..Default::default()
                },
                ..Default::default()
            };
            assert!(grade.validate().is_err());
        }
    }
}

#[test]
fn invalid_parameters_and_overflow_reject_without_clamps() {
    for bad in [0.4_f64.next_down(), 2_f64.next_up()] {
        assert!(
            Grade::new(GradeSettings {
                contrast: antitone::grade::ContrastSettings {
                    amount: bad,
                    ..Default::default()
                },
                ..GradeSettings::default()
            })
            .is_err()
        );
    }
    for bad in [f64::NAN, f64::INFINITY, -1., 3.] {
        let base = GradeSettings::default();
        for photo in [
            GradeSettings {
                contrast: antitone::grade::ContrastSettings {
                    amount: bad,
                    ..base.contrast
                },
                ..base
            },
            GradeSettings {
                contrast: antitone::grade::ContrastSettings {
                    pivot: bad,
                    ..base.contrast
                },
                ..base
            },
            GradeSettings {
                contrast: antitone::grade::ContrastSettings {
                    preserve_colour: bad,
                    ..base.contrast
                },
                ..base
            },
            GradeSettings {
                saturation: antitone::grade::SaturationSettings {
                    amount: bad,
                    ..base.saturation
                },
                ..base
            },
        ] {
            assert!(photo.validate().is_err());
        }
    }
    assert!(
        Grade::new(GradeSettings {
            contrast: antitone::grade::ContrastSettings {
                amount: 1.5,
                ..Default::default()
            },
            ..GradeSettings::default()
        })
        .unwrap()
        .apply(DVec3::splat(f64::MAX))
        .is_err()
    );
    assert!(
        Grade::new(GradeSettings::default())
            .unwrap()
            .apply(DVec3::splat(f64::NAN))
            .is_err()
    );
}

#[cfg(feature = "project")]
#[test]
fn grade_sections_roundtrip_exactly_and_reject_unknown_fields() {
    let photo = GradeSettings {
        exposure: 1.25,
        wb: antitone::color::Balance {
            warmth: 0.1,
            tint: -0.2,
        },
        dynamic_range: antitone::grade::DynamicRange {
            shadows: -0.15432098626543125,
            highlights: 0.9375,
        },
        contrast: antitone::grade::ContrastSettings {
            amount: 1.123456789012345,
            pivot: 0.123456789012345,
            toe: 0.34375,
            shoulder: -0.65625,
            preserve_colour: 0.23456789012345,
        },
        saturation: antitone::grade::SaturationSettings {
            amount: 1.23456789012345,
            vibrance: 0.3456789012345,
        },
    };
    let json = serde_json::to_string(&photo).unwrap();
    assert_eq!(serde_json::from_str::<GradeSettings>(&json).unwrap(), photo);
    let halfway = GradeSettings {
        contrast: antitone::grade::ContrastSettings {
            preserve_colour: 0.5,
            ..photo.contrast
        },
        saturation: antitone::grade::SaturationSettings {
            vibrance: 0.5,
            ..photo.saturation
        },
        ..photo
    };
    let json = serde_json::to_string(&halfway).unwrap();
    assert_eq!(
        serde_json::from_str::<GradeSettings>(&json).unwrap(),
        halfway
    );
    for path in ["", "/dynamic_range", "/contrast", "/saturation"] {
        let mut value = serde_json::to_value(photo).unwrap();
        value.pointer_mut(path).unwrap()["unknown"] = 1.into();
        assert!(serde_json::from_value::<GradeSettings>(value).is_err());
    }
}
