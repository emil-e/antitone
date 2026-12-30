#[path = "support/negative_response.rs"]
mod negative_response;

use antitone::Error;
use antitone::color::{
    AP0_TO_XYZ, AP1_TO_XYZ, BRADFORD, Balance, ap0_to_ap1, ap1_to_ap0, ap1_to_cones, neutral_wb,
    wb_matrix,
};
use antitone::grade::GradeSettings;
use antitone::processing::{
    Calibration, Characteristic, DEFAULT_GAMMA, FilmBaseline, FilmInterpretation, Illumination,
    InputPipeline, InputSettings, Material, NegativeInput, NegativeKind, Pipeline,
    exposure_multiplier,
};
use antitone::sampling::{mean, weighted_mean, weighted_mean_iter, white_balance};
use glam::{DMat3, DVec3};
use negative_response::{SPEED_LIGHT, TO_AP1, scan_for_records};

/// Toe 1 and no shoulder give a power law in each film record.
fn neg(calibration: Calibration, gamma: f64, gamma_balance: Balance) -> NegativeInput {
    NegativeInput {
        calibration,
        characteristic: Characteristic {
            gamma,
            toe: 1.,
            shoulder: 0.,
        },
        kind: NegativeKind::Colour {
            illumination: Illumination::NarrowbandRgb {},
            gamma_balance,
        },
    }
}

#[test]
fn curve_control_validation_is_independent_of_dmin_availability_and_validity() {
    for dmin in [None, Some(DVec3::splat(0.1)), Some(DVec3::ZERO)] {
        let input = |characteristic, gamma_balance| {
            InputSettings::film(FilmInterpretation::Negative {
                dmin,
                characteristic,
                material: Material::Colour { gamma_balance },
            })
        };
        let shape = Characteristic::colour();
        input(shape, Balance::default())
            .validate_controls()
            .unwrap();
        for (shape, balance) in [
            (Characteristic { gamma: 0., ..shape }, Balance::default()),
            (
                shape,
                Balance {
                    warmth: 2.,
                    tint: 0.,
                },
            ),
            (
                Characteristic {
                    toe: f64::NAN,
                    ..shape
                },
                Balance::default(),
            ),
        ] {
            assert!(input(shape, balance).validate_controls().is_err());
        }
    }
}

#[test]
fn ungraded_positive_excludes_film_exposure_and_wb_but_keeps_balance_and_signed_hdr() {
    let cal = calibration();
    let negative = neg(
        cal,
        0.75,
        Balance {
            warmth: 0.06,
            tint: -0.03,
        },
    );
    let roll = FilmBaseline {
        exposure: 3.,
        wb: Balance {
            warmth: -0.2,
            tint: 0.1,
        },
    };
    let ungraded = InputPipeline::new(negative, DMat3::IDENTITY).unwrap();
    let graded = Pipeline::new(negative, roll, DMat3::IDENTITY).unwrap();
    for records in [DVec3::ZERO, DVec3::new(0.5, 0.125, 4.)] {
        let scan = scan_for_records(negative, records);
        let expected = TO_AP1 * records;
        close_rgb(ungraded.apply(scan).unwrap().rgb, expected);
        close_rgb(
            graded.apply(scan).unwrap().rgb,
            wb_matrix(roll.wb).unwrap() * expected * 8.,
        );
    }
    let blue = cal.dmin * DVec3::new(1., 1., 0.001);
    let signed = ungraded.apply(blue).unwrap().rgb;
    assert!(signed.min_element() < 0. && signed.max_element() > 1.);
}

#[test]
fn above_base_clips_only_the_measured_channel_before_scanner_correction() {
    let cal = calibration();
    for negative in [NegativeInput::from(cal), neg(cal, 1., Balance::default())] {
        let pipeline = InputPipeline::new(negative, DMat3::IDENTITY).unwrap();
        for channel in 0..3 {
            let mut transmission = cal.dmin * 0.25;
            transmission[channel] = cal.dmin[channel];
            let anchored = pipeline.apply(transmission).unwrap().rgb;
            assert!(anchored.max_element() > 0.);
            transmission[channel] *= 1.1;
            assert_eq!(pipeline.apply(transmission).unwrap().rgb, anchored);
        }
        assert_eq!(pipeline.apply(cal.dmin).unwrap().rgb, DVec3::ZERO);
        assert_eq!(pipeline.apply(cal.dmin * 1.1).unwrap().rgb, DVec3::ZERO);
    }
}

#[test]
fn digital_input_is_already_positive_and_reuses_the_shared_grade() {
    let matrix = DMat3::from_diagonal(DVec3::new(0.8, 1.1, 1.3));
    // Identity grade + neutral roll WB + zero exposure: apply is camera→AP1 only,
    // with no polarity flip (the sample is already a scene-referred positive).
    let pipeline =
        Pipeline::new(InputSettings::Digital {}, FilmBaseline::default(), matrix).unwrap();
    for input in [
        DVec3::splat(0.18),
        DVec3::new(-0.02, 0.5, 1.7),
        DVec3::new(0.1, -0.5, 0.2),
        DVec3::splat(0.0),
    ] {
        let actual = pipeline.apply(input).unwrap();
        assert_eq!(actual.rgb, matrix * input);
    }
    // Ungraded digital positive is camera→AP1, before roll/photo controls.
    let neutral =
        antitone::processing::InputPipeline::new(InputSettings::Digital {}, matrix).unwrap();
    assert_eq!(
        neutral.apply(DVec3::splat(0.18)).unwrap().rgb,
        matrix * DVec3::splat(0.18)
    );
    // The shared grade reaches the digital positive: roll exposure scales the working value.
    let stops = 1.5;
    let graded = Pipeline::new(
        InputSettings::Digital {},
        FilmBaseline {
            exposure: stops,
            ..FilmBaseline::default()
        },
        matrix,
    )
    .unwrap();
    let input = DVec3::splat(0.18);
    close_rgb(
        graded.apply(input).unwrap().rgb,
        matrix * input * exposure_multiplier(stops).unwrap(),
    );
    // Non-finite samples reject rather than becoming an edge colour.
    assert!(pipeline.apply(DVec3::splat(f64::NAN)).is_err());
    assert!(pipeline.apply(DVec3::new(f64::INFINITY, 0., 0.)).is_err());
}

#[test]
fn weighted_neutral_picks_match_repeated_full_resolution_pixels_not_bounding_box_means() {
    use antitone::sampling::white_balance_weighted;
    let patch = [
        DVec3::new(0.05, 0.04, 0.06),
        DVec3::new(0.1, 0.08, 0.07),
        DVec3::new(0.3, 0.32, 0.34),
    ];
    let weighted = [(patch[0], 0.5), (patch[1], 1.), (patch[2], 0.5)];
    let repeated = [patch[0], patch[1], patch[1], patch[2]];
    assert!((weighted_mean(&weighted).unwrap() - mean(&repeated).unwrap()).length() < 1e-15);

    let weighted_balance = white_balance_weighted(&weighted).unwrap();
    let repeated_balance = white_balance(&repeated).unwrap();
    assert!((weighted_balance.warmth - repeated_balance.warmth).abs() < 1e-14);
    assert!((weighted_balance.tint - repeated_balance.tint).abs() < 1e-14);

    let unweighted = white_balance(&patch).unwrap();
    assert!((weighted_balance.warmth - unweighted.warmth).abs() > 0.01);

    assert!(weighted_mean(&[(patch[0], 0.)]).is_err());
    assert!(weighted_mean(&[(patch[0], f64::NAN)]).is_err());
}

const ABS: f64 = 2e-12;
const REL: f64 = 2e-11;

fn close(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() <= ABS + REL * expected.abs(),
        "{actual} != {expected}"
    );
}

fn close_rgb(actual: DVec3, expected: DVec3) {
    for c in 0..3 {
        close(actual[c], expected[c]);
    }
}

fn calibration() -> Calibration {
    Calibration {
        dmin: DVec3::new(0.75, 0.48, 0.22),
    }
}

#[test]
fn roll_defaults_use_a_shared_gamma_of_point_six() {
    assert_eq!(DEFAULT_GAMMA, 0.60);
    let interpretation = NegativeInput::from(calibration());
    assert_eq!(interpretation.characteristic.gamma, 0.60);
    assert_eq!(interpretation.gamma_balance(), Balance::default());
}

#[test]
fn gamma_balance_does_not_change_the_shared_iso_normalization() {
    let cal = calibration();
    for gamma in [0.1, 0.3, DEFAULT_GAMMA, 0.65, 1.0, 3.0] {
        for balance in [
            Balance::default(),
            Balance {
                warmth: -1.,
                tint: 1.,
            },
            Balance {
                warmth: 0.7,
                tint: -0.4,
            },
        ] {
            let negative = neg(cal, gamma, balance);
            let inversion = InputPipeline::new(negative, DMat3::IDENTITY).unwrap();
            close_rgb(inversion.apply(cal.dmin).unwrap().rgb, DVec3::ZERO);
            let records = DVec3::splat(SPEED_LIGHT);
            let speed_point = scan_for_records(negative, records);
            close_rgb(inversion.apply(speed_point).unwrap().rgb, TO_AP1 * records);
        }
    }
}

#[test]
fn monochrome_uses_a_single_power_law_on_total_light() {
    let cal = calibration();
    let mut negative = NegativeInput::black_and_white(cal);
    negative.characteristic.toe = 1.;
    let gamma = negative.characteristic.gamma;
    let inversion = InputPipeline::new(negative, DMat3::IDENTITY).unwrap();
    let silver_speed = 0.18 * 0.8 / (std::f64::consts::FRAC_PI_4 * 12.5);
    let divisor = (10_f64.powf(0.10 / gamma) - 1.) / silver_speed;
    for scan in [
        DVec3::new(0.05, 0.06, 0.04),
        DVec3::new(0.9, 0.55, 0.3),
        DVec3::splat(0.001),
    ] {
        let t = scan.element_sum() / cal.dmin.element_sum();
        let expected = (t.powf(-1. / gamma) - 1.).max(0.) / divisor;
        close_rgb(inversion.apply(scan).unwrap().rgb, DVec3::splat(expected));
    }
}

#[test]
fn nonpositive_scan_inputs_use_the_zero_light_endpoint() {
    let cal = calibration();
    let inversion = InputPipeline::new(cal, DMat3::IDENTITY).unwrap();
    let result = inversion.apply(DVec3::new(0.0, -0.01, 0.02)).unwrap();
    close_rgb(
        result.rgb,
        inversion.apply(DVec3::new(0., 0., 0.02)).unwrap().rgb,
    );
    assert!(matches!(
        inversion.apply(DVec3::new(f64::NAN, 0.1, 0.1)),
        Err(Error::NonFinitePixel { channel: 0 })
    ));
    assert!(inversion.apply(DVec3::splat(f64::INFINITY)).is_err());
}

#[test]
fn invalid_calibration_and_parameters_are_not_repaired() {
    let cal = calibration();
    for light in [0., f64::NAN, f64::INFINITY, -1e-8] {
        let invalid = Calibration {
            dmin: DVec3::new(cal.dmin.x, light, cal.dmin.z),
        };
        assert!(matches!(
            invalid.validate(),
            Err(Error::InvalidCalibration { channel: 1, .. })
        ));
        assert!(InputPipeline::new(invalid, DMat3::IDENTITY).is_err());
    }
    for gamma in [0., -1., f64::NAN, 3.1] {
        assert!(InputPipeline::new(neg(cal, gamma, Balance::default()), DMat3::IDENTITY).is_err());
    }
    let mut invalid = NegativeInput::from(cal);
    invalid.characteristic.toe = f64::NAN;
    assert!(invalid.validate().is_err());
    assert!(InputPipeline::new(invalid, DMat3::IDENTITY).is_err());

    assert!(exposure_multiplier(f64::INFINITY).is_err());
    assert!(
        wb_matrix(Balance {
            warmth: 1.1,
            tint: 0.0
        })
        .is_err()
    );
}

#[test]
fn extreme_ratios_underflow_or_overflow_to_finite_response_limits() {
    let cal = Calibration {
        dmin: DVec3::new(1e200, 1e-200, 1.),
    };
    let measure = |scan| {
        antitone::processing::corrected_densities(
            scan,
            cal,
            Illumination::NarrowbandRgb {},
            DMat3::IDENTITY,
        )
        .unwrap()
    };
    let capped = measure(DVec3::new(1e-200, 1e200, 1.));
    // The extreme ratio and zero light both measure 38 OD in red. A
    // resolvable ratio just below that density must still respond.
    close_rgb(capped, measure(DVec3::new(1e162, 1e-200, 1.)));
    assert!(capped.x > measure(DVec3::new(1e163, 1e-200, 1.)).x);
    close_rgb(capped, measure(DVec3::new(0., 1e-200, 1.)));
    assert!(
        InputPipeline::new(cal, DMat3::IDENTITY)
            .unwrap()
            .apply(DVec3::new(1e-200, 1e200, 1.))
            .unwrap()
            .rgb
            .is_finite()
    );
}

#[test]
fn near_dmin_is_not_rounded_to_zero_by_power_subtraction() {
    let cal = calibration();
    let inversion =
        InputPipeline::new(neg(cal, DEFAULT_GAMMA, Balance::default()), DMat3::IDENTITY).unwrap();
    let result = inversion.apply(cal.dmin * (1.0 - 1e-12)).unwrap();
    assert!(result.rgb.min_element() > 0.0 && result.rgb.max_element() < 1e-10);
}

#[test]
fn exposure_scopes_combine_without_changing_inversion() {
    let cal = calibration();
    let scan = DVec3::new(0.06, 0.08, 0.04);
    let base = Pipeline::new(
        neg(cal, DEFAULT_GAMMA, Balance::default()),
        FilmBaseline::default(),
        ap0_to_ap1(),
    )
    .unwrap()
    .apply(scan)
    .unwrap();
    let combined = antitone::grade::GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(GradeSettings {
            exposure: -0.5,
            ..GradeSettings::default()
        }),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            neg(cal, DEFAULT_GAMMA, Balance::default()),
            FilmBaseline {
                exposure: 2.0,
                ..FilmBaseline::default()
            },
            layers,
            ap0_to_ap1(),
        )
    })
    .unwrap()
    .apply(scan, [0, 0])
    .unwrap();
    close_rgb(combined.rgb, base.rgb * 1.5_f64.exp2());
}

#[test]
fn gamma_balance_preserves_the_geometric_mean_density_scale() {
    let interpretation = neg(
        calibration(),
        DEFAULT_GAMMA,
        Balance {
            warmth: 0.7,
            tint: -0.3,
        },
    );
    let slopes = interpretation.gamma_balance().offsets().unwrap().exp();
    close(slopes.x * slopes.y * slopes.z, 1.);
}

#[test]
fn color_matrix_inverse_and_wb_identity() {
    let cones = ap1_to_cones();
    let product = cones.inverse() * cones;
    for column in 0..3 {
        close_rgb(product.col(column), DMat3::IDENTITY.col(column));
    }
    assert_eq!(wb_matrix(Balance::default()).unwrap(), DMat3::IDENTITY);
    close_rgb(
        AP0_TO_XYZ * DVec3::ONE,
        DVec3::new(0.9526460745698463, 1.0, 1.0088251843515859),
    );
}

#[test]
fn wb_gain_normalization_preserves_matrix_determinant() {
    close(
        wb_matrix(Balance {
            warmth: 0.6,
            tint: -0.4,
        })
        .unwrap()
        .determinant(),
        1.0,
    );
}

#[test]
fn wb_pick_moves_the_controls_to_the_actual_correction() {
    let desired = Balance {
        warmth: 0.24,
        tint: -0.17,
    };
    let cast = wb_matrix(desired).unwrap().inverse() * DVec3::splat(0.2);
    let solved = neutral_wb(cast).unwrap();
    close(solved.warmth, desired.warmth);
    close(solved.tint, desired.tint);
    close_rgb(wb_matrix(solved).unwrap() * cast, DVec3::splat(0.2));
    assert!(neutral_wb(DVec3::ZERO).is_err());
    assert!(neutral_wb(DVec3::splat(-0.1)).is_err());
    assert!(neutral_wb(DVec3::splat(f64::NAN)).is_err());
}

#[test]
fn photo_pick_uses_linear_patch_mean_and_does_not_change_shared_state() {
    let roll = FilmBaseline::default();
    let desired = Balance {
        warmth: -0.2,
        tint: 0.13,
    };
    let cast_matrix = wb_matrix(desired).unwrap().inverse();
    let patch = [0.04, 0.2, 1.5].map(|v| cast_matrix * DVec3::splat(v));
    let solved = white_balance(&patch).unwrap();
    close(solved.warmth, desired.warmth);
    close(solved.tint, desired.tint);
    assert_eq!(roll, FilmBaseline::default());
    assert!(white_balance(&[]).is_err());
}

#[test]
fn ap0_ap1_conversion_preserves_xyz_white_and_signed_hdr_values() {
    let forward = ap0_to_ap1();
    let reverse = ap1_to_ap0();
    close_rgb(AP1_TO_XYZ * DVec3::ONE, AP0_TO_XYZ * DVec3::ONE);
    close_rgb(forward * DVec3::ONE, DVec3::ONE);
    for ap0 in [
        DVec3::ONE,
        DVec3::new(-0.12, 0.7, 2.0),
        DVec3::new(0.0, 1.0, 0.0),
    ] {
        let ap1 = forward * ap0;
        close_rgb(AP1_TO_XYZ * ap1, AP0_TO_XYZ * ap0);
        close_rgb(reverse * ap1, ap0);
    }
    assert!((forward * DVec3::Y).min_element() < 0.0);
}

#[test]
fn colour_records_reach_ap1_and_ap0_export_preserves_signed_hdr_xyz() {
    let cal = calibration();
    let negative = neg(cal, 1., Balance::default());
    let scan = cal.dmin * DVec3::new(1., 1., 10_f64.powf(-2.5));
    // 2.5 OD in blue through the narrowband scanner study and the K pair;
    // unshaped gamma-one exposure for each record is (10^D - 1)/divisor.
    let expected = DVec3::new(-0.05328801530780099, -0.2686604481274079, 4.168673139401826);
    let processed = Pipeline::new(negative, FilmBaseline::default(), DMat3::IDENTITY)
        .unwrap()
        .apply(scan)
        .unwrap()
        .rgb;
    close_rgb(processed, expected);
    assert!(processed.min_element() < 0. && processed.max_element() > 1.);
    close_rgb(
        AP0_TO_XYZ * (ap1_to_ap0() * processed),
        AP1_TO_XYZ * expected,
    );
}

#[test]
fn moving_bradford_wb_to_ap1_preserves_the_xyz_operation() {
    let cal = calibration();
    let roll = FilmBaseline {
        exposure: 1.25,
        ..FilmBaseline::default()
    };
    let photo = GradeSettings {
        exposure: -0.75,
        wb: Balance {
            warmth: 0.3,
            tint: -0.2,
        },
        ..GradeSettings::default()
    };
    let interpretation = neg(cal, DEFAULT_GAMMA, Balance::default());
    let records = DVec3::new(0.2, 0.5, 0.8);
    let scan = scan_for_records(interpretation, records);
    let ap0 = ap1_to_ap0() * TO_AP1 * records;
    assert!((AP0_TO_XYZ * ap0).y > 0.);
    let processed = antitone::grade::GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(photo),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            interpretation,
            roll,
            layers,
            DMat3::IDENTITY,
        )
    })
    .unwrap()
    .apply(scan, [0, 0])
    .unwrap();
    let previous_cones = BRADFORD * AP0_TO_XYZ;
    let previous_wb = previous_cones.inverse()
        * DMat3::from_diagonal(photo.wb.offsets().unwrap().exp())
        * previous_cones;
    let previous_ap0 = previous_wb * ap0 * 0.5_f64.exp2();
    close_rgb(AP1_TO_XYZ * processed.rgb, AP0_TO_XYZ * previous_ap0);
    close_rgb(ap1_to_ap0() * processed.rgb, previous_ap0);
}

#[test]
fn white_balance_accepts_outside_ap1_rgb_when_cone_responses_are_usable() {
    let mut outside_ap1 = 0;
    for warmth in [-0.99, 0.0, 0.99] {
        for tint in [-0.99, 0.0, 0.99] {
            let correction = Balance { warmth, tint };
            let cast = wb_matrix(correction).unwrap().inverse() * DVec3::splat(0.2);
            outside_ap1 += usize::from(cast.min_element() < 0.0);
            let solved = white_balance(&[cast]).unwrap();
            close(solved.warmth, warmth);
            close(solved.tint, tint);
            close_rgb(wb_matrix(solved).unwrap() * cast, DVec3::splat(0.2));
        }
    }
    assert!(outside_ap1 > 0);
}

#[test]
fn photo_pick_uses_ap1_after_the_inversion_conversion() {
    let cal = calibration();
    let interpretation = neg(cal, DEFAULT_GAMMA, Balance::default());
    let correction = Balance {
        warmth: 0.24,
        tint: -0.17,
    };
    let cast_ap1 = wb_matrix(correction).unwrap().inverse() * DVec3::splat(0.2);
    let scan = scan_for_records(interpretation, TO_AP1.inverse() * cast_ap1);
    let before_wb = Pipeline::new(interpretation, FilmBaseline::default(), DMat3::IDENTITY)
        .unwrap()
        .apply(scan)
        .unwrap();
    let solved = white_balance(&[before_wb.rgb]).unwrap();
    close(solved.warmth, correction.warmth);
    close(solved.tint, correction.tint);
    let positive = antitone::grade::GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(GradeSettings {
            wb: solved,
            ..GradeSettings::default()
        }),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            interpretation,
            FilmBaseline::default(),
            layers,
            DMat3::IDENTITY,
        )
    })
    .unwrap()
    .apply(scan, [0, 0])
    .unwrap();
    close_rgb(positive.rgb, DVec3::splat(0.2));
}

#[test]
fn patch_mean_preserves_signed_hdr_channels() {
    let pixels = [
        DVec3::new(4., -1., 0.5),
        DVec3::new(2., 0.5, -1.5),
        DVec3::new(-3., 2., 4.),
        DVec3::new(1., -0.5, 1.),
    ];
    assert_eq!(mean(&pixels).unwrap(), DVec3::new(1., 0.25, 1.));
}

#[test]
fn weighted_patch_mean_normalizes_fractional_weights_without_clipping() {
    let pixels = [
        (DVec3::new(4., -2., 0.5), 0.5),
        (DVec3::new(-2., 6., 4.5), 1.5),
    ];
    assert_eq!(weighted_mean(&pixels).unwrap(), DVec3::new(-0.5, 4., 3.5));
}

#[test]
fn patch_means_reject_empty_inputs() {
    assert!(matches!(mean(&[]), Err(Error::UnusableSample(_))));
    assert!(matches!(weighted_mean(&[]), Err(Error::UnusableSample(_))));
}

#[test]
fn patch_means_reject_nonfinite_pixels_in_each_channel() {
    for channel in 0..3 {
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut pixel = DVec3::ONE;
            pixel[channel] = value;
            assert_eq!(mean(&[pixel]), Err(Error::NonFinitePixel { channel }));
            assert_eq!(
                weighted_mean(&[(pixel, 1.)]),
                Err(Error::NonFinitePixel { channel })
            );
        }
    }
}

#[test]
fn patch_means_reject_overflow() {
    let pixel = DVec3::splat(f64::MAX);
    assert_eq!(mean(&[pixel, pixel]), Err(Error::NumericalOverflow));
    assert_eq!(
        weighted_mean(&[(pixel, 1.), (pixel, 1.)]),
        Err(Error::NumericalOverflow)
    );
}

#[test]
fn weighted_patch_mean_rejects_nonpositive_or_nonfinite_weights() {
    for weight in [0., -1., f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert!(matches!(
            weighted_mean(&[(DVec3::ONE, weight)]),
            Err(Error::UnusableSample(_))
        ));
    }
}

#[test]
fn weighted_patch_mean_propagates_sample_read_failure() {
    let samples = [
        Ok((DVec3::ONE, 1.)),
        Err(Error::InvalidParameter("sample read failed")),
    ];
    assert_eq!(
        weighted_mean_iter(samples),
        Err(Error::InvalidParameter("sample read failed"))
    );
}

#[test]
fn layer_white_balance_fits_constant_and_varying_coverage_including_partial_strength() {
    use antitone::sampling::adjustment_layer_white_balance;
    let expected = Balance {
        warmth: 0.24,
        tint: -0.16,
    };
    for weights in [
        vec![1.; 4],
        vec![0.35; 4],
        vec![1e-5; 4],
        vec![1e-6; 4],
        vec![0., 0.1, 0.35, 0.7],
        vec![0.8, 0.6, 0.4, 0.2],
    ] {
        let pixels: Vec<_> = weights
            .iter()
            .enumerate()
            .map(|(i, &weight)| {
                let cast = Balance {
                    warmth: -weight * expected.warmth,
                    tint: -weight * expected.tint,
                };
                (
                    wb_matrix(cast).unwrap() * DVec3::splat(0.15 + i as f64 * 0.08),
                    0.25 + i as f64,
                    weight,
                )
            })
            .collect();
        let actual = adjustment_layer_white_balance(&pixels).unwrap();
        assert!(
            (actual.warmth - expected.warmth).abs() < 1e-8,
            "{weights:?}: {actual:?}"
        );
        assert!(
            (actual.tint - expected.tint).abs() < 1e-8,
            "{weights:?}: {actual:?}"
        );
        let corrected: Vec<_> = pixels
            .iter()
            .map(|&(rgb, area, weight)| {
                (
                    wb_matrix(Balance {
                        warmth: weight * actual.warmth,
                        tint: weight * actual.tint,
                    })
                    .unwrap()
                        * rgb,
                    area,
                )
            })
            .collect();
        let mean = weighted_mean(&corrected).unwrap();
        assert!((mean - DVec3::splat(mean.y)).abs().max_element() < 1e-9);
    }
}

#[test]
fn layer_white_balance_rejects_uncovered_invalid_and_unreachable_patches() {
    use antitone::sampling::adjustment_layer_white_balance;
    assert!(adjustment_layer_white_balance(&[]).is_err());
    assert!(adjustment_layer_white_balance(&[(DVec3::ONE, 1., 0.)]).is_err());
    for weight in [f64::NAN, -0.1, 1.1] {
        assert!(adjustment_layer_white_balance(&[(DVec3::ONE, 1., weight)]).is_err());
    }
    let cast = wb_matrix(Balance {
        warmth: -0.5,
        tint: 0.,
    })
    .unwrap()
        * DVec3::ONE;
    assert!(
        adjustment_layer_white_balance(&[(cast, 1., 0.1)]).is_err(),
        "a correction outside the layer's control range must not be silently clamped"
    );
}

#[test]
fn layer_white_balance_respects_fractional_patch_area_when_samples_disagree() {
    use antitone::sampling::adjustment_layer_white_balance;
    let a = wb_matrix(Balance {
        warmth: -0.1,
        tint: 0.05,
    })
    .unwrap()
        * DVec3::splat(0.25);
    let b = wb_matrix(Balance {
        warmth: 0.08,
        tint: -0.1,
    })
    .unwrap()
        * DVec3::splat(0.3);
    let expected_full_strength = neutral_wb(a * 0.25 + b * 0.75).unwrap();
    let actual = adjustment_layer_white_balance(&[(a, 0.25, 0.4), (b, 0.75, 0.4)]).unwrap();
    assert!((actual.warmth - expected_full_strength.warmth / 0.4).abs() < 1e-8);
    assert!((actual.tint - expected_full_strength.tint / 0.4).abs() < 1e-8);
    let repeated =
        adjustment_layer_white_balance(&[(a, 1., 0.4), (b, 1., 0.4), (b, 1., 0.4), (b, 1., 0.4)])
            .unwrap();
    assert!((actual.warmth - repeated.warmth).abs() < 1e-8);
    assert!((actual.tint - repeated.tint).abs() < 1e-8);
    let unweighted = adjustment_layer_white_balance(&[(a, 1., 0.4), (b, 1., 0.4)]).unwrap();
    assert!((actual.warmth - unweighted.warmth).abs() > 0.01);
    assert_eq!(
        adjustment_layer_white_balance(&[(DVec3::ONE, 1., 1e-5)]).unwrap(),
        Balance::default()
    );
}

#[test]
fn one_photographic_stage_grades_working_positives_without_input_settings() {
    use antitone::{
        adjustment_layers::{AdjustmentLayer, GradingPipeline},
        grade::{GradeSettings, GradingSnapshot},
    };
    let grade = GradingPipeline::new(
        FilmBaseline {
            exposure: 0.5,
            ..Default::default()
        },
        GradingSnapshot::new(vec![AdjustmentLayer::global(GradeSettings {
            exposure: 0.25,
            ..Default::default()
        })])
        .unwrap(),
    )
    .unwrap();
    for rgb in [DVec3::splat(0.18), DVec3::new(-0.02, 0.4, 1.3)] {
        let actual = grade.apply(rgb, [37, 19]).unwrap();
        assert!((actual - rgb * 0.75_f64.exp2()).abs().max_element() < 1e-12);
    }
}
