use super::*;

fn estimate_anchor_spans(
    frames: &[FrameSamples<'_>],
    input: InputInterpretation,
    base: DVec3,
    model: &mut impl ForwardModel,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<Proposal>, Error> {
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
    let input = NegativeInput::from(Calibration {
        dmin: base,
        dmax: dense,
    })
    .into();
    let analyze = |frames: &[FrameSamples<'_>]| {
        estimate_anchor_spans(
            frames,
            input,
            base,
            &mut model::ScalarReference,
            &mut || false,
        )
    };
    let proposal = analyze(&frames).unwrap().unwrap();
    let reference = analyze(&[frames[3], frames[1], frames[0]])
        .unwrap()
        .unwrap();
    assert_eq!(proposal.negative, reference.negative);
    assert_eq!(proposal.roll, reference.roll);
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
fn anchor_spans_set_proportional_channel_gammas_without_moving_the_anchors() {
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
    let result = estimate_anchor_spans(
        &frames,
        NegativeInput::from(Calibration {
            dmin: base,
            dmax: dense,
        })
        .into(),
        base,
        &mut model::ScalarReference,
        &mut || false,
    )
    .unwrap()
    .unwrap();
    let negative = result.negative;
    assert!((negative.calibration.dmin - base).abs().max_element() < 1e-12);
    assert!((negative.calibration.dmax - dense).abs().max_element() < 1e-12);
    assert_eq!(negative.gamma, 0.60);
    assert!(
        (negative.channel_gammas().unwrap() - spans * 0.60)
            .abs()
            .max_element()
            < 1e-12
    );
    assert!((result.roll.exposure - 0.18_f64.log2()).abs() < 1e-10);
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
            NegativeInput::from(Calibration {
                dmin: base,
                dmax: dense,
            })
            .into(),
            base,
            &mut model::ScalarReference,
            &mut || false,
        )
    };

    let proposal = estimate(&picture).unwrap().unwrap();
    let calibration = proposal.negative.calibration;
    assert!((calibration.dmin - base).abs().max_element() < 1e-12);
    assert!((calibration.dmax - dense).abs().max_element() < 1e-12);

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
    let input = NegativeInput::from(Calibration {
        dmin: base,
        dmax: dense,
    })
    .into();
    let anchors = |rebate| estimate_anchors(&frames, input, rebate, &mut || false);
    let measured = anchors(base).unwrap().unwrap().calibration;
    assert_eq!(measured.dmin, base);
    assert!((measured.dmax - dense).abs().max_element() < 1e-14);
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
    let mut input = NegativeInput::from(Calibration {
        dmin: base,
        dmax: dense,
    });
    input.gamma_balance = Balance {
        warmth: 0.25,
        tint: 0.05,
    };
    let result = estimate_anchor_spans(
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
