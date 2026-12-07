use super::*;
use antitone::adjustment_layers::AdjustmentLayerSettings;
use antitone::photographic::parameters::ProcessingParameters;
use antitone::{
    color::Balance,
    photographic::camera::SourceGeometry,
    photographic::stages::flat_field::GpuFlatField,
    processing::{Calibration, RollSettings},
};
use glam::DVec3;

#[test]
fn shared_renderer_keeps_scope_viewer_and_background_image_state_independent() {
    pollster::block_on(async {
        let (device, queue) = device().await;
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        let presentation = antitone::rendering::preview::Presentation::new(&device)
            .await
            .unwrap();
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            for viewer_first in [false, true] {
                let field = Arc::new(
                    antitone::flat_field::FlatField::from_nodes(
                        [12, 7, 8, 4],
                        [2, 2],
                        vec![DVec3::new(1.1, 0.9, 1.2); 4],
                    )
                    .unwrap(),
                );
                let calibration = (Calibration {
                    dmin: DVec3::new(0.8, 0.7, 0.9),
                    dmax: DVec3::new(0.003, 0.002, 0.001),
                })
                .validate()
                .unwrap();
                let parameters = calculation::photograph_with_field(
                    &device.limits(),
                    calibration,
                    RollSettings::default(),
                    antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![]).unwrap(),
                    DMat3::IDENTITY,
                    [12, 7, 8, 4].into(),
                    Some(Arc::new(GpuFlatField::new(&device, field.clone()).unwrap())),
                )
                .unwrap();
                let pixels: Vec<_> = (0..32u16)
                    .map(|i| [2000 + i * 900, 3000 + i * 700, 4000 + i * 1100, 0])
                    .collect();
                let image = CameraCalculation::new_shared(
                    renderer.evaluation().clone(),
                    renderer.looks().clone(),
                    renderer.drt(target),
                    [8, 4],
                    &pixels,
                    DMat3::IDENTITY,
                    Some(SourceGeometry::new([12, 7, 8, 4], [8, 4]).unwrap()),
                )
                .await
                .unwrap();
                let image = Arc::new(image);
                let frame = full_frame([8, 4]);
                let settings = Settings {
                    target,
                    plot: Plot::Vector,
                    ..Default::default()
                };
                let gpu = Arc::new(GpuScopes::new(&device).await.unwrap());
                let scope = calculation::scope_paint(
                    gpu.clone(),
                    image.clone(),
                    parameters.clone(),
                    frame,
                    settings,
                    egui::Context::default(),
                )
                .unwrap();
                let viewer = calculation::image_paint(
                    &presentation,
                    image.clone(),
                    parameters.clone(),
                    [0.25, 0., 0.5, 1.],
                )
                .unwrap();
                let mut encoder = device.create_command_encoder(&Default::default());
                if viewer_first {
                    viewer.prepare_frame(&device, &mut encoder);
                    assert!(
                        !image
                            .prepare_authored(&device, &mut encoder, &parameters)
                            .unwrap()
                    );
                    scope.prepare_frame(&device, &mut encoder);
                } else {
                    scope.prepare_frame(&device, &mut encoder);
                    assert!(
                        !image
                            .prepare_authored(&device, &mut encoder, &parameters)
                            .unwrap()
                    );
                    viewer.prepare_frame(&device, &mut encoder);
                }
                queue.submit([encoder.finish()]);
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                assert_eq!(
                    gpu.status_authored(&image, &parameters, frame, settings),
                    Some(Ok(()))
                );
                assert_eq!(
                    read(&device, &queue, &gpu.totals)[0],
                    32,
                    "viewer crop must not narrow scope coverage"
                );
                let bins = read(&device, &queue, &gpu.bins);

                // Different matrices, source storage and parameters still share only pipelines.
                let thumbnail = Arc::new(
                    CameraCalculation::new_shared(
                        renderer.evaluation().clone(),
                        renderer.looks().clone(),
                        renderer.drt(target),
                        [4, 2],
                        &[[42000, 12000, 6000, 0]; 8],
                        DMat3::from_diagonal(DVec3::new(0.8, 1.1, 0.9)),
                        None,
                    )
                    .await
                    .unwrap(),
                );
                let tile = CameraCalculation::new_shared(
                    renderer.evaluation().clone(),
                    renderer.looks().clone(),
                    renderer.drt(target),
                    [8, 4],
                    &[[17000, 24000, 31000, 0]; 32],
                    DMat3::from_diagonal(DVec3::new(1.2, 0.7, 1.1)),
                    None,
                )
                .await
                .unwrap();
                let tile_parameters =
                    antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
                        antitone::adjustment_layers::AdjustmentLayer::global(
                            AdjustmentLayerSettings {
                                wb: Balance {
                                    warmth: 0.2,
                                    tint: -0.1,
                                },
                                exposure: -1.,
                                ..AdjustmentLayerSettings::default()
                            },
                        ),
                    ])
                    .and_then(|snapshot| {
                        calculation::photograph(
                            &device.limits(),
                            calibration,
                            RollSettings::default(),
                            snapshot,
                            DMat3::from_diagonal(DVec3::new(1.2, 0.7, 1.1)),
                            [0, 0, 32, 1].into(),
                        )
                    })
                    .unwrap();
                let mut encoder = device.create_command_encoder(&Default::default());
                assert!(
                    thumbnail
                        .prepare_authored(
                            &device,
                            &mut encoder,
                            &calculation::inspection(ProcessingParameters::source())
                        )
                        .unwrap()
                );
                tile.encode_authored(&device, &mut encoder, &tile_parameters)
                    .unwrap();
                scope.prepare_frame(&device, &mut encoder);
                assert!(
                    !image
                        .prepare_authored(&device, &mut encoder, &parameters)
                        .unwrap()
                );
                queue.submit([encoder.finish()]);
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                assert_eq!(gpu.reduction_count(), 1);
                assert_eq!(
                    gpu.status_authored(&image, &parameters, frame, settings),
                    Some(Ok(()))
                );
                assert_eq!(read(&device, &queue, &gpu.bins), bins);
                assert!(
                    gpu.status_authored(&thumbnail, &parameters, frame, settings)
                        .is_none(),
                    "renderer identity must not substitute for image identity"
                );

                let original = image.clone();
                let image = Arc::new(
                    CameraCalculation::new_shared(
                        renderer.evaluation().clone(),
                        renderer.looks().clone(),
                        renderer.drt(target),
                        [8, 4],
                        &[[8000, 16000, 24000, 0]; 32],
                        DMat3::IDENTITY,
                        Some(SourceGeometry::new([12, 7, 8, 4], [8, 4]).unwrap()),
                    )
                    .await
                    .unwrap(),
                );
                assert!(
                    gpu.status_authored(&original, &parameters, frame, settings)
                        .is_some(),
                    "replacement samples leave the old image and its result valid"
                );
                assert!(
                    gpu.status_authored(&image, &parameters, frame, settings)
                        .is_none()
                );
                let scope = calculation::scope_paint(
                    gpu.clone(),
                    image.clone(),
                    parameters.clone(),
                    frame,
                    settings,
                    egui::Context::default(),
                )
                .unwrap();
                let viewer = calculation::image_paint(
                    &presentation,
                    image.clone(),
                    parameters.clone(),
                    [0.25, 0., 0.5, 1.],
                )
                .unwrap();
                let mut encoder = device.create_command_encoder(&Default::default());
                scope.prepare_frame(&device, &mut encoder);
                viewer.prepare_frame(&device, &mut encoder);
                assert!(
                    !image
                        .prepare_authored(&device, &mut encoder, &parameters)
                        .unwrap()
                );
                queue.submit([encoder.finish()]);
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                assert_eq!(gpu.reduction_count(), 2);
                assert_ne!(read(&device, &queue, &gpu.bins), bins);
            }
        }
    });
}
