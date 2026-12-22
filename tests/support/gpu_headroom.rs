use super::*;
use antitone::photographic::camera::ProcessingSource;
use antitone::{
    flat_field::FlatField,
    photographic::camera::SourceGeometry,
    photographic::stages::flat_field::GpuFlatField,
    processing::{Characteristic, FilmBaseline, InputPipeline, NegativeInput},
    source::MAX_CAMERA_SOURCE_CODE,
};
use std::sync::Arc;

#[test]
fn headroom_survives_gpu_inspection_inversion_and_residual_gains_without_lut_indexing() {
    pollster::block_on(async {
        let (device, queue, kernel) = context().await;
        let pixels = [
            [65535., 65536., 131070., 0.],
            [65536., 100000.25, 70000.5, 0.],
            [MAX_CAMERA_SOURCE_CODE, 1_000_000., 123456., 0.],
        ];
        let source = ProcessingSource::new_continuous(
            &device,
            &pixels,
            DMat3::IDENTITY,
            Some(SourceGeometry::new([0, 0, 3, 1], [3, 1]).unwrap()),
        )
        .unwrap();
        let inspected = process(&device, &queue, &kernel, &source, pixels.len(), None);
        for (input, output) in pixels.iter().zip(inspected) {
            for c in 0..3 {
                assert_eq!(output[c], (input[c] as f64 / 65535.) as f32);
            }
        }
        for flat in [false, true] {
            let gain = if flat {
                DVec3::new(1.2, 1.5, 2.)
            } else {
                DVec3::ONE
            };
            let field = if flat {
                Some(Arc::new(
                    GpuFlatField::new(
                        &device,
                        Arc::new(
                            FlatField::from_nodes([0, 0, 3, 1], [2, 2], vec![gain; 4]).unwrap(),
                        ),
                    )
                    .unwrap(),
                ))
            } else {
                None
            };
            // Above-one camera light must remain distinguishable after
            // correction. A unit-capped source would invert the last pixel.
            let calibration = Calibration {
                dmin: DVec3::splat(1.75),
            };
            for characteristic in [
                Characteristic {
                    toe: 1.,
                    ..Characteristic::colour()
                },
                Characteristic {
                    shoulder: 0.02,
                    ..Characteristic::colour()
                },
            ] {
                let input = NegativeInput {
                    calibration,
                    characteristic,
                    kind: Default::default(),
                };
                let grade = antitone::photographic::test_inputs::AuthoredPhotograph::new(
                    &device.limits(),
                    input,
                    FilmBaseline::default(),
                    antitone::grade::GradingSnapshot::new(vec![]).unwrap(),
                    DMat3::IDENTITY,
                    [0, 0, 3, 1].into(),
                )
                .unwrap()
                .with_flat_field(field.clone());
                let output = process(
                    &device,
                    &queue,
                    &kernel,
                    &source,
                    pixels.len(),
                    Some(&grade),
                );
                assert!(output[0][..3].iter().any(|v| *v > 0.));
                assert_eq!(output[2], [0.; 4]);
                let scalar = InputPipeline::new(input, DMat3::IDENTITY).unwrap();
                for (input, output) in pixels.iter().zip(output) {
                    let expected = scalar
                        .apply(
                            DVec3::new(input[0] as f64, input[1] as f64, input[2] as f64) / 65535.
                                * gain,
                        )
                        .unwrap();
                    for c in 0..3 {
                        assert!(
                            (output[c] as f64 - expected.rgb[c]).abs()
                                <= 2e-6 * expected.rgb.abs().max_element().max(1.),
                            "flat={flat} characteristic={characteristic:?} {output:?} expected={:?}",
                            expected.rgb
                        );
                    }
                    assert_eq!(output[3], 0.);
                }
            }
        }
        for invalid in [MAX_CAMERA_SOURCE_CODE + 1., f32::INFINITY, f32::NAN, -1.] {
            let mut bad = pixels;
            bad[0][0] = invalid;
            assert!(
                ProcessingSource::new_continuous(&device, &bad, DMat3::IDENTITY, None).is_err()
            );
        }
    });
}
