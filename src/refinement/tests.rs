use super::*;
use crate::{
    adjustment_layers::AdjustmentLayerSettings,
    geometry::Composition,
    processing::{Calibration, RollSettings},
};
use glam::DVec3;
use std::path::PathBuf;

#[test]
#[ignore = "read-only local RAW/Metal corrected affine shared-renderer integration"]
fn corrected_affine_refinement_matches_scalar_coverage() {
    use crate::{
        crop::Crop,
        frame_raster::FrameRaster,
        geometry::{Flips, FramePoint, PhotoOrientation, QuarterTurns, RollOrientation},
        ocio::CpuRenderer,
        photographic::stages::flat_field::GpuFlatField,
    };
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let scan = DevelopedSource::open(&PathBuf::from("samples/DSC04416.ARW"), None).unwrap();
        let a = scan.area();
        let field = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                [a.x, a.y, a.width, a.height],
                [2, 2],
                vec![
                    DVec3::new(0.9, 1., 0.95),
                    DVec3::new(1.2, 1.1, 1.),
                    DVec3::new(1., 1.2, 0.9),
                    DVec3::new(1.3, 1.15, 1.1),
                ],
            )
            .unwrap(),
        );
        let scan_field = Some(field.clone());
        let gpu_field = Arc::new(GpuFlatField::new(&device, field).unwrap());
        let calibration = (Calibration {
            dmin: DVec3::new(0.28, 0.23, 0.25),
            dmax: DVec3::new(0.01, 0.005, 0.001),
        })
        .validate()
        .unwrap();
        let roll = RollSettings::default();
        let photo = AdjustmentLayerSettings::default();
        let pipeline = crate::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
            crate::adjustment_layers::AdjustmentLayer::global(photo),
        ])
        .and_then(|layers| {
            crate::adjustment_layers::AdjustmentLayerPipeline::new(
                calibration,
                roll,
                layers,
                scan.camera_to_ap1(),
            )
        })
        .unwrap();
        let parameters = crate::photographic::test_inputs::AuthoredPhotograph::new(
            &device.limits(),
            calibration,
            roll,
            crate::adjustment_layers::AdjustmentLayerSnapshot::new(vec![]).unwrap(),
            scan.camera_to_ap1(),
            scan.area(),
        )
        .unwrap();
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        let generation = AtomicU64::new(0);
        for angle in [-23.7_f64, 31.2] {
            let composition = Composition::with_crop(
                a,
                RollOrientation {
                    turns: QuarterTurns::One,
                    horizontal: true,
                    ..Default::default()
                },
                PhotoOrientation {
                    flips: Flips {
                        vertical: true,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                Some(Crop {
                    center: [1200.25, 1200.75],
                    size: [1100, 300],
                    angle: angle.to_radians(),
                }),
            )
            .unwrap();
            let frame = FrameRaster::new(
                composition,
                FramePoint([0., 0.]),
                FramePoint(composition.size().map(f64::from)),
                [13, 9],
            )
            .unwrap();
            let bounds = frame.bounds().unwrap();
            assert!(
                bounds.width > 1024 && bounds.height > 256,
                "must exercise tile seams"
            );
            let view = ViewRequest {
                area: bounds,
                output: frame.output,
                frame: Some(frame),
            };
            let mut working = Vec::new();
            for y in bounds.y..bounds.y + bounds.height {
                for x in bounds.x..bounds.x + bounds.width {
                    working.push(
                        pipeline
                            .apply(
                                crate::flat_field::sample_camera_light(
                                    &scan,
                                    scan_field.as_deref(),
                                    [x, y],
                                )
                                .unwrap(),
                                [x, y],
                            )
                            .unwrap()
                            .rgb,
                    );
                }
            }
            for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                let image = crate::refinement::refine(
                    &renderer,
                    &device,
                    &queue,
                    (&scan, Some(gpu_field.clone()), None),
                    parameters.clone(),
                    target,
                    (&generation, 0),
                    view,
                )
                .unwrap()
                .unwrap();
                let actual =
                    crate::rendering::preview::readback::image_pixels(&device, &queue, &image);
                let scalar = CpuRenderer::new(target).unwrap().render(&working).unwrap();
                let mut worst = 0_f64;
                for y in 0..frame.output[1] {
                    for x in 0..frame.output[0] {
                        let coverage = frame.footprint([x, y]).unwrap();
                        let mut expected = DVec3::ZERO;
                        for ([sx, sy], weight) in coverage.pixels(bounds).unwrap() {
                            expected += scalar
                                [((sy - bounds.y) * bounds.width + sx - bounds.x) as usize]
                                .as_dvec3()
                                * weight
                                / coverage.area();
                        }
                        for c in 0..3 {
                            let error = (f64::from(actual[(y * frame.output[0] + x) as usize][c])
                                - expected[c])
                                .abs();
                            worst = worst.max(error);
                            assert!(
                                error < 2e-5,
                                "target={target:?} angle={angle} pixel={x},{y} channel={c} error={error}"
                            );
                        }
                    }
                }
                assert!(
                    crate::refinement::refine(
                        &renderer,
                        &device,
                        &queue,
                        (&scan, Some(gpu_field.clone()), None),
                        parameters.clone(),
                        target,
                        (&generation, 1),
                        view
                    )
                    .unwrap()
                    .is_none()
                );
                let inconsistent = ViewRequest {
                    output: [12, 9],
                    ..view
                };
                assert!(
                    crate::refinement::refine(
                        &renderer,
                        &device,
                        &queue,
                        (&scan, Some(gpu_field.clone()), None),
                        parameters.clone(),
                        target,
                        (&generation, 0),
                        inconsistent
                    )
                    .is_err()
                );
                println!(
                    "affine_refinement_integration angle={angle} target={target:?} worst_absolute_error={worst:.9e}"
                );
            }
        }
    });
}
