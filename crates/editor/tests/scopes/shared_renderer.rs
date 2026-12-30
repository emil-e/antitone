use super::*;
use antitone::grade::GradeSettings;
use antitone::photographic::parameters::ProcessingParameters;
use antitone::{
    color::Balance,
    photographic::camera::SourceGeometry,
    photographic::stages::flat_field::GpuFlatField,
    processing::{Calibration, FilmBaseline},
};
use antitone_editor::paint::ImagePaint;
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
                })
                .validate()
                .unwrap();
                let parameters = calculation::photograph_with_field(
                    &device.limits(),
                    calibration,
                    FilmBaseline::default(),
                    antitone::grade::GradingSnapshot::new(vec![]).unwrap(),
                    DMat3::IDENTITY,
                    [12, 7, 8, 4].into(),
                    Some(Arc::new(GpuFlatField::new(&device, field.clone()).unwrap())),
                )
                .unwrap();
                let pixels: Vec<_> = (0..32u16)
                    .map(|i| [2000 + i * 900, 3000 + i * 700, 4000 + i * 1100, 0])
                    .collect();
                let camera = |pixels: &[[u16; 4]]| {
                    Arc::new(
                        CameraCalculation::new_shared(
                            renderer.evaluation().clone(),
                            renderer.looks().clone(),
                            renderer.drt(target),
                            [8, 4],
                            pixels,
                            DMat3::IDENTITY,
                            Some(SourceGeometry::new([12, 7, 8, 4], [8, 4]).unwrap()),
                        )
                        .unwrap(),
                    )
                };
                let image = camera(&pixels);
                let frame = full_frame([8, 4]);
                let settings = Settings {
                    target,
                    plot: Plot::Vector,
                    ..Default::default()
                };
                let gpu = Arc::new(GpuScopes::new(&device).await.unwrap());
                let paint = async |image: &Arc<CameraCalculation>| {
                    let root = parameters(image).unwrap();
                    let viewer = async || {
                        let rendered = image
                            .request_calculation(&queue, parameters(image).unwrap())
                            .await
                            .unwrap();
                        let draw = ImagePaint::finished_texture(
                            &presentation,
                            &rendered,
                            [0.25, 0., 0.5, 1.],
                        )
                        .unwrap();
                        (rendered, draw)
                    };
                    let scope = || scope_paint(&gpu, image, &queue, root.clone(), frame, settings);
                    assert!(image.latest_texture().is_none());
                    let (rendered, draw, scope) = if viewer_first {
                        let (rendered, draw) = viewer().await;
                        (rendered, draw, scope().await)
                    } else {
                        let scope = scope().await;
                        let submitted = image.texture_for(&root).unwrap();
                        let (rendered, draw) = viewer().await;
                        assert!(Arc::ptr_eq(&rendered, &submitted));
                        (rendered, draw, scope)
                    };
                    assert!(Arc::ptr_eq(&rendered, &image.texture_for(&root).unwrap()));

                    let mut encoder = device.create_command_encoder(&Default::default());
                    scope.prepare_frame(&device, &mut encoder);
                    let pixels = paint_pixels(&device, &queue, encoder, |pass| {
                        calculation::paint_callback(&draw, pass, [256, 256]);
                    });
                    assert_eq!(
                        gpu.status_calculation(image, &root, frame, settings),
                        Some(Ok(()))
                    );
                    (rendered, scope, pixels)
                };
                let (rendered, scope, initial_pixels) = paint(&image).await;
                assert_eq!(
                    read(&device, &queue, &gpu.totals)[0],
                    32,
                    "viewer crop must not narrow scope coverage"
                );
                let bins = read(&device, &queue, &gpu.bins);

                // Background requests share the evaluator, not the viewer's output.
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
                .unwrap();
                let tile_parameters = antitone::grade::GradingSnapshot::new(vec![
                    antitone::adjustment_layers::AdjustmentLayer::global(GradeSettings {
                        wb: Balance {
                            warmth: 0.2,
                            tint: -0.1,
                        },
                        exposure: -1.,
                        ..GradeSettings::default()
                    }),
                ])
                .and_then(|snapshot| {
                    calculation::photograph(
                        &device.limits(),
                        calibration,
                        FilmBaseline::default(),
                        snapshot,
                        DMat3::from_diagonal(DVec3::new(1.2, 0.7, 1.1)),
                        [0, 0, 32, 1].into(),
                    )
                })
                .unwrap();
                let inspection = calculation::inspection(ProcessingParameters::source());
                let thumbnail_root = inspection(&thumbnail).unwrap();
                let thumbnail_texture = thumbnail
                    .request_calculation(&queue, thumbnail_root.clone())
                    .await
                    .unwrap();
                assert_eq!(thumbnail_texture.size(), [4, 2]);
                let tile_texture = tile
                    .request_calculation(&queue, tile_parameters(&tile).unwrap())
                    .await
                    .unwrap();
                assert!(!Arc::ptr_eq(&tile_texture, &rendered));
                let root = parameters(&image).unwrap();
                let mut encoder = device.create_command_encoder(&Default::default());
                scope.prepare_frame(&device, &mut encoder);
                assert!(Arc::ptr_eq(&rendered, &image.texture_for(&root).unwrap()));
                queue.submit([encoder.finish()]);
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                assert_eq!(gpu.reduction_count(), 1);
                assert_eq!(
                    gpu.status_calculation(&image, &root, frame, settings),
                    Some(Ok(()))
                );
                assert_eq!(read(&device, &queue, &gpu.bins), bins);
                assert!(
                    gpu.status_calculation(&thumbnail, &thumbnail_root, frame, settings)
                        .is_none(),
                    "renderer identity must not substitute for image identity"
                );

                let replacement = camera(&[[8000, 16000, 24000, 0]; 32]);
                assert_eq!(
                    gpu.status_calculation(&image, &root, frame, settings),
                    Some(Ok(())),
                    "replacement samples leave the old image and its result valid"
                );
                assert!(
                    gpu.status_calculation(&replacement, &root, frame, settings)
                        .is_none(),
                    "a new camera must not inherit another's result even for the same definition"
                );
                let replacement_root = parameters(&replacement).unwrap();
                assert!(
                    gpu.status_calculation(&replacement, &replacement_root, frame, settings)
                        .is_none()
                );
                let (updated, _, replacement_pixels) = paint(&replacement).await;
                assert!(!Arc::ptr_eq(&rendered, &updated));
                assert!(
                    initial_pixels != replacement_pixels,
                    "replacement samples must change the viewer"
                );
                assert_eq!(gpu.reduction_count(), 2);
                assert_ne!(read(&device, &queue, &gpu.bins), bins);
            }
        }
    });
}
