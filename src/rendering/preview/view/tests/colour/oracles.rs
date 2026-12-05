//! Original-footprint, scalar-mask and encoded-lifetime regressions on production objects.
use super::*;
use crate::adjustment_layers::AdjustmentLayerSettings;
use crate::photographic::graph::view_source::SourceRequest;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::{crop::Crop, geometry::Composition};

fn cropped(area: SourceRegion, region: SourceRegion, output: [u32; 2], angle: f64) -> FrameRaster {
    let composition = Composition::with_crop(
        area,
        Default::default(),
        Default::default(),
        Some(Crop {
            center: [
                region.x as f64 + region.width as f64 * 0.5,
                region.y as f64 + region.height as f64 * 0.5,
            ],
            size: [region.width, region.height],
            angle,
        }),
    )
    .unwrap();
    FrameRaster::new(
        composition,
        FramePoint([0., 0.]),
        FramePoint(composition.size().map(f64::from)),
        output,
    )
    .unwrap()
}

fn close(expected: DVec3, actual: [f32; 4]) {
    for c in 0..3 {
        assert!(
            actual[c].is_finite()
                && (expected[c] - actual[c] as f64).abs() <= 2e-5 + 2e-4 * expected[c].abs(),
            "{expected:?} vs {actual:?}"
        );
    }
}

#[test]
fn physical_view_colour_matches_scalar_continuous_source_masks() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let area = SourceRegion {
            x: 11,
            y: 17,
            width: 63,
            height: 47,
        };
        let frame = cropped(
            area,
            SourceRegion {
                x: 20,
                y: 24,
                width: 37,
                height: 29,
            },
            [17, 13],
            0.23,
        );
        let v = [-0.01, 0., 0.001, 0.0078125, 0.18, 1., 4., 16.];
        let values = (0..17 * 13)
            .map(|i| {
                [
                    v[i % 8],
                    v[(i * 3 + 1) % 8],
                    v[(i * 5 + 2) % 8],
                    (8 + i % 8) as f32,
                ]
            })
            .collect::<Vec<_>>();
        let source = authored_source(&device, renderer, kernels, &values, frame);
        let snapshot = AdjustmentLayerSnapshot::new(
            std::iter::once(crate::adjustment_layers::AdjustmentLayer::global(
                AdjustmentLayerSettings::default(),
            ))
            .chain(local_pair(area))
            .collect(),
        )
        .unwrap();
        let scalar =
            crate::adjustment_layers::AdjustmentLayerStack::new(snapshot.layers().to_vec())
                .unwrap();
        let view = render(
            &device,
            &queue,
            source.clone(),
            snapshot,
            OutputTarget::Srgb,
        );
        let actual = read(&device, &queue, view.product.as_ref().unwrap().pixels());
        for (i, (input, result)) in values.iter().zip(actual).enumerate() {
            let expected = scalar
                .apply(
                    crate::processing::InvertedPixel {
                        rgb: DVec3::new(input[0] as f64, input[1] as f64, input[2] as f64),
                    },
                    frame.source_point([(i % 17) as f64 + 0.5, (i / 17) as f64 + 0.5]),
                )
                .unwrap();
            close(expected.rgb, result);
            assert_eq!(result[3], input[3]);
        }
        assert_eq!(read(&device, &queue, source.pixels()), values);
    });
}

fn field(area: SourceRegion) -> Arc<crate::flat_field::FlatField> {
    Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![
                DVec3::new(1.2, 0.9, 1.1),
                DVec3::new(0.95, 1.3, 1.05),
                DVec3::new(1.1, 1.05, 0.88),
                DVec3::new(1.25, 0.98, 1.15),
            ],
        )
        .unwrap(),
    )
}

#[test]
fn physical_view_original_footprints_match_scalar_correction_and_signed_hdr() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let scan = scan();
        let area = scan.area();
        let correction = field(area);
        let scan_field = Some(correction.clone());
        let mut anchors = calibration();
        // A narrow density span makes the fixture's dark patches HDR, without clipping.
        anchors.dmax = anchors.dmin * 0.8;
        let cal = (anchors).validate().unwrap();
        let input = crate::processing::NegativeInput {
            calibration: cal,
            gamma: 0.65,
            response: crate::processing::Response::film(),
            gamma_balance: Default::default(),
        };
        let roll = RollSettings::default();
        let region = SourceRegion {
            x: area.x + area.width / 8,
            y: area.y + area.height / 8,
            width: area.width * 3 / 4,
            height: area.height * 3 / 4,
        };
        let frame = cropped(area, region, [13, 9], 0.23);
        let spec = SourceRequest::new(frame, input, scan.camera_to_ap1(), Some(correction.clone()))
            .unwrap();
        let source = PreparedRaster::prefix(
            &device,
            &queue,
            renderer,
            kernels,
            &scan,
            Some(Arc::new(GpuFlatField::new(&device, correction).unwrap())),
            spec,
            || false,
        )
        .unwrap()
        .unwrap();
        let scalar = crate::adjustment_layers::AdjustmentLayerPipeline::new(
            input,
            roll,
            AdjustmentLayerSnapshot::new(vec![crate::adjustment_layers::AdjustmentLayer::global(
                AdjustmentLayerSettings::default(),
            )])
            .unwrap(),
            scan.camera_to_ap1(),
        )
        .unwrap();
        let actual = read(&device, &queue, source.pixels());
        for (i, result) in actual.iter().enumerate() {
            let footprint = frame.footprint([(i % 13) as u32, (i / 13) as u32]).unwrap();
            let mut expected = DVec3::ZERO;
            let mut flags = 0;
            for (p, w) in footprint.pixels(area).unwrap() {
                let value = scalar
                    .apply(
                        crate::flat_field::sample_camera_light(
                            &scan,
                            scan_field.as_deref(),
                            [p[0], p[1]],
                        )
                        .unwrap(),
                        p,
                    )
                    .unwrap();
                expected += value.rgb * w;
                flags |= 8;
            }
            close(expected / footprint.area(), *result);
            assert_eq!(result[3] as u32, flags);
        }
        assert!(actual.iter().any(|p| p[..3].iter().any(|v| *v < 0.)));
        assert!(actual.iter().any(|p| p[..3].iter().any(|v| *v > 1.)));
    });
}

#[test]
fn physical_view_encoded_versions_survive_owner_release_and_abandoned_encoders_do_not_initialize() {
    pollster::block_on(async {
        let (device, queue, renderer, kernels) = context().await;
        let values = vec![[0.25, 0.5, 1., 8.]; 512 * 256];
        let area = SourceRegion {
            x: 11,
            y: 17,
            width: 63,
            height: 47,
        };
        let composition = Composition::new(area, Default::default(), Default::default()).unwrap();
        let frame = FrameRaster::new(
            composition,
            FramePoint([0., 0.]),
            FramePoint(composition.size().map(f64::from)),
            [512, 256],
        )
        .unwrap();
        let source = authored_source(&device, renderer, kernels, &values, frame);
        let photo = AdjustmentLayerSettings {
            exposure: 1.,
            ..Default::default()
        };
        let roll = RollSettings::default();
        let input = AuthoredPhotograph::from(
            crate::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
                crate::adjustment_layers::AdjustmentLayer::global(photo),
            ])
            .and_then(|snapshot| {
                crate::photographic::test_inputs::AuthoredPhotograph::new(
                    &device.limits(),
                    negative(0.65),
                    roll,
                    snapshot,
                    source.spec.matrix(),
                    source.spec.area,
                )
            })
            .map(Arc::new)
            .unwrap(),
        );
        let view =
            DisplayFrame::new(&device, source.clone(), &input, OutputTarget::Srgb, None).unwrap();
        let graded = view.product.as_ref().unwrap();
        assert!(graded.image.has_pending_work());
        let rejected = graded.image.submit(
            &queue,
            |_| {
                Err(crate::evaluation::Error::InvalidParameter(
                    "fixture rejects downstream encoding",
                ))
            },
            || || {},
        );
        assert!(rejected.is_err());
        assert!(graded.image.has_pending_work());
        view.ensure_submitted(&device, &queue, &|| {});
        let expected = read(&device, &queue, graded.pixels());
        assert!(expected.iter().all(|p| *p == [0.5, 1., 2., 8.]));
        let mut deferred = device.create_command_encoder(&Default::default());
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: graded.pixels().size(),
            usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        deferred.copy_buffer_to_buffer(graded.pixels(), 0, &output, 0, graded.pixels().size());
        let owner = Arc::downgrade(&view);
        let source_owner = Arc::downgrade(&source);
        drop(view);
        drop(source);
        assert!(owner.upgrade().is_none() && source_owner.upgrade().is_none());
        queue.submit([deferred.finish()]);
        assert_eq!(read(&device, &queue, &output), expected);
    });
}
