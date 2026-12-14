use super::*;
use crate::processing::Inversion;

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
    let Some(mut proposal) = prepare_baseline(frames, negative, None, model, cancelled)? else {
        return Ok(None);
    };
    Ok(meter_baseline(&mut proposal, frames, model, cancelled)?.then_some(proposal))
}

#[test]
fn a_photo_without_picture_samples_still_receives_the_roll_baseline() {
    let base = DVec3::splat(0.5);
    let picture = [DVec3::splat(0.05); 512];
    let frame = |picture| FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        picture,
    };
    let frames = [
        frame(&[]),
        frame(&picture[..]),
        frame(&[]),
        frame(&picture[..]),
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
    let proposal = analyze(&frames).unwrap().unwrap();
    let reference = analyze(&[frames[3], frames[1], frames[0]])
        .unwrap()
        .unwrap();
    assert_eq!(proposal.negative, reference.negative);
    assert_eq!(proposal.baseline, reference.baseline);
    assert_eq!(proposal.photos.len(), frames.len());
    assert_eq!(proposal.frames[1].exposure_samples, 512);
    for index in [0, 2] {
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
    let picture = [dense; 1024];
    let frames = [FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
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
    let result = estimate_anchor_spans(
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
    assert!((result.baseline.exposure - (0.18 / dense_positive).log2()).abs() < 1e-10);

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
fn final_exposure_meters_each_frame_once_under_the_accepted_white_balance() {
    struct PositiveFixture;

    impl ForwardModel for PositiveFixture {
        fn read(
            &mut self,
            _: NegativeInput,
            samples: &[DVec3],
            cancelled: &mut dyn FnMut() -> bool,
            consume: &mut dyn FnMut(usize, DVec3) -> Result<(), Error>,
        ) -> Result<bool, Error> {
            for (index, &positive) in samples.iter().enumerate() {
                if cancelled() {
                    return Ok(false);
                }
                consume(index, positive)?;
            }
            Ok(true)
        }
    }

    let middle = DVec3::new(0.12, 0.06, 0.03);
    let dark = [middle * 0.25, DVec3::ZERO, DVec3::new(-0.02, 0.5, 0.4)];
    let bright = [middle * 3.; 40];
    let reading = |picture| FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        picture,
    };
    let pictures = [
        reading(&dark),
        reading(&[]),
        reading(std::slice::from_ref(&middle)),
        reading(&bright),
    ];
    let negative = NegativeInput::from(Calibration { dmin: DVec3::ONE });
    let wb = Balance {
        warmth: 0.42,
        tint: -0.15,
    };
    let mut proposal = prepare_baseline(
        &pictures,
        negative,
        Some(wb),
        &mut PositiveFixture,
        &mut || false,
    )
    .unwrap()
    .unwrap();
    assert_eq!(proposal.baseline.exposure, 0.);

    assert!(
        meter_baseline(&mut proposal, &pictures, &mut PositiveFixture, &mut || {
            false
        })
        .unwrap()
    );
    let transform = AP1_TO_XYZ * wb_matrix(proposal.baseline.wb).unwrap();
    let y = (transform * middle).y;
    let gain = proposal.baseline.exposure.exp2();
    assert!((y * gain - 0.18).abs() < 1e-12);
    assert_eq!(
        proposal
            .frames
            .iter()
            .map(|f| f.exposure_samples)
            .collect::<Vec<_>>(),
        [1, 0, 1, 40]
    );
    assert!(proposal.photos.iter().all(|photo| photo.exposure == 0.));

    let baseline = proposal.baseline;
    assert!(!meter_baseline(&mut proposal, &pictures, &mut PositiveFixture, &mut || true).unwrap());
    assert_eq!(proposal.baseline, baseline);
}

#[test]
fn roll_exposure_is_bounded_even_when_the_median_lies_outside_the_range() {
    let base = DVec3::splat(0.5);
    let dense = base * 0.1;
    let picture = [dense; 512];
    let frames = [FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        picture: &picture,
    }];
    let input = NegativeInput {
        gamma: crate::processing::MIN_GAMMA,
        ..NegativeInput::from(Calibration { dmin: base })
    };
    let proposal = estimate_anchor_spans(
        &frames,
        input.into(),
        base,
        &mut model::ScalarReference,
        &mut || false,
    )
    .unwrap()
    .unwrap();
    assert_eq!(proposal.frames[0].exposure_samples, picture.len());
    let positive = Inversion::new(proposal.negative)
        .unwrap()
        .apply(dense)
        .unwrap()
        .rgb;
    let wb = wb_matrix(proposal.baseline.wb).unwrap();
    let unbounded = (0.18 / (AP1_TO_XYZ * (wb * positive)).y).log2();
    assert!(unbounded < -crate::processing::MAX_EXPOSURE);
    assert_eq!(proposal.baseline.exposure, -crate::processing::MAX_EXPOSURE);
}

#[test]
fn isolated_black_picture_pixels_do_not_block_calibration_but_a_black_anchor_does() {
    let base = DVec3::splat(0.5);
    let dense = DVec3::splat(0.05);
    let mut picture = [dense; 1024];
    picture[0] = DVec3::ZERO;
    let estimate = |picture: &[DVec3]| {
        estimate_anchor_spans(
            &[FrameSamples {
                camera_to_ap1: DMat3::IDENTITY,
                picture,
            }],
            NegativeInput::from(Calibration { dmin: base }).into(),
            base,
            &mut model::ScalarReference,
            &mut || false,
        )
    };

    let proposal = estimate(&picture).unwrap().unwrap();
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
fn a_measured_rebate_must_be_brighter_than_the_dense_tail() {
    let base = DVec3::new(0.52, 0.4, 0.22);
    let dense = base * 0.1;
    let picture = [dense; 512];
    let frames = [FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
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
    let picture = [dense; 1024];
    let frames = [FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        picture: &picture,
    }];
    let mut input = NegativeInput::from(Calibration { dmin: base });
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
fn anchor_fit_rejects_invalid_dense_evidence_and_respects_retirement() {
    let base = DVec3::splat(0.5);
    let input = NegativeInput::from(Calibration { dmin: base }).into();
    let frame = |picture| FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        picture,
    };
    let oversize = vec![DVec3::splat(0.05); MAX_SAMPLES_PER_FRAME + 1];
    assert!(matches!(
        estimate_anchors(&[frame(&oversize)], input, base, &mut || false),
        Err(Error::InvalidParameter(
            "roll analysis sample budget exceeded"
        ))
    ));
    let invalid = [DVec3::new(0.05, f64::NAN, 0.05)];
    assert!(matches!(
        estimate_anchors(&[frame(&invalid)], input, base, &mut || false),
        Err(Error::NonFinitePixel { channel: 1 })
    ));
    assert!(
        estimate_anchors(&[frame(&invalid)], input, base, &mut || true)
            .unwrap()
            .is_none()
    );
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
