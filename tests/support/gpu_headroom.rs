use super::*;
use antitone::photographic::camera::ProcessingSource;
use antitone::photographic::parameters::ProcessingParameters;
use antitone::{
    flat_field::FlatField,
    photographic::camera::SourceGeometry,
    photographic::stages::flat_field::GpuFlatField,
    processing::{DEFAULT_GAMMA, FilmBaseline, InputSettings, Response},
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
        let inspected = process(
            &device,
            &queue,
            &kernel,
            &source,
            pixels.len(),
            ProcessingParameters::source(),
            None,
        );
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
            let calibration = Calibration {
                dmin: DVec3::splat(0.7),
            };
            for response in [
                Response {
                    toe: 1.,
                    shoulder: 0.,
                },
                Response {
                    toe: 2.5,
                    shoulder: 0.02,
                },
            ] {
                let input = InputSettings::Film {
                    interpretation: antitone::processing::FilmInterpretation::Negative {
                        dmin: Some(calibration.dmin),
                        response,
                        gamma: DEFAULT_GAMMA,
                        gamma_balance: Default::default(),
                    },
                    noise_reduction: Default::default(),
                    flat_field: None,
                    baseline: Default::default(),
                    scan_orientation: Default::default(),
                };
                let roll = FilmBaseline::default();
                let photo = AdjustmentLayerSettings::default();
                let parameters =
                    ProcessingParameters::interpret(&input, roll, DMat3::IDENTITY).unwrap();
                let grade = antitone::photographic::test_inputs::AuthoredPhotograph::new(
                    &device.limits(),
                    &input,
                    roll,
                    antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
                        antitone::adjustment_layers::AdjustmentLayer::global(photo),
                    ])
                    .unwrap(),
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
                    parameters,
                    Some(&grade),
                );
                let scalar = antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
                    antitone::adjustment_layers::AdjustmentLayer::global(photo),
                ])
                .and_then(|layers| {
                    antitone::adjustment_layers::AdjustmentLayerPipeline::new(
                        input,
                        roll,
                        layers,
                        DMat3::IDENTITY,
                    )
                })
                .unwrap();
                for (input, output) in pixels.iter().zip(output) {
                    let expected = scalar
                        .apply(
                            DVec3::new(input[0] as f64, input[1] as f64, input[2] as f64) / 65535.
                                * gain,
                            [0, 0],
                        )
                        .unwrap();
                    for c in 0..3 {
                        assert!(
                            (output[c] as f64 - expected.rgb[c]).abs()
                                <= 2e-6 * expected.rgb.abs().max_element().max(1.),
                            "flat={flat} response={response:?} {output:?} expected={:?}",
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
