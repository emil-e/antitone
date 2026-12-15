use super::*;
use crate::{
    color::Balance,
    processing::{Calibration, Inversion, Response},
};
use glam::DMat3;

fn negative() -> NegativeInput {
    NegativeInput {
        calibration: Calibration {
            dmin: DVec3::new(0.14, 0.098, 0.094),
        },
        gamma: 0.6,
        gamma_balance: Balance::default(),
        response: Response::film(),
    }
}

#[test]
fn response_batches_keep_sample_order_signed_hdr_values_and_reuse_parameterized_programs() {
    let (device, queue, _renderer) = crate::photographic::test_support::render_context();
    let context = evaluation::Context::new(&device, evaluation::CachePolicy { generated_bytes: 0 });
    let mut model = ResponseModel::new(&context, &queue);
    let negative = negative();
    let kinds = [
        negative.calibration.dmin * 1.1,
        DVec3::splat(1.05 / 65535.),
        DVec3::new(0.04, 0.03, 0.05),
        DVec3::new(0.018, 0.006, 0.003),
        DVec3::splat(2.),
    ];
    let points: Vec<_> = (0..70_003)
        .map(|index| kinds[index % kinds.len()].as_vec3().as_dvec3())
        .collect();
    let scalar = Inversion::new(negative).unwrap();
    let mut count = 0;
    let mut signed = false;
    let mut hdr = false;
    let mut first = Vec::new();
    assert!(
        model
            .read(negative, &points, &mut || false, &mut |index, actual| {
                assert_eq!(index, count);
                let expected = scalar.apply(points[index]).unwrap().rgb;
                assert!(
                    (actual - expected).abs().max_element()
                        < 2e-5 * expected.abs().max_element().max(1.),
                    "{index}: {actual:?} != {expected:?}"
                );
                signed |= expected.min_element() < 0.;
                hdr |= expected.max_element() > 1.;
                if index < 3 {
                    first.push(actual);
                }
                count += 1;
                Ok(())
            })
            .unwrap()
    );
    assert_eq!(count, points.len());
    assert!(
        signed && hdr,
        "the response fixture must exercise both continuations"
    );
    let programs = context.compiled_program_count();
    let changed = NegativeInput {
        gamma_balance: Balance {
            warmth: 0.1,
            tint: -0.05,
        },
        ..negative
    };
    let mut read = |candidate, points: &[DVec3]| {
        let mut values = Vec::new();
        assert!(
            model
                .read(candidate, points, &mut || false, &mut |index, actual| {
                    assert_eq!(index, values.len());
                    values.push(actual);
                    Ok(())
                })
                .unwrap()
        );
        assert_eq!(
            values.len(),
            points.len(),
            "every requested response must be delivered"
        );
        values
    };
    let changed_response = read(changed, &points[..3]);
    let difference = changed_response
        .iter()
        .zip(&first)
        .map(|(a, b)| (*a - *b).abs().max_element())
        .fold(0_f64, f64::max);
    assert!(
        difference > 0.01,
        "the fixture must distinguish candidate parameters"
    );
    assert_eq!(context.compiled_program_count(), programs);
    assert_eq!(read(negative, &points[..3]), first);
    assert_eq!(context.compiled_program_count(), programs);
    let reordered = [points[4], points[2], points[0]];
    let expected = Inversion::new(changed).unwrap();
    for (actual, point) in read(changed, &reordered).into_iter().zip(reordered) {
        let expected = expected.apply(point).unwrap().rgb;
        assert!(
            (actual - expected).abs().max_element() < 2e-5 * expected.abs().max_element().max(1.)
        );
    }
}

#[test]
fn roll_estimation_keeps_corrected_camera_headroom_and_statistical_inputs() {
    use crate::roll_analysis::estimate_anchors;
    let (device, queue, _renderer) = crate::photographic::test_support::render_context();
    let context = evaluation::Context::new(&device, evaluation::CachePolicy::default());
    let matrix = DMat3::from_diagonal(DVec3::new(1.3, 0.8, 1.1));
    for matrices in [[matrix; 2], [matrix, matrix * 2.]] {
        // A legal continuous source can exceed its development ceiling after residual correction.
        let base = DVec3::new(0.8, 0.4, 0.2) * 512.;
        assert!(base.max_element() > crate::source::MAX_SOURCE_GAIN);
        assert!((base * 0.5).max_element() <= crate::source::MAX_SOURCE_GAIN);

        let pictures: Vec<Vec<_>> = [(301, 0.05, 0.8), (401, 0.07, 0.7)]
            .into_iter()
            .map(|(count, low, high)| {
                (0..count)
                    .map(|index| {
                        let transmission = low + (high - low) * index as f64 / (count - 1) as f64;
                        let channels = DVec3::new(
                            transmission.powf(1.05),
                            transmission.powf(0.97),
                            transmission,
                        );

                        (base * channels).as_vec3().as_dvec3()
                    })
                    .collect()
            })
            .collect();
        let frames: Vec<_> = pictures
            .iter()
            .enumerate()
            .map(|(index, picture)| FrameSamples {
                camera_to_ap1: matrices[index],
                picture,
            })
            .collect();
        let current = NegativeInput {
            calibration: Calibration { dmin: base },
            gamma: 0.6,
            response: Response::film(),
            gamma_balance: Balance {
                warmth: 0.3,
                tint: -0.2,
            },
        };
        let fitted = estimate_anchors(&frames, current.into(), base, &mut || false)
            .unwrap()
            .unwrap();
        assert_eq!(fitted.calibration.dmin, base);
        let mut model = ResponseModel::new(&context, &queue);
        let mut actual = model
            .prepare_baseline(&frames, fitted, None, &mut || false)
            .unwrap()
            .unwrap();
        assert!(
            model
                .meter_baseline(&mut actual, &frames, &mut || false)
                .unwrap()
        );
        for (frame, picture) in actual.frames.iter().zip(&pictures) {
            assert_eq!(frame.balance_samples, picture.len());
            assert_eq!(frame.exposure_samples, picture.len());
        }
        let reference = Inversion::new(fitted).unwrap();

        let mut frame_medians = Vec::new();
        for (picture, matrix) in pictures.iter().zip(matrices) {
            let luminance = (crate::color::AP1_TO_XYZ
                * crate::color::wb_matrix(actual.baseline.wb).unwrap()
                * matrix)
                .row(1);
            let mut values: Vec<_> = picture
                .iter()
                .map(|&camera| {
                    let positive = reference.apply(camera).unwrap().rgb;
                    assert!(
                        positive.min_element() > 0.,
                        "fixture samples must be exposure-eligible"
                    );
                    let y = luminance.dot(positive);
                    assert!(y > 0.);
                    y
                })
                .collect();
            assert_eq!(values.len(), picture.len());
            assert_eq!(
                values.len() % 2,
                1,
                "fixture medians have a single middle sample"
            );
            values.sort_by(f64::total_cmp);
            frame_medians.push(values[values.len() / 2]);
        }
        // Two differently sized frames have equal influence on the linear roll key.
        let key = (frame_medians[0] + frame_medians[1]) * 0.5;
        assert!((key * actual.baseline.exposure.exp2() - 0.18).abs() < 2e-5);
        assert_eq!(
            actual.photos,
            vec![crate::adjustment_layers::AdjustmentLayerSettings::default(); frames.len()]
        );
    }
}

#[test]
fn response_batches_stop_before_acquisition_or_during_delivery_and_can_be_reused() {
    let (device, queue, _renderer) = crate::photographic::test_support::render_context();
    let context = evaluation::Context::new(&device, evaluation::CachePolicy::default());
    let mut model = ResponseModel::new(&context, &queue);
    let points = vec![DVec3::splat(0.03); 10];
    assert!(
        !model
            .read(negative(), &points, &mut || true, &mut |_, _| panic!(
                "cancelled batch"
            ))
            .unwrap()
    );
    assert_eq!(context.compiled_program_count(), 0);
    let stopped = Cell::new(false);
    let mut delivered = 0;
    assert!(
        !model
            .read(negative(), &points, &mut || stopped.get(), &mut |_, _| {
                delivered += 1;
                stopped.set(true);
                Ok(())
            })
            .unwrap()
    );
    assert_eq!(delivered, 1);
    delivered = 0;
    assert!(
        model
            .read(negative(), &points, &mut || false, &mut |_, _| {
                delivered += 1;
                Ok(())
            })
            .unwrap()
    );
    assert_eq!(delivered, 10);
}
