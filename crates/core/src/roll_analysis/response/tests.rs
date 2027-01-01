use super::*;
use crate::{
    color::{AP1_TO_XYZ, Balance, wb_matrix},
    photographic::graph::camera_response,
    processing::{Calibration, InputPipeline, NegativeInput},
    roll_analysis::fit::{BalanceSource, BaselineEvidence, BaselineFrame, FrameDomain},
};
use glam::DMat3;

fn negative() -> NegativeInput {
    NegativeInput::from(Calibration {
        dmin: DVec3::new(0.14, 0.098, 0.094),
    })
}

#[test]
fn response_batches_keep_frame_and_site_order_hdr_values_and_reuse_parameterized_programs() {
    let (device, queue, _renderer) = crate::photographic::test_support::render_context();
    let context = evaluation::Context::new(&device, evaluation::CachePolicy { generated_bytes: 0 });
    let model = ResponseModel::new(&context, &queue);
    let negative = negative();
    let kinds = [
        negative.calibration.dmin * 1.1,
        DVec3::splat(1.05 / 65535.),
        DVec3::new(0.04, 0.03, 0.05),
        DVec3::new(0.018, 0.006, 0.003),
        DVec3::splat(2.),
        DVec3::ZERO,
        DVec3::new(-0.002, 0.008, 0.04),
    ];
    let points: Vec<_> = (0..70_003)
        .map(|index| kinds[index % kinds.len()].as_vec3().as_dvec3())
        .collect();
    let read = |candidate, points: &[DVec3]| {
        let frames: Vec<_> = points
            .chunks(MAX_SAMPLES_PER_FRAME)
            .chain(std::iter::once(&[][..]))
            .map(|picture| FrameSamples {
                scan_basis: DMat3::IDENTITY.into(),
                picture,
            })
            .collect();
        let values = model
            .measure(&frames, &|| false, |camera, matrix| {
                camera_response::positive(camera, candidate, matrix)
            })
            .unwrap()
            .unwrap();
        assert_eq!(values.len(), frames.len());
        let reference = InputPipeline::new(candidate, DMat3::IDENTITY).unwrap();
        for (frame, measured) in frames.iter().zip(&values) {
            assert_eq!(frame.picture.len(), measured.len());
            for (&point, &actual) in frame.picture.iter().zip(measured) {
                let expected = reference.apply(point).unwrap().rgb;
                assert!(
                    (actual - expected).abs().max_element()
                        < 2e-5 * expected.abs().max_element().max(1.),
                    "{point:?}: {actual:?} != {expected:?}"
                );
            }
        }
        values.into_iter().flatten().collect::<Vec<_>>()
    };
    let initial = read(negative, &points);
    assert_eq!(initial[0], DVec3::ZERO);
    assert!(initial[1].min_element() > 1.);
    assert!(initial[5].min_element() > 1.);
    let programs = context.compiled_program_count();
    let mut changed = negative;
    changed.set_gamma_balance(Balance {
        warmth: 0.1,
        tint: -0.05,
    });
    let changed_response = read(changed, &points[..4]);
    assert!(
        changed_response
            .iter()
            .zip(&initial)
            .any(|(a, b)| (*a - *b).abs().max_element() > 0.01)
    );
    assert_eq!(context.compiled_program_count(), programs);
    assert_eq!(read(negative, &points[..3]), initial[..3]);
    assert_eq!(context.compiled_program_count(), programs);
    read(changed, &[points[4], points[2], points[0]]);
}

#[test]
fn mixed_camera_mappings_supply_each_photos_colour_vote_and_exposure_with_corrected_headroom() {
    let (device, queue, _renderer) = crate::photographic::test_support::render_context();
    let context = evaluation::Context::new(&device, evaluation::CachePolicy::default());
    let matrices = [
        DMat3::IDENTITY,
        DMat3::from_cols(
            DVec3::new(1.25, -0.15, 0.),
            DVec3::new(-0.25, 1.2, -0.12),
            DVec3::new(0., -0.05, 1.12),
        ),
    ];
    // A legal continuous source can exceed its development ceiling after residual correction.
    let base = DVec3::new(0.8, 0.4, 0.2) * 512.;
    assert!(base.max_element() > crate::capture::MAX_SOURCE_GAIN);
    assert!((base * 0.5).max_element() <= crate::capture::MAX_SOURCE_GAIN);
    let frames: Vec<_> = [(301, 0.05, 0.8), (401, 0.07, 0.7)]
        .into_iter()
        .zip(matrices)
        .map(|((count, low, high), scan_basis)| {
            let picture = (0..count)
                .map(|index| {
                    let transmission = low + (high - low) * index as f64 / (count - 1) as f64;
                    let channels = DVec3::new(
                        transmission.powf(1.05),
                        transmission.powf(0.97),
                        transmission,
                    );
                    (base * channels).as_vec3().as_dvec3()
                })
                .collect();
            BaselineFrame {
                domain: FrameDomain {
                    area: [0, 0, 64, 64].into(),
                    scan_basis: scan_basis.into(),
                    source_gain: crate::capture::MAX_SOURCE_GAIN,
                },
                picture,
                photo_balance: None,
            }
        })
        .collect();
    let negative = NegativeInput::from(Calibration { dmin: base });
    let positives: Vec<Vec<_>> = frames
        .iter()
        .map(|frame| {
            let pipe = InputPipeline::new(negative, frame.domain.scan_basis).unwrap();
            frame
                .picture
                .iter()
                .map(|&scan| pipe.apply(scan).unwrap().rgb)
                .collect()
        })
        .collect();
    let evidence = BaselineEvidence::new(context, queue, None, frames);
    let (actual, source) = evidence
        .estimate(
            crate::roll_analysis::FittedInversion::unconstrained(negative),
            || false,
        )
        .unwrap()
        .unwrap();
    assert_eq!(source, BalanceSource::NoPhotoVotes);
    let mut medians = Vec::new();
    let mut mean_chroma = glam::DVec2::ZERO;
    let cones = crate::color::ap1_to_cones();
    let white = (cones * DVec3::ONE).ln();
    for (frame, picture) in actual.frames.iter().zip(&positives) {
        assert_eq!(frame.balance_samples, picture.len());
        assert_eq!(frame.exposure_samples, picture.len());
        let mut values = Vec::new();
        let mut chroma = glam::DVec2::ZERO;
        for &positive in picture {
            let y = (AP1_TO_XYZ * wb_matrix(actual.baseline.wb).unwrap() * positive).y;
            assert!(y > 0.);
            values.push(y);
            chroma += crate::color::opponent_coordinates((cones * positive).ln() - white);
        }
        values.sort_by(f64::total_cmp);
        medians.push(values[values.len() / 2]);
        mean_chroma += chroma / picture.len() as f64;
    }
    // With two frames the two votes have equal weight regardless of sample count.
    let wb = glam::DVec2::new(actual.baseline.wb.warmth, actual.baseline.wb.tint);
    assert!((wb + 0.5 * mean_chroma).abs().max_element() < 2e-5);
    let key = (medians[0] + medians[1]) * 0.5;
    assert!((key * actual.baseline.exposure.exp2() - 0.18).abs() < 2e-5);
    assert_eq!(
        actual.photos,
        vec![crate::grade::GradeSettings::default(); 2]
    );
}

#[test]
fn response_batches_stop_before_acquisition_or_during_delivery_and_can_be_reused() {
    let (device, queue, _renderer) = crate::photographic::test_support::render_context();
    let context = evaluation::Context::new(&device, evaluation::CachePolicy::default());
    let model = ResponseModel::new(&context, &queue);
    let points = vec![DVec3::splat(0.03); 512];
    let read = |picture: &[DVec3], stop: &dyn Fn() -> bool| {
        let frame = FrameSamples {
            scan_basis: DMat3::IDENTITY.into(),
            picture,
        };
        model.measure(&[frame], &stop, |camera, matrix| {
            camera_response::positive(camera, negative(), matrix)
        })
    };
    assert!(read(&points, &|| true).unwrap().is_none());
    assert_eq!(context.compiled_program_count(), 0);
    let checks = Cell::new(0);
    assert!(
        read(&points, &|| {
            checks.set(checks.get() + 1);
            checks.get() >= 256
        })
        .unwrap()
        .is_none()
    );
    assert_eq!(
        read(&points, &|| false).unwrap().unwrap()[0].len(),
        points.len()
    );
    let oversize = vec![DVec3::ONE; MAX_SAMPLES_PER_FRAME + 1];
    assert!(read(&oversize, &|| false).is_err());
    let invalid = [DVec3::new(0.05, f64::NAN, 0.05)];
    assert!(read(&invalid, &|| false).is_err());
}
