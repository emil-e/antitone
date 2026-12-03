use crate::adjustment_layers::AdjustmentLayer;
use crate::adjustment_layers::AdjustmentLayerSettings;
use crate::adjustment_layers::AdjustmentLayerSnapshot;
use crate::geometry::Composition;
use crate::geometry::FramePoint;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::photographic::test_support::pixel_comparison::max_error;
use crate::processing::Calibration;
use crate::processing::InputSettings;
use crate::processing::RollSettings;
use crate::rendering::OutputTarget;
use crate::rendering::execution::test_support::OutputReference;
use glam::DVec3;
use std::sync::Arc;

fn canonical(
    renderer: &crate::render_fixture::RenderFixture,
    device: &wgpu::Device,
    queue: &antitone_gpu::submission::Queue,
    request: crate::rendering::execution::test_support::OriginalControls<'_>,
) -> Vec<[f32; 4]> {
    let composition = request.composition;
    let mut pixels = None;
    crate::rendering::execution::execute(
        renderer.evaluation(),
        queue,
        request.lower(device, renderer).unwrap(),
        |render, finish| {
            let size = composition.size();
            let mut values = vec![[0.; 4]; (size[0] * size[1]) as usize];
            let tile = crate::rendering::execution::TILE;
            for y in (0..size[1]).step_by(tile[1] as usize) {
                for x in (0..size[0]).step_by(tile[0] as usize) {
                    let extent = [tile[0].min(size[0] - x), tile[1].min(size[1] - y)];
                    let block = render([x, y], extent)?;
                    let crate::rendering::execution::OutputBlock::Linear(block) = block else {
                        panic!("float result");
                    };
                    for row in 0..extent[1] {
                        let dst = ((y + row) * size[0] + x) as usize;
                        let src = (row * extent[0]) as usize;
                        values[dst..dst + extent[0] as usize]
                            .copy_from_slice(&block[src..src + extent[0] as usize]);
                    }
                }
            }
            pixels = Some(values);
            finish()
        },
        || Ok(()),
    )
    .unwrap();
    pixels.unwrap()
}

#[test]
fn complete_negative_correction_repairs_mtf_grain_and_look_preserve_original_processing() {
    use crate::dust_repair::{Repair, RepairId, RepairOrigin, SupportMask};
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::dng_fixture::Fixture {
        side: 512,
        bits: 16,
        ramp: true,
        marker: Some((90, 130, 60000)),
        ..Default::default()
    }
    .write();
    let scan = crate::scan::DevelopedSource::open(file.path(), None).unwrap();
    let a = scan.area();
    let correction = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [a.x, a.y, a.width, a.height],
            [2, 2],
            vec![
                DVec3::new(1.2, 0.9, 1.1),
                DVec3::new(0.95, 1.1, 0.85),
                DVec3::new(1.1, 1.3, 0.95),
                DVec3::new(0.9, 1.05, 1.2),
            ],
        )
        .unwrap(),
    );

    let field = Arc::new(GpuFlatField::new(&device, correction.clone()).unwrap());
    let base = Calibration {
        dmin: DVec3::splat(1.05),
        dmax: DVec3::splat(0.25),
    };
    let settings = InputSettings::from((base).validate().unwrap());
    let roll = RollSettings {
        exposure: 0.,
        ..Default::default()
    };
    // A local grade edge keeps finite MTF filtering observable after reconstruction.
    let mut local = AdjustmentLayer::global(AdjustmentLayerSettings {
        exposure: -2.,
        ..Default::default()
    });
    local.mask = crate::adjustment_layers::AdjustmentLayerCoverage::Radial {
        center: crate::geometry::SourcePoint([
            f64::from(a.x) + 0.75 * f64::from(a.width),
            f64::from(a.y) + 0.75 * f64::from(a.height),
        ]),
        radii: [45., 35.],
        angle: 0.2,
        feather: 0.,
    };
    let grade = AdjustmentLayerSnapshot::new(vec![
        AdjustmentLayer::global(AdjustmentLayerSettings {
            contrast: 1.15,
            saturation: 0.9,
            ..Default::default()
        }),
        local,
    ])
    .unwrap();
    let repair = Repair {
        id: RepairId(1),
        enabled: true,
        origin: RepairOrigin::Manual,
        support: SupportMask::new([a.x + 64, a.y + 100], [40, 40], vec![true; 1600]).unwrap(),
        offset: [48, -32],
    };
    let pipeline = Arc::new(
        AuthoredPhotograph::new(
            &device.limits(),
            settings,
            roll,
            grade.clone(),
            settings
                .positive_matrix(scan.camera_to_ap1(), None)
                .unwrap(),
            a,
        )
        .unwrap(),
    );
    let mut input = AuthoredPhotograph::from(pipeline).with_definition(
        crate::photographic::graph::authoring::Assembly::emulation(
            crate::photographic::stages::grain::GrainSettings {
                enabled: true,
                size: 0.1,
                image_sigma: 0.1,
                amount: 0.12,
                colour: 0.7,
            },
            Default::default(),
            [a.width, a.height],
            (1 << 60) + 17,
        )
        .unwrap(),
    );
    input.repairs = vec![repair.clone()];
    let look = Arc::new(
        crate::looks::LookAsset::new(
            "production layered look".into(),
            crate::looks::LookOrigin::Imported,
            Arc::new(
                crate::looks::Lut3D::new(
                    2,
                    [-2.; 3],
                    [2.; 3],
                    (0..8)
                        .map(|i| {
                            [
                                -1.9 + 4. * (i % 2) as f32,
                                -1.95 + 3.8 * ((i / 2) % 2) as f32,
                                -1.97 + 4. * (i / 4) as f32,
                            ]
                        })
                        .collect(),
                )
                .unwrap(),
            ),
        )
        .unwrap(),
    );
    input = input.with_luts(Some(look.clone()));
    let stages = input.definition();
    let repairs = vec![repair];
    let request = || crate::rendering::execution::test_support::OriginalControls {
        source: &scan,
        reference_ev: None,
        field: Some(field.clone()),
        input: InputSettings::from(base),
        roll,
        grade: grade.clone(),
        repairs: &repairs,
        composition: Composition::new(a, Default::default(), Default::default()).unwrap(),
        stages: stages.clone(),
        output: OutputReference::DisplayReferred(OutputTarget::Srgb),
        luts: Some(look.clone()).into(),
        encoding: crate::rendering::execution::SampleEncoding::LinearFloat,
    };
    let expected = canonical(&renderer, &device, &queue, request());
    let composition = Composition::new(a, Default::default(), Default::default()).unwrap();
    let frame = crate::frame_raster::FrameRaster::new(
        composition,
        FramePoint([0.; 2]),
        FramePoint(composition.size().map(f64::from)),
        [211, 197],
    )
    .unwrap();
    let expected = reconstructed(&expected, frame);
    for omitted in ["grain", "repairs", "MTF", "look"] {
        let mut control = request();
        match omitted {
            "grain" => control.stages.grain.as_mut().unwrap().amplitude = 0.,
            "MTF" => {
                let definition = control.stages.clone();
                control.stages = crate::photographic::graph::authoring::Assembly::authored(
                    move |mut image, _| {
                        if let Some(halo) = definition.halation {
                            image = halo.compose(image)?;
                        }
                        let grain = definition.grain.unwrap().grain();
                        Ok(grain.compose(image, definition.seed))
                    },
                );
            }
            "repairs" => control.repairs = &[],
            "look" => control.luts = Default::default(),
            _ => unreachable!(),
        }
        let control = canonical(&renderer, &device, &queue, control);
        let control = reconstructed(&control, frame);
        let difference = control
            .iter()
            .zip(&expected)
            .map(|(a, b)| (*a - *b).abs().max_element())
            .fold(0., f64::max);
        assert!(
            difference > 4. * 2e-5,
            "fixture must detect omitted {omitted}: {difference}"
        );
    }
    let mut control = request();
    control.field = None;
    let control = canonical(&renderer, &device, &queue, control);
    let control = reconstructed(&control, frame);
    assert!(
        control
            .iter()
            .zip(&expected)
            .any(|(a, b)| (*a - *b).abs().max_element() > 4. * 2e-5),
        "fixture must detect omitted camera correction"
    );
    let actual = crate::refinement::refine(
        &renderer,
        &device,
        &queue,
        (&scan, Some(field), None),
        input,
        OutputTarget::Srgb,
        (&std::sync::atomic::AtomicU64::new(1), 1),
        crate::refinement::ViewRequest {
            area: a,
            output: frame.output,
            frame: Some(frame),
        },
    )
    .unwrap()
    .unwrap();
    let actual = crate::rendering::preview::readback::image_pixels(&device, &queue, &actual);
    assert_eq!(actual.len(), (frame.output[0] * frame.output[1]) as usize);
    assert!(
        max_error(&expected, &actual) < 2e-5,
        "full-model original reconstruction"
    );
}

fn reconstructed(values: &[[f32; 4]], frame: crate::frame_raster::FrameRaster) -> Vec<DVec3> {
    let area = frame.composition.area();
    (0..frame.output[1])
        .flat_map(|y| {
            (0..frame.output[0]).map(move |x| {
                crate::sampling::weighted_mean_iter(
                    frame
                        .footprint([x, y])
                        .unwrap()
                        .pixels(area)
                        .unwrap()
                        .map(|(p, w)| {
                            let value =
                                values[((p[1] - area.y) * area.width + p[0] - area.x) as usize];
                            Ok((
                                DVec3::new(value[0] as f64, value[1] as f64, value[2] as f64),
                                w,
                            ))
                        }),
                )
                .unwrap()
            })
        })
        .collect()
}
