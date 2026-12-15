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
    assert_eq!(defaults.tone.preserve_colour, 0.);
    assert_eq!(defaults.saturation.vibrance, 0.);
    for photo in [
        GradeSettings {
            tone: antitone::grade::ToneSettings {
                contrast: 1.2,
                ..defaults.tone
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
            tone: antitone::grade::ToneSettings {
                contrast: 1.2,
                ..defaults.tone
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
                reference::contrast_mix(rgb, photo.tone.contrast, photo.tone.pivot, 0.).unwrap();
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
                tone: antitone::grade::ToneSettings {
                    contrast,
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
                    tone: antitone::grade::ToneSettings {
                        contrast,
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
            tone: antitone::grade::ToneSettings {
                contrast,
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
            tone: antitone::grade::ToneSettings {
                contrast,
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
                tone: antitone::grade::ToneSettings {
                    contrast,
                    ..Default::default()
                },
                ..GradeSettings::default()
            })
            .unwrap()
            .apply(DVec3::splat(x))
            .unwrap();
            for preserve in [0.25, 0.5, 1.] {
                let actual = Grade::new(GradeSettings {
                    tone: antitone::grade::ToneSettings {
                        contrast,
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
                tone: antitone::grade::ToneSettings {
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
fn grade_follows_exposure_wb_and_preserves_camera_floor_flags() {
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
        tone: antitone::grade::ToneSettings {
            contrast: 1.2,
            ..base.tone
        },
        saturation: antitone::grade::SaturationSettings {
            amount: 1.3,
            ..base.saturation
        },
        ..base
    };
    let original = antitone::grade::GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(base),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            input_for(calibration),
            roll,
            layers,
            matrix,
        )
    })
    .unwrap();
    let pipeline = antitone::grade::GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(photo),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            input_for(calibration),
            roll,
            layers,
            matrix,
        )
    })
    .unwrap();
    let grade = Grade::new(photo).unwrap();
    for scan in [DVec3::new(0., 0.05, 0.03), DVec3::new(0.3, 0.1, 0.05)] {
        let before = original.apply(scan, [0, 0]).unwrap();
        let after = pipeline.apply(scan, [0, 0]).unwrap();
        near(after.rgb, grade.apply(before.rgb).unwrap());
    }
}

#[test]
fn tonal_ranges_stay_independent_and_pin_grey_with_bounded_monotonic_response() {
    for shadows in [-3., -2., -1., 0., 1., 2., 3.] {
        for highlights in [-3., -2., -1., 0., 1., 2., 3.] {
            let photo = GradeSettings {
                tone: antitone::grade::ToneSettings {
                    // The tone-range anchor must not follow the contrast pivot.
                    pivot: 0.5,
                    shadows,
                    highlights,
                    ..Default::default()
                },
                ..Default::default()
            };
            let grade = Grade::new(photo).unwrap();
            let shadows_only = Grade::new(GradeSettings {
                tone: antitone::grade::ToneSettings {
                    highlights: 0.,
                    ..photo.tone
                },
                ..photo
            })
            .unwrap();
            let highlights_only = Grade::new(GradeSettings {
                tone: antitone::grade::ToneSettings {
                    shadows: 0.,
                    ..photo.tone
                },
                ..photo
            })
            .unwrap();

            near(grade.apply(DVec3::splat(0.18)).unwrap(), DVec3::splat(0.18));
            assert_eq!(grade.apply(DVec3::ZERO).unwrap(), DVec3::ZERO);
            let mut previous = 0.;
            for third_stop in -120..=54 {
                let y = 0.18 * (f64::from(third_stop) / 3.).exp2();
                let input = DVec3::splat(y);
                let out = grade.apply(input).unwrap();
                let standalone = if third_stop < 0 {
                    shadows_only
                } else {
                    highlights_only
                };
                assert_eq!(out, standalone.apply(input).unwrap());
                assert!(out.x > previous, "{shadows}, {highlights}, {third_stop}");
                previous = out.x;
                let ev = (out.x / y).log2();
                let amount = if third_stop < 0 { shadows } else { highlights };
                assert!(ev >= amount.min(0.) - 1e-12 && ev <= amount.max(0.) + 1e-12);
                if amount == 0. {
                    assert_eq!(out, DVec3::splat(y));
                }
            }
        }
    }
}

#[test]
fn preserve_keeps_pre_tone_opponents_and_final_tone_lightness() {
    let input = DVec3::new(2.4, 1.2, -0.1);
    let before = reference::to_oklab(input);
    for contrast in [1., 0.8] {
        let photo = GradeSettings {
            tone: antitone::grade::ToneSettings {
                contrast,
                highlights: -1.5,
                ..Default::default()
            },
            ..Default::default()
        };
        let toned = Grade::new(photo).unwrap().apply(input).unwrap();
        assert!(toned.z < 0., "tone must retain signed working channels");
        let after = reference::to_oklab(toned);
        assert!((after - before).abs().max_element() > 0.01);
        assert!((after.y - before.y).abs() > 0.005);
        let preserved = Grade::new(GradeSettings {
            tone: antitone::grade::ToneSettings {
                preserve_colour: 1.,
                ..photo.tone
            },
            ..photo
        })
        .unwrap()
        .apply(input)
        .unwrap();
        near(
            reference::to_oklab(preserved),
            DVec3::new(after.x, before.y, before.z),
        );
    }
}

#[test]
fn invalid_parameters_and_overflow_reject_without_clamps() {
    for bad in [0.4_f64.next_down(), 2_f64.next_up()] {
        assert!(
            Grade::new(GradeSettings {
                tone: antitone::grade::ToneSettings {
                    contrast: bad,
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
                tone: antitone::grade::ToneSettings {
                    contrast: bad,
                    ..base.tone
                },
                ..base
            },
            GradeSettings {
                tone: antitone::grade::ToneSettings {
                    pivot: bad,
                    ..base.tone
                },
                ..base
            },
            GradeSettings {
                tone: antitone::grade::ToneSettings {
                    preserve_colour: bad,
                    ..base.tone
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
    for bad in [
        f64::NAN,
        f64::INFINITY,
        (-3_f64).next_down(),
        3_f64.next_up(),
    ] {
        let base = GradeSettings::default();
        assert!(
            GradeSettings {
                tone: antitone::grade::ToneSettings {
                    shadows: bad,
                    ..base.tone
                },
                ..base
            }
            .validate()
            .is_err()
        );
        assert!(
            GradeSettings {
                tone: antitone::grade::ToneSettings {
                    highlights: bad,
                    ..base.tone
                },
                ..base
            }
            .validate()
            .is_err()
        );
    }
    assert!(
        Grade::new(GradeSettings {
            tone: antitone::grade::ToneSettings {
                contrast: 1.5,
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
        tone: antitone::grade::ToneSettings {
            contrast: 1.123456789012345,
            pivot: 0.123456789012345,
            preserve_colour: 0.23456789012345,
            shadows: -1.23456789012345,
            highlights: 0.456789012345,
        },
        saturation: antitone::grade::SaturationSettings {
            amount: 1.23456789012345,
            vibrance: 0.3456789012345,
        },
    };
    let json = serde_json::to_string(&photo).unwrap();
    assert_eq!(serde_json::from_str::<GradeSettings>(&json).unwrap(), photo);
    let halfway = GradeSettings {
        tone: antitone::grade::ToneSettings {
            preserve_colour: 0.5,
            ..photo.tone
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
    for path in ["", "/tone", "/saturation"] {
        let mut value = serde_json::to_value(photo).unwrap();
        value.pointer_mut(path).unwrap()["unknown"] = 1.into();
        assert!(serde_json::from_value::<GradeSettings>(value).is_err());
    }
}

fn input_for(cal: antitone::processing::Calibration) -> antitone::processing::InputSettings {
    antitone::processing::InputSettings::Film {
        interpretation: antitone::processing::FilmInterpretation::Negative {
            dmin: Some(cal.dmin),
            response: antitone::processing::Response::film(),
            gamma: antitone::processing::DEFAULT_GAMMA,
            gamma_balance: antitone::color::Balance::default(),
        },
        noise_reduction: Default::default(),
        flat_field: None,
        baseline: Default::default(),
        scan_orientation: Default::default(),
    }
}
