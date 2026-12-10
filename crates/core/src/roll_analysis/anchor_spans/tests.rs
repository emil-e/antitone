use super::*;

fn estimate_anchor_spans(
    frames: &[FrameSamples<'_>],
    input: InputInterpretation,
    base: DVec3,
    model: &mut impl ForwardModel,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<(Proposal, f64)>, Error> {
    let Some(negative) = estimate_anchors(frames, input, base, cancelled)? else {
        return Ok(None);
    };
    grade_anchors(frames, negative, model, cancelled)
}

#[test]
fn independent_sample_contributions_still_grade_the_entire_roll() {
    let base = DVec3::splat(0.5);
    let dense = DVec3::splat(0.05);
    let film = [base; 1024];
    let picture = [dense; 512];
    let frame = |film, picture| FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        film,
        picture,
    };
    let frames = [
        frame(&film[..], &[]),
        frame(&[], &picture[..]),
        frame(&[], &[]),
        frame(&film[..], &picture[..]),
    ];
    let input = NegativeInput::from(Calibration { dmin: base }).into();
    let analyze = |frames: &[FrameSamples<'_>]| {
        estimate_anchor_spans(
            frames,
            input,
            base,
            &mut model::ScalarReference,
            &mut || false,
        )
    };
    let (proposal, classifier_ev) = analyze(&frames).unwrap().unwrap();
    let (reference, reference_ev) = analyze(&[frames[3], frames[1], frames[0]])
        .unwrap()
        .unwrap();
    assert_eq!(proposal.negative, reference.negative);
    assert_eq!(proposal.baseline, reference.baseline);
    assert_eq!(classifier_ev, reference_ev);
    assert_eq!(proposal.photos.len(), frames.len());
    assert_eq!(proposal.frames[0].film_samples, 1024);
    assert_eq!(proposal.frames[1].film_samples, 0);
    assert_eq!(proposal.frames[1].exposure_samples, 512);
    for index in [0, 2] {
        assert_eq!(proposal.frames[index].picture_samples, 0);
        assert_eq!(proposal.frames[index].balance_samples, 0);
        assert_eq!(proposal.frames[index].exposure_samples, 0);
    }
    assert!(matches!(
        analyze(&[frames[0], frames[2]]),
        Err(Error::UnusableSample(
            "no eligible roll picture samples for Dmax"
        ))
    ));
}

#[test]
fn anchor_spans_set_proportional_channel_gammas_without_moving_the_base() {
    let spans = DVec3::new(0.8, 1., 1.25);
    let base = DVec3::new(0.24, 0.36, 0.48);
    let dense = base * (-spans).exp();
    let film = [base; 2048];
    let picture = [dense; 1024];
    let frames = [FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        film: &film,
        picture: &picture,
    }];
    let input = NegativeInput {
        response: crate::processing::Response {
            toe: 1.,
            shoulder: 0.,
        },
        gamma: 1.,
        ..NegativeInput::from(Calibration { dmin: base })
    };
    let (result, classifier_ev) = estimate_anchor_spans(
        &frames,
        input.into(),
        base,
        &mut model::ScalarReference,
        &mut || false,
    )
    .unwrap()
    .unwrap();
    let negative = result.negative;
    assert_eq!(negative.calibration.dmin, base);
    assert_eq!(negative.gamma, input.gamma);
    assert_eq!(negative.response, input.response);
    assert!(
        (negative.channel_gammas().unwrap() - spans)
            .abs()
            .max_element()
            < 1e-12
    );

    // At the dense tail all three density/gamma ratios are one, but their positive
    // value is not one: rendering uses the ISO reference rather than the measured tail.
    let speed_positive = 0.18 / 6.942004590872447;
    let dense_positive = speed_positive * 1.0_f64.exp_m1() / (10_f64.powf(0.15) - 1.);
    assert_eq!(result.baseline.exposure, 0.);
    assert!((classifier_ev - (0.18 / dense_positive).log2()).abs() < 1e-10);

    // Uniformly deeper tails give the same gamma balance and must not darken
    // an unchanged camera pixel through a hidden white anchor.
    let deeper_picture = [base * (-2. * spans).exp(); 1024];
    let deeper_frames = [FrameSamples {
        picture: &deeper_picture,
        ..frames[0]
    }];
    let deeper = estimate_anchors(&deeper_frames, input.into(), base, &mut || false)
        .unwrap()
        .unwrap();
    let unchanged = base * 0.5;
    let rendered = |settings| {
        Inversion::new(settings)
            .unwrap()
            .apply(unchanged)
            .unwrap()
            .rgb
    };
    assert!((rendered(negative) - rendered(deeper)).abs().max_element() < 1e-12);
}

#[test]
fn classifier_meter_can_exceed_authored_ev_limit_without_changing_proposed_exposure() {
    let base = DVec3::splat(0.5);
    let dense = base * 0.1;
    let film = [base; 512];
    let picture = [dense; 512];
    let frames = [FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        film: &film,
        picture: &picture,
    }];
    let input = NegativeInput {
        gamma: crate::processing::MIN_GAMMA,
        ..NegativeInput::from(Calibration { dmin: base })
    };
    let (proposal, classifier_ev) = estimate_anchor_spans(
        &frames,
        input.into(),
        base,
        &mut model::ScalarReference,
        &mut || false,
    )
    .unwrap()
    .unwrap();
    assert!(classifier_ev < -crate::processing::MAX_EXPOSURE);
    assert_eq!(proposal.baseline.exposure, 0.);
    assert_eq!(proposal.frames[0].exposure_samples, picture.len());

    let positive = Inversion::new(proposal.negative)
        .unwrap()
        .apply(dense)
        .unwrap()
        .rgb;
    let wb = wb_matrix(proposal.baseline.wb).unwrap();
    let preview_y = (AP1_TO_XYZ * (wb * positive)).y * classifier_ev.exp2();
    assert!((preview_y - 0.18).abs() < 1e-12);
}

#[test]
fn isolated_black_picture_pixels_do_not_block_calibration_but_a_black_anchor_does() {
    let base = DVec3::splat(0.5);
    let dense = DVec3::splat(0.05);
    let film = [base; 1024];
    let mut picture = [dense; 1024];
    picture[0] = DVec3::ZERO;
    let estimate = |picture: &[DVec3]| {
        estimate_anchor_spans(
            &[FrameSamples {
                camera_to_ap1: DMat3::IDENTITY,
                film: &film,
                picture,
            }],
            NegativeInput::from(Calibration { dmin: base }).into(),
            base,
            &mut model::ScalarReference,
            &mut || false,
        )
    };

    let (proposal, _) = estimate(&picture).unwrap().unwrap();
    let calibration = proposal.negative.calibration;
    assert_eq!(calibration.dmin, base);
    assert_eq!(proposal.negative.gamma_balance, Balance::default());

    picture[..8].fill(DVec3::ZERO);
    assert!(matches!(
        estimate(&picture),
        Err(Error::InvalidCalibration { .. })
    ));
}

#[test]
fn measured_rebate_is_used_as_dmin_or_rejected_without_using_other_film_samples() {
    let base = DVec3::new(0.52, 0.4, 0.22);
    let dense = base * 0.1;
    let film = [base * 1.12; 512];
    let picture = [dense; 512];
    let frames = [FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        film: &film,
        picture: &picture,
    }];
    let input = NegativeInput::from(Calibration { dmin: base }).into();
    let anchors = |rebate| estimate_anchors(&frames, input, rebate, &mut || false);
    let measured = anchors(base).unwrap().unwrap().calibration;
    assert_eq!(measured.dmin, base);
    assert!(matches!(
        anchors(dense * 0.9),
        Err(Error::InvalidCalibration { .. })
    ));
}

#[test]
fn unrepresentable_anchor_spans_keep_the_incoming_balance_without_clamping() {
    let base = DVec3::splat(0.8);
    let dense = base * (-DVec3::new(0.02, 0.2, 2.)).exp();
    let film = [base; 2048];
    let picture = [dense; 1024];
    let frames = [FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        film: &film,
        picture: &picture,
    }];
    let mut input = NegativeInput::from(Calibration { dmin: base });
    input.gamma_balance = Balance {
        warmth: 0.25,
        tint: 0.05,
    };
    let (result, _) = estimate_anchor_spans(
        &frames,
        input.into(),
        base,
        &mut model::ScalarReference,
        &mut || false,
    )
    .unwrap()
    .unwrap();
    assert_eq!(result.negative.gamma_balance, input.gamma_balance);
}

#[test]
fn dense_tails_select_independent_quantiles_and_weight_contributing_frames_equally() {
    let base = DVec3::new(0.8, 0.4, 0.2);
    let n = 1001;
    let source: Vec<_> = (0..n)
        .map(|i| {
            let t = |j| 0.05 + 0.75 * j as f64 / 1000.;
            base * DVec3::new(t(i), t(1000 - i), t((i + 500) % n))
        })
        .collect();
    let frame = FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        film: &[],
        picture: &source,
    };
    let dense = estimate_dmax(&[frame], &mut || false).unwrap().unwrap();
    assert!((dense - base * 0.05375).abs().max_element() < 1e-12);
    assert!(!source.iter().any(|v| (*v / base).max_element() < 0.08));

    let brighter = vec![base * 0.85; n];
    let repeated: Vec<_> = source.iter().flat_map(|&p| [p; 4]).collect();
    let fit = |picture| {
        estimate_dmax(
            &[
                FrameSamples { picture, ..frame },
                FrameSamples {
                    picture: &brighter,
                    ..frame
                },
            ],
            &mut || false,
        )
        .unwrap()
        .unwrap()
    };
    let two_frames = fit(&source);
    assert!((two_frames - base * 0.05750375).abs().max_element() < 1e-12);
    assert_eq!(two_frames, fit(&repeated));
}

#[test]
fn balance_rejects_nonfinite_nonpositive_inverted_or_indistinct_anchors() {
    let base = DVec3::splat(0.8);
    for dense in [f64::NAN, 0., -0.3, 0.9, 0.8, 0.8 * (1. - 1e-7)] {
        assert!(matches!(
            balance_from_anchors(base, DVec3::new(0.2, dense, 0.25)),
            Err(Error::InvalidCalibration { channel: 1, .. })
        ));
    }
}
