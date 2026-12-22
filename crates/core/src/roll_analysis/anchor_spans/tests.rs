use super::*;
use crate::processing::Calibration;

fn negative() -> NegativeInput {
    NegativeInput::from(Calibration {
        dmin: DVec3::new(0.8, 0.4, 0.2),
    })
}

#[test]
fn a_photo_without_picture_samples_still_receives_the_roll_baseline() {
    let picture = vec![DVec3::splat(0.05); 512];
    let positives = [vec![], picture.clone(), vec![], picture.clone()];
    let analyze = |frames: &[Vec<DVec3>]| {
        baseline(frames, negative(), None, &|| false)
            .unwrap()
            .unwrap()
    };
    let proposal = analyze(&positives);
    let reference = analyze(&[picture]);
    assert_eq!(proposal.baseline, reference.baseline);
    assert_eq!(proposal.photos.len(), positives.len());
    assert_eq!(proposal.frames[1].exposure_samples, 512);
    for index in [0, 2] {
        assert_eq!(proposal.frames[index].balance_samples, 0);
        assert_eq!(proposal.frames[index].exposure_samples, 0);
    }
    assert!(matches!(
        dense_tails(&[vec![], vec![]], &|| false),
        Err(Error::UnusableSample(_))
    ));
}

#[test]
fn corrected_spans_set_proportional_slopes_without_moving_base_or_characteristic() {
    let spans = DVec3::new(0.8, 1., 1.25);
    let mut input = negative();
    input.characteristic.gamma = 0.93;
    input.characteristic.toe = 1.2;
    let fit = |depth| {
        fit_gamma(&[vec![spans * depth; 1024]], input, &|| false)
            .unwrap()
            .unwrap()
    };
    let result = fit(1.);
    assert_eq!(result.calibration, input.calibration);
    assert_eq!(result.characteristic, input.characteristic);
    // The test spans have unit geometric mean. A common density multiplier
    // must not alter their effect on the relative slopes.
    for fitted in [result, fit(2.)] {
        let slopes = fitted.gamma_balance().offsets().unwrap().exp();
        assert!((slopes - spans).abs().max_element() < 1e-12);
    }
}

#[test]
fn final_exposure_meters_each_frame_once_under_the_accepted_white_balance() {
    let middle = DVec3::new(0.12, 0.06, 0.03);
    let pictures = [
        vec![middle * 0.25, DVec3::ZERO, DVec3::splat(-0.02)],
        vec![],
        vec![middle],
        vec![middle * 3.; 40],
    ];
    let wb = Balance {
        warmth: 0.42,
        tint: -0.15,
    };
    let proposal = baseline(&pictures, negative(), Some(wb), &|| false)
        .unwrap()
        .unwrap();
    let y = (AP1_TO_XYZ * wb_matrix(wb).unwrap() * middle).y;
    assert!((y * proposal.baseline.exposure.exp2() - 0.18).abs() < 1e-12);
    assert_eq!(
        proposal
            .frames
            .iter()
            .map(|f| f.exposure_samples)
            .collect::<Vec<_>>(),
        [1, 0, 1, 40]
    );
    assert!(proposal.photos.iter().all(|photo| photo.exposure == 0.));
    assert!(
        baseline(&pictures, negative(), Some(wb), &|| true)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        baseline(&[vec![DVec3::ZERO]], negative(), Some(wb), &|| false),
        Err(Error::UnusableSample(_))
    ));
}

#[test]
fn roll_exposure_is_bounded_even_when_the_median_lies_outside_the_range() {
    let limit = crate::processing::MAX_EXPOSURE;
    for sign in [-1., 1.] {
        let level = 0.18 * (-sign * (limit + 1.)).exp2();
        let picture = vec![DVec3::splat(level); 512];
        let proposal = baseline(&[picture], negative(), None, &|| false)
            .unwrap()
            .unwrap();
        assert_eq!(proposal.frames[0].exposure_samples, 512);
        assert_eq!(proposal.baseline.exposure, sign * limit);
    }
}

#[test]
fn unrepresentable_spans_keep_the_incoming_balance_without_clamping() {
    let densities = [vec![DVec3::new(0.02, 0.2, 2.); 1024]];
    let mut input = negative();
    input.set_gamma_balance(Balance {
        warmth: 0.25,
        tint: 0.05,
    });
    let result = fit_gamma(&densities, input, &|| false).unwrap().unwrap();
    assert_eq!(result, input);
}

#[test]
fn dense_tails_select_independent_quantiles_and_weight_contributing_frames_equally() {
    let n = 1001;
    let source: Vec<_> = (0..n)
        .map(|i| {
            let d = |j| j as f64 / 1000.;
            DVec3::new(d(i), d(1000 - i), d((i + 500) % n))
        })
        .collect();
    let dense = dense_tails(std::slice::from_ref(&source), &|| false)
        .unwrap()
        .unwrap();
    assert!((dense - DVec3::splat(0.995)).abs().max_element() < 1e-12);
    assert!(!source.iter().any(|v| v.min_element() > 0.9));

    let repeated: Vec<_> = source.iter().flat_map(|&p| [p; 4]).collect();
    let fit = |picture| {
        let frames = [picture, vec![], vec![DVec3::ZERO; n]];
        dense_tails(&frames, &|| false).unwrap().unwrap()
    };
    let two_frames = fit(source);
    // With 2002 samples, 10.005 samples lie above the interpolated upper tail.
    assert!((two_frames - DVec3::splat(0.989995)).abs().max_element() < 1e-12);
    assert_eq!(two_frames, fit(repeated));
}

#[test]
fn isolated_extremes_cannot_set_the_tail_and_retirement_keeps_no_partial_fit() {
    let mut picture = vec![DVec3::ONE; 1024];
    picture[0] = DVec3::splat(38.);
    let densities = [picture];
    assert_eq!(
        dense_tails(&densities, &|| false).unwrap().unwrap(),
        DVec3::ONE
    );
    assert!(
        fit_gamma(&densities, negative(), &|| true)
            .unwrap()
            .is_none()
    );
}

#[test]
fn balance_rejects_nonfinite_nonpositive_or_indistinct_spans() {
    for span in [f64::NAN, f64::INFINITY, 0., -0.3, 1e-7] {
        assert!(matches!(
            balance_from_spans(DVec3::new(0.2, span, 0.25)),
            Err(Error::InvalidCalibration { channel: 1, .. })
        ));
    }
}
