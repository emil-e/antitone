use antitone::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerPipeline},
    color::{Balance, neutral_wb, wb_matrix},
    grade::{GradeSettings, GradingSnapshot},
    processing::{
        Calibration, Characteristic, FilmBaseline, Illumination, InputPipeline, NegativeInput,
        Pipeline, corrected_densities,
    },
    sampling::white_balance,
};
use glam::{DMat3, DVec3};

fn calibration() -> Calibration {
    Calibration {
        dmin: DVec3::new(0.75, 0.48, 0.22),
    }
}

fn matrix() -> DMat3 {
    DMat3::from_cols_array_2d(&[
        [0.8767175580708746, 0.3018477786064227, -0.1785653305505068],
        [-0.02715515093509285, 1.388610987488144, -0.3614556452257823],
        [0.001892225308476811, -0.15268496171037918, 1.15079274266198],
    ])
    .transpose()
}

fn close(a: DVec3, b: DVec3) {
    assert!(
        (a - b).abs().max_element() <= 2e-12 + 2e-11 * b.abs().max_element(),
        "{a:?} != {b:?}"
    );
}

// The scanner study's chromatic probe under 6500 K white light. Projecting
// its corrected densities [0.918311369764, 0.496238772950, 0.362546851786]
// through the K pair and default characteristic gives this ungraded AP1.
const PROBE_AP1: DVec3 = DVec3::new(0.3313683417103944, 0.13434622459340262, 0.08131607182214338);

fn probe() -> DVec3 {
    calibration().dmin * DVec3::new(0.51, 0.44, 0.38).map(|d| 10_f64.powf(-d))
}

#[test]
fn camera_characterizes_density_without_a_second_camera_matrix_before_wb() {
    let cal = calibration();
    let roll = FilmBaseline {
        exposure: 1.25,
        wb: Balance {
            warmth: -0.35,
            tint: 0.15,
        },
    };
    let photo = GradeSettings {
        exposure: -0.5,
        wb: Balance {
            warmth: 0.2,
            tint: -0.1,
        },
        ..GradeSettings::default()
    };
    let ungraded = InputPipeline::new(cal, matrix())
        .unwrap()
        .apply(probe())
        .unwrap()
        .rgb;
    close(ungraded, PROBE_AP1);
    assert!((matrix() * ungraded - ungraded).abs().max_element() > 0.01);
    let layers = GradingSnapshot::new(vec![AdjustmentLayer::global(photo)]).unwrap();
    let actual = AdjustmentLayerPipeline::new(cal, roll, layers, matrix())
        .unwrap()
        .apply(probe(), [0, 0])
        .unwrap();
    close(
        actual.rgb,
        wb_matrix(photo.wb).unwrap() * wb_matrix(roll.wb).unwrap() * PROBE_AP1 * 0.75_f64.exp2(),
    );
}

#[test]
fn gamma_balance_scales_corrected_densities_before_record_separation() {
    let mut negative = NegativeInput::from(calibration());
    negative.characteristic = Characteristic {
        gamma: 0.68,
        toe: 3.875,
        shoulder: 0.02,
    };
    negative.set_gamma_balance(Balance {
        warmth: 0.2,
        tint: -0.1,
    });
    // Same study probe with log-opponent offsets removed from the corrected
    // densities, then the K pair with the above non-default characteristic.
    let expected = DVec3::new(
        0.19271503758964265,
        0.09053917484316963,
        0.07813804244561437,
    );
    for gains in [DVec3::ONE, DVec3::new(2., 0.75, 0.4)] {
        let basis = matrix() * DMat3::from_diagonal(gains);
        let pipeline = InputPipeline::new(negative, basis).unwrap();
        close(pipeline.apply(probe()).unwrap().rgb, expected);
    }
}

#[test]
fn white_balance_is_a_replacement_residual_after_roll_wb_not_a_second_total_correction() {
    let total = neutral_wb(PROBE_AP1).unwrap();
    let roll = FilmBaseline {
        wb: Balance {
            warmth: 0.12,
            tint: -0.03,
        },
        ..FilmBaseline::default()
    };
    let before_photo = Pipeline::new(calibration(), roll, matrix())
        .unwrap()
        .apply(probe())
        .unwrap()
        .rgb;
    let residual = white_balance(&[before_photo]).unwrap();
    assert!((residual.warmth - (total.warmth - roll.wb.warmth)).abs() < 1e-11);
    assert!((residual.tint - (total.tint - roll.wb.tint)).abs() < 1e-11);
    let photo = GradeSettings {
        wb: residual,
        ..GradeSettings::default()
    };
    let layers = GradingSnapshot::new(vec![AdjustmentLayer::global(photo)]).unwrap();
    let corrected = AdjustmentLayerPipeline::new(calibration(), roll, layers, matrix())
        .unwrap()
        .apply(probe(), [0, 0])
        .unwrap()
        .rgb;
    close(corrected, wb_matrix(total).unwrap() * PROBE_AP1);
    close(corrected, DVec3::splat(corrected.y));
}

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
#[test]
fn gamma_fit_recovers_corrected_spans_across_densities_not_camera_light_or_ap1() {
    use antitone::roll_analysis::balance_from_spans;
    use antitone::sampling::weighted_mean;

    // Follow a ray in net printing densities. Project it through the offline
    // narrowband fit: the sensor readings curve even as the balance stays fixed.
    let light = Illumination::NarrowbandRgb {};
    let cal = calibration();
    let linear = DVec3::new(0.502690741051885, 0.4418525255786043, 0.3799595977132542);
    let bend = DVec3::new(
        0.00730925894811488,
        -0.001852525578604337,
        0.000040402286745812,
    );
    let corrected = DVec3::new(0.6206192206493966, 0.45592139218685174, 0.3739513951206653);
    let expected = balance_from_spans(corrected).unwrap().unwrap();
    assert_ne!(
        expected,
        balance_from_spans(linear + bend).unwrap().unwrap()
    );
    for strength in [0.025, 0.1, 0.5, 1., 2., 4.] {
        let measured = (linear + bend * strength) * strength;
        let scan = cal.dmin * measured.map(|d| 10_f64.powf(-d));
        let span = corrected_densities(scan, cal, light, matrix()).unwrap();
        close(span, corrected * strength);
        let fitted = balance_from_spans(span).unwrap().unwrap();
        assert!((fitted.warmth - expected.warmth).abs() < 1e-10);
        assert!((fitted.tint - expected.tint).abs() < 1e-10);
        let balanced = span / fitted.offsets().unwrap().exp();
        close(balanced, DVec3::splat(balanced.y));
    }

    // The picker measures the weighted camera patch before taking logarithms.
    let delta = probe() * DVec3::new(0.1, -0.2, 0.25);
    let patch = [(probe() + delta, 0.5), (probe() - delta * 0.5, 1.)];
    let span = corrected_densities(weighted_mean(&patch).unwrap(), cal, light, matrix()).unwrap();
    close(span, corrected);
    let per_site = patch.map(|(p, w)| (corrected_densities(p, cal, light, matrix()).unwrap(), w));
    assert!(
        (weighted_mean(&per_site).unwrap() - span)
            .abs()
            .max_element()
            > 0.001
    );
    for scan in [cal.dmin, cal.dmin * 1.1] {
        let span = corrected_densities(scan, cal, light, matrix()).unwrap();
        assert!(balance_from_spans(span).is_err());
    }
}

#[cfg(feature = "gpu")]
#[test]
fn gpu_parameter_admission_does_not_require_a_range_proof_for_all_camera_samples() {
    use antitone::photographic::stages::interpretation::InputTransform;
    let cal = Calibration {
        dmin: DVec3::splat(0.001),
    };
    // A large representable camera gain is normalized by characterization.
    InputTransform::new(cal, DMat3::from_diagonal(DVec3::splat(3e35))).unwrap();
}

#[test]
fn invalid_camera_basis_and_nonfinite_measurements_reject() {
    for invalid in [DMat3::ZERO, DMat3::from_diagonal(DVec3::splat(f64::NAN))] {
        assert!(Pipeline::new(calibration(), FilmBaseline::default(), invalid).is_err());
        assert!(
            corrected_densities(probe(), calibration(), Illumination::default(), invalid).is_err()
        );
    }
    assert!(
        corrected_densities(
            DVec3::splat(f64::NAN),
            calibration(),
            Illumination::default(),
            matrix()
        )
        .is_err()
    );
}
