use antitone::adjustment_layers::AdjustmentLayerSettings;
use antitone::{
    Error,
    color::{AP1_TO_XYZ, Balance, wb_matrix},
    processing::{Calibration, DEFAULT_GAMMA, Inversion, NegativeInput, Response},
    roll_analysis::{FrameSamples, MAX_SAMPLES_PER_FRAME, estimate},
};
use glam::{DMat3, DVec3};

const BASE: DVec3 = DVec3::new(0.8, 0.4, 0.2);

fn picture(n: usize, lo: f64, hi: f64) -> Vec<DVec3> {
    (0..n)
        .map(|i| BASE * (lo + (hi - lo) * i as f64 / (n - 1) as f64))
        .collect()
}

fn current(gamma: f64, response: Response) -> NegativeInput {
    NegativeInput {
        calibration: Calibration { dmin: BASE },
        response,
        gamma,
        gamma_balance: Balance::default(),
    }
}

fn default_current() -> NegativeInput {
    current(DEFAULT_GAMMA, Response::film())
}

fn proposal(
    frames: &[FrameSamples<'_>],
    current: NegativeInput,
) -> antitone::roll_analysis::Proposal {
    estimate(frames, current, || false).unwrap().unwrap()
}

fn negative(p: &antitone::roll_analysis::Proposal) -> NegativeInput {
    p.negative
}

fn calibration(p: &antitone::roll_analysis::Proposal) -> Calibration {
    p.negative.calibration
}

fn close(a: DVec3, b: DVec3) {
    assert!((a - b).abs().max_element() < 1e-11, "{a:?} != {b:?}");
}

fn iso_linear_positive(response: f64) -> f64 {
    // For gamma=toe=1 and no shoulder, the ISO speed-point transmission
    // 10^-0.15 yields response 10^0.15 - 1 and maps to 0.18 / 6.942004590872447.
    response / (10_f64.powf(0.15) - 1.) * (0.18 / 6.942004590872447)
}

fn response_ramp(count: usize, median: f64) -> Vec<DVec3> {
    // Vary luminance within each frame so the preceding gamma fit has tonal
    // evidence, while keeping an analytic median in linear response.
    (0..count)
        .map(|i| {
            let fraction = i as f64 / (count - 1) as f64;
            let response = median * (0.7 + 0.6 * fraction);
            BASE / (1. + response)
        })
        .collect()
}

#[test]
fn per_channel_development_scale_preserves_the_analyzed_positive_look() {
    let scale = DVec3::new(2., 1.25, 1.6);
    let film_unity = vec![BASE; 256];
    let film_scaled: Vec<_> = film_unity.iter().map(|&v| v * scale).collect();
    let source_unity = picture(1001, 0.05, 0.8);
    let source_scaled: Vec<_> = source_unity.iter().map(|&v| v * scale).collect();
    let matrix = DMat3::from_diagonal(DVec3::new(1.3, 0.8, 1.1));
    let unity = proposal(
        &[FrameSamples {
            camera_to_ap1: matrix,
            film: &film_unity,
            picture: &source_unity,
        }],
        default_current(),
    );
    let scaled_current = NegativeInput {
        calibration: Calibration { dmin: BASE * scale },
        ..default_current()
    };
    let scaled = proposal(
        &[FrameSamples {
            camera_to_ap1: matrix,
            film: &film_scaled,
            picture: &source_scaled,
        }],
        scaled_current,
    );

    close(calibration(&scaled).dmin, calibration(&unity).dmin * scale);
    assert!(
        (negative(&scaled).gamma_balance.warmth - negative(&unity).gamma_balance.warmth).abs()
            < 1e-9
    );
    assert!(
        (negative(&scaled).gamma_balance.tint - negative(&unity).gamma_balance.tint).abs() < 1e-9
    );
    assert!((scaled.baseline.wb.warmth - unity.baseline.wb.warmth).abs() < 1e-9);
    assert!((scaled.baseline.wb.tint - unity.baseline.wb.tint).abs() < 1e-9);
    assert!((scaled.baseline.exposure - unity.baseline.exposure).abs() < 1e-9);
    assert!((scaled.photos[0].exposure - unity.photos[0].exposure).abs() < 1e-9);

    let unity_pipeline = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(unity.photos[0]),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            unity.negative,
            unity.baseline,
            layers,
            matrix,
        )
    })
    .unwrap();
    let scaled_pipeline = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(scaled.photos[0]),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            scaled.negative,
            scaled.baseline,
            layers,
            matrix,
        )
    })
    .unwrap();
    for (&a, &b) in source_unity.iter().zip(&source_scaled) {
        let a = unity_pipeline.apply(a, [0, 0]).unwrap().rgb;
        let b = scaled_pipeline.apply(b, [0, 0]).unwrap().rgb;
        assert!((a - b).abs().max_element() < 1e-10, "{a:?} != {b:?}");
    }
}

#[test]
fn usable_film_is_pooled_without_requiring_every_frame_to_supply_base() {
    let film = vec![BASE; 256];
    let a = picture(512, 0.05, 0.5);
    let b = picture(512, 0.1, 0.8);
    let current = current(0.9, Response::film());
    let p = proposal(
        &[
            FrameSamples {
                camera_to_ap1: DMat3::IDENTITY,
                film: &film,
                picture: &a,
            },
            FrameSamples {
                camera_to_ap1: DMat3::IDENTITY,
                film: &[],
                picture: &b,
            },
        ],
        current,
    );
    close(calibration(&p).dmin, BASE);
    assert_eq!(negative(&p).gamma, current.gamma);
    assert_eq!(negative(&p).response, current.response);
    assert_eq!(p.frames[1].film_samples, 0);
    assert!(
        p.frames
            .iter()
            .all(|s| s.balance_samples == 512 && s.exposure_samples == 512)
    );
    assert!(
        negative(&p).gamma_balance.warmth.abs() < 1e-9
            && negative(&p).gamma_balance.tint.abs() < 1e-9
    );
    assert_ne!(p.baseline.exposure, 0.);
    assert_eq!(p.photos, vec![AdjustmentLayerSettings::default(); 2]);
}

#[test]
fn shared_roll_exposure_preserves_dark_and_bright_frame_placement() {
    let film = vec![BASE; 256];
    let median_responses = [4., 0.25, 1.];
    let pictures = median_responses.map(|median| response_ramp(512, median));
    let frames: Vec<_> = pictures
        .iter()
        .map(|picture| FrameSamples {
            camera_to_ap1: DMat3::IDENTITY,
            film: &film,
            picture,
        })
        .collect();
    let p = proposal(
        &frames,
        current(
            1.,
            Response {
                toe: 1.,
                shoulder: 0.,
            },
        ),
    );

    // The middle frame median sets the shared gain to place it at 0.18.
    let gain = 0.18 / iso_linear_positive(1.);
    assert!((p.baseline.exposure - gain.log2()).abs() < 1e-11);
    assert_eq!(p.photos, vec![AdjustmentLayerSettings::default(); 3]);

    for ((picture, photo), response) in pictures.iter().zip(&p.photos).zip(median_responses) {
        let layers = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
            antitone::adjustment_layers::AdjustmentLayer::global(*photo),
        ])
        .unwrap();
        let pipeline = antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            p.negative,
            p.baseline,
            layers,
            DMat3::IDENTITY,
        )
        .unwrap();
        let middle = picture.len() / 2;
        let middle_positive = |index: usize| pipeline.apply(picture[index], [0, 0]).unwrap().rgb;
        close(
            (middle_positive(middle - 1) + middle_positive(middle)) * 0.5,
            DVec3::splat(iso_linear_positive(response) * gain),
        );
    }
}

#[test]
fn frame_luminance_median_handles_skewed_and_even_populations() {
    let film = vec![BASE; 256];
    for (dark_count, middle_count, median_response) in [(301, 501, 1.), (500, 301, 0.625)] {
        let picture: Vec<_> = std::iter::repeat_n(BASE * 0.8, dark_count)
            .chain(std::iter::repeat_n(BASE * 0.5, middle_count))
            .chain(std::iter::repeat_n(BASE * 0.2, 199))
            .collect();
        let p = proposal(
            &[FrameSamples {
                camera_to_ap1: DMat3::IDENTITY,
                film: &film,
                picture: &picture,
            }],
            current(
                1.,
                Response {
                    toe: 1.,
                    shoulder: 0.,
                },
            ),
        );
        // These populations have responses 1/4, 1 and 4. The even case
        // averages 1/4 and 1; the bright fifth raises the mean but not either median.
        let gain = 0.18 / iso_linear_positive(median_response);
        assert!((p.baseline.exposure - gain.log2()).abs() < 1e-11);
    }
}

#[test]
fn roll_key_weights_frames_equally_and_averages_even_medians_in_linear_luminance() {
    let film = vec![BASE; 256];
    let pictures = [(512, 4.), (1024, 0.25), (2048, 1.), (8192, 2.)]
        .map(|(count, median)| response_ramp(count, median));
    let frames: Vec<_> = pictures
        .iter()
        .map(|picture| FrameSamples {
            camera_to_ap1: DMat3::IDENTITY,
            film: &film,
            picture,
        })
        .collect();
    let p = proposal(
        &frames,
        current(
            1.,
            Response {
                toe: 1.,
                shoulder: 0.,
            },
        ),
    );
    // Frame median responses are 4, 1/4, 1 and 2, making the key response 1.5.
    // Pooling pixels would give the largest frame more weight; averaging the
    // middle EVs would instead use a geometric mean.
    let gain = 0.18 / iso_linear_positive(1.5);
    assert!((p.baseline.exposure - gain.log2()).abs() < 1e-11);
    assert_eq!(p.photos, vec![AdjustmentLayerSettings::default(); 4]);
}

#[test]
fn repeated_samples_do_not_increase_a_frames_curve_or_wb_influence() {
    let film = vec![BASE; 256];
    let a = picture(512, 0.05, 0.3);
    let b: Vec<_> = picture(512, 0.3, 0.85)
        .into_iter()
        .map(|v| {
            let t = v / BASE;
            BASE * DVec3::new(t.x.powf(1.05), t.y.powf(0.97), t.z)
        })
        .collect();
    let repeated: Vec<_> = b.iter().flat_map(|v| std::iter::repeat_n(*v, 4)).collect();
    let matrix = DMat3::from_diagonal(DVec3::new(1.3, 0.8, 1.1));
    let fit = |second: &[DVec3]| {
        proposal(
            &[
                FrameSamples {
                    camera_to_ap1: matrix,
                    film: &film,
                    picture: &a,
                },
                FrameSamples {
                    camera_to_ap1: matrix,
                    film: &[],
                    picture: second,
                },
            ],
            default_current(),
        )
    };
    let original = fit(&b);
    let duplicated = fit(&repeated);
    assert!(
        (negative(&original).gamma_balance.warmth - negative(&duplicated).gamma_balance.warmth)
            .abs()
            < 1e-11
    );
    assert!(
        (negative(&original).gamma_balance.tint - negative(&duplicated).gamma_balance.tint).abs()
            < 1e-11
    );
    assert!((original.baseline.wb.warmth - duplicated.baseline.wb.warmth).abs() < 1e-11);
    assert!((original.baseline.wb.tint - duplicated.baseline.wb.tint).abs() < 1e-11);
    assert!(duplicated.frames.iter().all(|s| s.balance_samples == 512));
}

#[test]
fn shared_wb_neutralizes_the_roll_mean_without_fitting_channel_curves_to_gray() {
    let film = vec![BASE; 256];
    let source = picture(1001, 0.05, 0.8);
    let matrix = DMat3::from_diagonal(DVec3::new(1.3, 0.8, 1.1));
    let p = proposal(
        &[FrameSamples {
            camera_to_ap1: matrix,
            film: &film,
            picture: &source,
        }],
        default_current(),
    );
    let inv = Inversion::new(negative(&p)).unwrap();
    let positives: Vec<_> = source
        .iter()
        .map(|&v| wb_matrix(p.baseline.wb).unwrap() * matrix * inv.apply(v).unwrap().rgb)
        .collect();
    let m = antitone::sampling::mean(&positives).unwrap();
    assert!((m / m.y - DVec3::ONE).abs().max_element() < 1e-8);
    assert!(negative(&p).gamma_balance.warmth.abs() + negative(&p).gamma_balance.tint.abs() < 1e-6);
    assert!(p.baseline.wb.warmth.abs() + p.baseline.wb.tint.abs() > 0.01);
}

#[test]
fn out_of_range_shared_wb_is_rejected_not_clamped_or_replaced_by_identity() {
    let film = vec![BASE; 256];
    let source = picture(512, 0.05, 0.8);
    let cast = wb_matrix(Balance {
        warmth: 0.8,
        tint: 0.,
    })
    .unwrap()
    .inverse();
    assert!(matches!(
        estimate(
            &[FrameSamples {
                camera_to_ap1: cast * cast,
                film: &film,
                picture: &source,
            }],
            default_current(),
            || false
        ),
        Err(Error::UnusableSample(
            "WB correction is outside the control range"
        ))
    ));
}

#[test]
fn isolated_hdr_sample_does_not_move_median_exposure_or_clip_working_pixels() {
    let film = vec![BASE; 256];
    let mut source = vec![BASE * 0.3; 8192];
    let fit = |pixels: &[DVec3]| {
        proposal(
            &[FrameSamples {
                camera_to_ap1: DMat3::IDENTITY,
                film: &film,
                picture: pixels,
            }],
            default_current(),
        )
    };
    let before = fit(&source);
    // One sample cannot move the dense-tail quantile used to seed the fit.
    source[0] = BASE * 0.0001;
    let after = fit(&source);
    assert_eq!(before.negative, after.negative);
    assert!((after.baseline.exposure - before.baseline.exposure).abs() < 1e-14);
    assert!((after.photos[0].exposure - before.photos[0].exposure).abs() < 1e-14);
    let pipeline = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(after.photos[0]),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            after.negative,
            after.baseline,
            layers,
            DMat3::IDENTITY,
        )
    })
    .unwrap();
    let y: Vec<_> = source
        .iter()
        .map(|&p| (AP1_TO_XYZ * pipeline.apply(p, [0, 0]).unwrap().rgb).y)
        .collect();
    assert!(
        y[0] > 65536. * after.baseline.exposure.exp2(),
        "y0={} y1={} cal={:?}",
        y[0],
        y[1],
        calibration(&after)
    );
    let uncapped_mean = y.iter().sum::<f64>() / y.len() as f64;
    assert!(
        uncapped_mean > 16. * y[1],
        "the outlier must materially bias an arithmetic mean"
    );
    assert_eq!(after.frames[0].exposure_samples, source.len());
}

#[test]
fn invalid_inputs_and_unusable_frames_do_not_produce_partial_proposals() {
    let film = vec![BASE; 256];
    let source = picture(512, 0.05, 0.8);
    let frame = FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        film: &film,
        picture: &source,
    };
    assert!(estimate(&[], default_current(), || false).is_err());
    assert!(
        estimate(
            &[FrameSamples {
                camera_to_ap1: DMat3::IDENTITY,
                picture: &[],
                ..frame
            }],
            default_current(),
            || false
        )
        .is_err()
    );
    assert!(
        estimate(
            &[FrameSamples {
                camera_to_ap1: DMat3::IDENTITY,
                film: &[],
                ..frame
            }],
            default_current(),
            || false
        )
        .is_err()
    );
    assert!(
        estimate(
            &[FrameSamples {
                camera_to_ap1: DMat3::ZERO,
                ..frame
            }],
            default_current(),
            || false
        )
        .is_err()
    );
    let too_many = vec![BASE; MAX_SAMPLES_PER_FRAME + 1];
    assert!(matches!(
        estimate(
            &[FrameSamples {
                camera_to_ap1: DMat3::IDENTITY,
                film: &too_many,
                ..frame
            }],
            default_current(),
            || false
        ),
        Err(Error::InvalidParameter(_))
    ));
    for value in [f64::NAN, 0.] {
        let bad = [DVec3::new(value, 0.1, 0.1)];
        assert!(
            estimate(
                &[FrameSamples {
                    camera_to_ap1: DMat3::IDENTITY,
                    picture: &bad,
                    ..frame
                }],
                default_current(),
                || false
            )
            .is_err()
        );
    }
    let at_base = vec![BASE; 512];
    assert!(
        estimate(
            &[
                frame,
                FrameSamples {
                    camera_to_ap1: DMat3::IDENTITY,
                    film: &[],
                    picture: &at_base
                }
            ],
            default_current(),
            || false
        )
        .is_err()
    );
}

#[test]
fn cooperative_cancellation_at_start_during_fitting_and_before_completion_changes_nothing() {
    let film = vec![BASE; 256];
    let source = picture(512, 0.05, 0.8);
    let original = source.clone();
    let frames = [FrameSamples {
        camera_to_ap1: DMat3::IDENTITY,
        film: &film,
        picture: &source,
    }];
    let current = NegativeInput {
        calibration: Calibration { dmin: BASE },
        response: Response::film(),
        gamma: DEFAULT_GAMMA,
        gamma_balance: Balance {
            warmth: 0.1,
            tint: -0.05,
        },
    };
    let mut checkpoints = 0;
    assert!(
        estimate(&frames, current, || {
            checkpoints += 1;
            false
        })
        .unwrap()
        .is_some()
    );
    for stop in [
        1,
        2,
        3,
        checkpoints / 8,
        checkpoints / 2,
        checkpoints - 1,
        checkpoints,
    ] {
        let mut calls = 0;
        let result = estimate(&frames, current, || {
            calls += 1;
            calls >= stop
        })
        .unwrap();
        assert!(result.is_none(), "checkpoint {stop}");
    }
    assert_eq!(source, original);
    assert_eq!(film, vec![BASE; 256]);
}
