use super::*;

use crate::geometry::SourcePoint;
use crate::geometry::SourceRegion;
use crate::numeric_fixture::NumericKey;
use crate::photographic::graph::authoring::PhotographTaps;
use crate::photographic::stages::flat_field::GpuFlatField;
use crate::photographic::stages::interpretation::InputTransform;
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::processing::BaselineTransform;
use crate::processing::Calibration;
use crate::processing::InputPipeline;
use crate::processing::InputSettings;
use crate::repair::{Repair, RepairId, RepairMask, RepairOrigin};
use glam::{DMat3, DVec3};

#[derive(Debug, PartialEq)]
struct CameraLight {
    area: SourceRegion,
    pixels: Vec<[f32; 4]>,
}

impl Source for CameraLight {
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new((
            self.area,
            NumericKey(self.pixels.clone()),
        )))
    }

    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(crate::geometry::cell_region(self.area).unwrap()),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(
        &self,
        r: crate::evaluation::CellRegion,
    ) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        let r = crate::geometry::source_region(r)?;
        Ok((r.y..r.bottom())
            .flat_map(|y| {
                (r.x..r.right()).map(move |x| {
                    self.pixels[((y - self.area.y) * self.area.width + x - self.area.x) as usize]
                })
            })
            .collect())
    }
}

fn evaluate(
    queue: &crate::gpu::submission::Queue,
    context: &Context,
    root: Value,
    region: SourceRegion,
    tile: [u32; 2],
) -> (Vec<[f32; 4]>, u64) {
    let bounds: CellRegion = crate::geometry::cell_region(region).unwrap();
    let grid = root.domain().grid;
    let request = context
        .request(root, Region { bounds, grid }, Tiling { tile })
        .unwrap();
    let mut pixels = vec![[0.; 4]; bounds.width as usize * bounds.height as usize];
    let (result, measurements) = diagnostics::record(|| {
        context.read(
            queue,
            &request,
            || false,
            |block, values| {
                for (row, values) in values.chunks_exact(block.width as usize).enumerate() {
                    let start = bounds.index([block.x, block.y + row as i32]);
                    pixels[start..start + values.len()].copy_from_slice(values);
                }
                Ok(())
            },
        )
    });
    result.unwrap().unwrap();
    (pixels, measurements.encoded_work().compute_passes)
}

#[test]
fn repaired_spatial_composition_matches_host_and_image_delivery() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let area: SourceRegion = [0, 0, 128, 128].into();
    let light = Arc::new(CameraLight {
        area,
        pixels: vec![[0.3, 0.45, 0.15, 0.]; 128 * 128],
    });
    let repair = crate::repair::Repair {
        id: crate::repair::RepairId(1),
        origin: crate::repair::RepairOrigin::Manual,
        mask: crate::repair::RepairMask::new([32, 48], [16, 16], vec![true; 256]).unwrap(),
        offset: [48, 0],
    };
    let evaluated =
        Arc::new(crate::repair::evaluate(&repair, area, |_| Ok([0.25, 0.5, 0.75])).unwrap());
    let mut input = AuthoredPhotograph::new(
        &device.limits(),
        InputSettings::Digital {},
        Default::default(),
        crate::grade::GradingSnapshot::new(Vec::new()).unwrap(),
        glam::DMat3::IDENTITY,
        area,
    )
    .unwrap();
    input.replacements =
        crate::photographic::stages::healing::fixtures::replacements(&[evaluated]).unwrap();
    let stages = {
        let mtf = crate::photographic::stages::image_mtf::ImageMtfParameters { sigma: 1. };
        crate::photographic::graph::authoring::Assembly::authored(move |mut image, output| {
            image = mtf.compose(image)?;
            if let Some(output) = output {
                image = output.compose(image)?;
            }
            Ok(image)
        })
    };
    let domain = Domain {
        bounds: Some([0, 0, 1, 1].into()),
        grid: Grid {
            coverage: 8,
            ..Grid::axis_aligned([0., 48.], [128., 8.])
        },
    };
    let compose = |stages: &crate::photographic::graph::authoring::Assembly| {
        let photograph = PhotographTaps::authored(
            source(light.clone()),
            None,
            &input,
            glam::DMat3::IDENTITY,
            stages,
        )
        .unwrap();
        crate::reconstruction::reconstruct(photograph.processed, domain).unwrap()
    };
    let read = |root: Value, image_delivery: bool| {
        let request = context
            .request(
                root,
                Region {
                    bounds: domain.finite().unwrap(),
                    grid: domain.grid,
                },
                Tiling { tile: [1, 1] },
            )
            .unwrap();
        if image_delivery {
            let image = pollster::block_on(
                context
                    .materialize(
                        &queue,
                        &context.materializations(),
                        request,
                        ImageFormat::Rgba32Float,
                        ImageBacking::Buffer,
                    )
                    .unwrap(),
            )
            .unwrap();
            return crate::evaluation_gpu::read_rgba32f(
                &device,
                &queue,
                image.as_buffer().unwrap(),
            )[0];
        }
        let mut pixels = Vec::new();
        context
            .read(
                &queue,
                &request,
                || false,
                |_, values| {
                    pixels.extend_from_slice(values);
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(pixels.len(), 1);
        pixels[0]
    };
    let resident = read(compose(&stages), false);
    let unfiltered = read(compose(&Default::default()), false);
    assert!(
        resident[..3]
            .iter()
            .zip(unfiltered)
            .any(|(a, b)| (*a - b).abs() > 2e-5),
        "control: filtering across the repair edge must affect the sampled strip"
    );
    let streamed = read(compose(&stages), true);
    for (a, b) in streamed.iter().zip(resident) {
        assert!(
            (*a - b).abs() < 2e-5,
            "streamed={streamed:?}, resident={resident:?}"
        );
    }
}

#[test]
fn photographic_identities_follow_captured_operations_not_physical_fusion() {
    use crate::processing::FilmBaseline;
    use crate::{
        adjustment_layers::AdjustmentLayer,
        grade::{GradeSettings, GradingSnapshot},
    };
    let (device, _queue, _) = crate::photographic::test_support::render_context();
    let area = SourceRegion::from([0, 0, 2, 2]);
    let light = Arc::new(CameraLight {
        area,
        pixels: vec![[0.3, 0.45, 0.15, 0.]; 4],
    });
    let settings = InputSettings::negative(Calibration {
        dmin: DVec3::splat(0.7),
    });
    let layer = AdjustmentLayer::global(GradeSettings {
        exposure: 0.25,
        ..Default::default()
    });
    let layers = GradingSnapshot::new(vec![layer]).unwrap();
    let make = |settings: &InputSettings, roll, layers| {
        let input = AuthoredPhotograph::new(
            &device.limits(),
            settings,
            roll,
            layers,
            glam::DMat3::IDENTITY,
            area,
        )
        .unwrap();
        PhotographTaps::new(source(light.clone()), None, &input, glam::DMat3::IDENTITY).unwrap()
    };
    let original = make(&settings, FilmBaseline::default(), layers.clone());
    for value in [
        &original.unrepaired,
        &original.neutral,
        &original.baseline,
        &original.graded,
    ] {
        assert!(
            value.identity().is_some(),
            "each captured photographic value owns its identity"
        );
    }
    let same = make(&settings, FilmBaseline::default(), layers.clone());
    assert_eq!(original.graded.identity(), same.graded.identity());
    let exposed = make(
        &settings,
        FilmBaseline {
            exposure: 0.5,
            ..Default::default()
        },
        layers.clone(),
    );
    assert_eq!(original.neutral.identity(), exposed.neutral.identity());
    assert_ne!(original.baseline.identity(), exposed.baseline.identity());
    let mut changed_layer = layer;
    changed_layer.grade.exposure = -0.5;
    let changed = make(
        &settings,
        FilmBaseline::default(),
        GradingSnapshot::new(vec![changed_layer]).unwrap(),
    );
    assert_eq!(original.baseline.identity(), changed.baseline.identity());
    assert_ne!(original.graded.identity(), changed.graded.identity());
    let mut gamma = settings;
    if let InputSettings::Film {
        interpretation: crate::processing::FilmInterpretation::Negative { characteristic, .. },
        ..
    } = &mut gamma
    {
        characteristic.gamma = 0.8;
    }
    let interpreted = make(&gamma, FilmBaseline::default(), layers);
    assert_eq!(original.light.identity(), interpreted.light.identity());
    assert_ne!(original.neutral.identity(), interpreted.neutral.identity());
}

struct ConstantLight {
    domain: Domain,
    value: [f32; 4],
}
impl Source for ConstantLight {
    fn domain(&self) -> Domain {
        self.domain
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        Ok(vec![self.value; (region.width * region.height) as usize])
    }
}

#[test]
fn neutral_readout_bounds_extreme_samples_and_keeps_representable_hdr() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let region = SourceRegion::from([11, 17, 3, 2]);
    // Digital conversion applies the source matrix directly to the positive.
    // Probe the matrix operation at its arithmetic limit, independently of
    // continuous-source admission (tested separately).
    let input = InputSettings::Digital {};
    let matrix = DMat3::from_diagonal(DVec3::splat(1e37));
    let scalar = crate::processing::InputPipeline::new(&input, matrix).unwrap();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });

    let extreme = DVec3::splat(64.);
    for raw in [extreme, DVec3::new(0.20, 0.22, 0.24)] {
        let light = raw.as_vec3();
        let camera = source(Arc::new(ConstantLight {
            domain: Domain {
                bounds: Some(crate::geometry::cell_region(region).unwrap()),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
            value: [light.x, light.y, light.z, 0.],
        }));
        let program = InputTransform::new(&input, matrix).unwrap();
        let corrected = camera_image(camera, None, Mapping::Originals).unwrap();
        let image = program.positive(corrected).unwrap();
        let expected = scalar.apply(light.as_dvec3()).unwrap();
        let mut sum = DVec3::ZERO;
        let mut cells = 0;
        let evaluation = context
            .request(
                image.clone(),
                Region {
                    bounds: crate::geometry::cell_region(region).unwrap(),
                    grid: image.domain().grid,
                },
                Tiling { tile: [2, 1] },
            )
            .unwrap();
        context
            .read(
                &queue,
                &evaluation,
                || false,
                |_, pixels| {
                    for pixel in pixels {
                        assert!(pixel[..3].iter().all(|value| value.is_finite()));
                        assert_eq!(pixel[3], 0.);
                        sum += DVec3::new(
                            f64::from(pixel[0]),
                            f64::from(pixel[1]),
                            f64::from(pixel[2]),
                        );
                        cells += 1;
                    }
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(cells, 6);
        let mean = sum / f64::from(cells);
        if raw == extreme {
            assert!(
                expected.rgb.max_element() > f64::from(f32::MAX),
                "the fixture must exercise actual f32 overflow, not ordinary HDR"
            );
            assert!(mean.is_finite() && mean.min_element() > 1.);
            assert!(
                sum.max_element() > f64::from(f32::MAX),
                "f64 statistics retain their accumulator range without encoding source pixels"
            );
        } else {
            assert!(expected.rgb.as_vec3().is_finite());
            assert!(
                (mean / expected.rgb - DVec3::ONE).abs().max_element() < 2e-5,
                "{raw:?}: {mean:?} != {:?}",
                expected.rgb
            );
        }
    }
}

#[cfg(feature = "dng-sdk")]
#[test]
fn one_developed_capture_supplies_as_shot_digital_and_unbalanced_scan_light() {
    use crate::{capture::CaptureInfo, dng_fixture::Fixture};
    let file = Fixture {
        linear_rgb: true,
        signal: [1024, 2048, 1536],
        neutral: [(1, 2), (1, 1), (3, 4)],
        ..Default::default()
    }
    .write();
    let capture = Arc::new(antitone_raw::capture::decode(file.path()).unwrap());
    let area = capture.header().developed_area();
    let info = CaptureInfo::from(capture.header());
    let colour = info.transforms;
    let light =
        crate::photographic::camera::develop(crate::capture::FileKey::new(file.path()), capture)
            .unwrap();
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, CachePolicy::default());
    let render = |program, field, exposure| {
        let grade = crate::grade::GradingSnapshot::new(vec![])
            .unwrap()
            .with_project_grade(crate::grade::GradeSettings {
                exposure,
                ..Default::default()
            })
            .unwrap();
        let grading = Grading::new(&device.limits(), Default::default(), grade, area).unwrap();
        let image = original_image(light.clone(), field, program, grading, &[]).unwrap();
        assert!(image.ancestors().any(|node| node.same_capture(&light)));
        evaluate(&queue, &context, image, area, [17, 19]).0
    };
    let raw = DVec3::new(0.25, 0.5, 0.375);
    let check = |pixel: [f32; 4], expected: DVec3| {
        let rgb = DVec3::new(pixel[0].into(), pixel[1].into(), pixel[2].into());
        assert!(
            (rgb - expected).abs().max_element() < 3e-6,
            "{rgb} vs {expected}"
        );
        assert_eq!(pixel[3], 0.);
    };
    // These measurements are half the declared neutral. Applying a second set
    // of profile gains would tint the result, as would skipping adaptation.
    let digital =
        InputTransform::from_camera(InputSettings::Digital {}, &colour, Some(2.)).unwrap();
    for pixel in render(digital.clone(), None, 0.) {
        check(pixel, DVec3::splat(2.));
    }
    let retained = || {
        let bounds = light.domain().finite().unwrap();
        let output = light.output(bounds).unwrap();
        let image = context
            .materializations()
            .find_ready::<ImageLayout>(output.identity().unwrap(), |layout| layout.region == bounds)
            .expect("the positive must leave the developed camera light reusable");
        Arc::downgrade(&image.image)
    };
    let developed = retained();
    for pixel in render(digital, None, -1.) {
        check(pixel, DVec3::ONE);
    }
    let inspected = composition::inspection_original(
        light.clone(),
        None,
        colour.unity,
        crate::photographic::stages::interpretation::InspectionView::new(
            info.transforms
                .viewing()
                .transform(crate::capture::SourceWhiteBalance::AsShot),
            0.,
        )
        .unwrap(),
    )
    .unwrap();
    for pixel in evaluate(&queue, &context, inspected, area, [17, 19]).0 {
        check(pixel, DVec3::splat(0.5));
    }

    let field = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![
                DVec3::ONE,
                DVec3::new(1.25, 1., 0.9),
                DVec3::new(1., 0.9, 1.1),
                DVec3::new(1.25, 0.9, 1.),
            ],
        )
        .unwrap(),
    );
    let correction = Arc::new(GpuFlatField::new(&device, field.clone()).unwrap());
    let scan = InputSettings::negative(Calibration { dmin: raw * 2. });
    let pipeline = InputPipeline::new(&scan, colour.unity).unwrap();
    let program = InputTransform::from_camera(&scan, &colour, None).unwrap();
    for (i, pixel) in render(program, Some(correction), 0.)
        .into_iter()
        .enumerate()
    {
        let x = area.x + i as u32 % area.width;
        let y = area.y + i as u32 / area.width;
        let gain = field
            .gain([f64::from(x) + 0.5, f64::from(y) + 0.5])
            .unwrap();
        check(pixel, pipeline.apply(raw * gain).unwrap().rgb);
    }
    assert!(developed.ptr_eq(&retained()));
    let (pixels, _) = evaluate(&queue, &context, light, area, [31, 23]);
    for pixel in pixels {
        check(pixel, raw);
    }
}

#[cfg(feature = "dng-sdk")]
#[test]
fn scanner_without_white_can_invert_but_cannot_claim_as_shot_colour() {
    let file = crate::dng_fixture::Fixture {
        linear_rgb: true,
        omit_neutral: true,
        ..Default::default()
    }
    .write();
    let header = antitone_raw::capture::inspect(file.path()).unwrap();
    let info = crate::capture::CaptureInfo::from(&header);
    let camera = info.transforms;
    let negative = InputSettings::negative(Calibration {
        dmin: DVec3::splat(0.75),
    });
    InputTransform::from_camera(negative, &camera, None).unwrap();
    let preview = info.transforms.viewing();
    assert!(camera.as_shot.is_none());
    assert!(camera.daylight.is_some());
    assert_eq!(
        preview.transform(crate::capture::SourceWhiteBalance::AsShot),
        preview.transform(crate::capture::SourceWhiteBalance::Daylight),
    );
    assert!(InputTransform::from_camera(InputSettings::Digital {}, &camera, None).is_err());
}

#[test]
fn camera_range_includes_continuous_source_headroom() {
    // These coefficients fit in f32, but not after applying the continuous source gain.
    let large = DMat3::from_diagonal(DVec3::splat(f64::from(f32::MAX) / 2.));
    let nominal = crate::capture::MAX_SOURCE_GAIN;
    assert!(validate_camera_range(large, None, 1.).is_ok());
    assert!(validate_camera_range(large, None, nominal).is_err());
    assert!(validate_camera_range(DMat3::IDENTITY, None, nominal).is_ok());

    let rgb_limit = DMat3::IDENTITY * (f64::from(f32::MAX) / 512.);
    let digital = InputTransform::new(InputSettings::Digital {}, rgb_limit).unwrap();
    digital.validate_range(None, true).unwrap();
    assert!(digital.validate_source_range(None, 3. * nominal).is_err());

    // Only Digital applies the camera basis to f32 pixels. Neither the
    // colour scanner fit nor a silver record needs a packed camera matrix.
    let basis = DMat3::IDENTITY * 1e40;
    assert!(InputTransform::new(InputSettings::Digital {}, basis).is_err());
    let calibration = Calibration { dmin: DVec3::ONE };
    for negative in [
        crate::processing::NegativeInput::from(calibration),
        crate::processing::NegativeInput::black_and_white(calibration),
    ] {
        let program = InputTransform::new(negative, basis).unwrap();
        program.validate_range(None, true).unwrap();
        program.validate_source_range(None, 3. * nominal).unwrap();
    }
}

#[test]
fn camera_light_uses_original_coordinates_and_shared_correction_before_interpretation() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let area = SourceRegion::from([11, 17, 13, 9]);
    let pixels: Vec<_> = (0..area.width * area.height)
        .map(|index| {
            let value = [0.002, 0.12, 0.8, 1.7][index as usize % 4];
            [value, value * 0.7, value * 0.4, 0.]
        })
        .collect();
    let field = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [14, 19, 6, 4],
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
    let region = SourceRegion::from([12, 18, 10, 7]);
    let binding = crate::capture::CaptureInfo::synthetic(
        [area.x, area.y, area.width, area.height],
        DMat3::IDENTITY.to_cols_array_2d(),
    );
    let recipe = crate::source_recipe::SourceRecipe::supplied_capture(binding, Some(field.clone()));
    let root = recipe
        .developed(
            source(Arc::new(CameraLight {
                area,
                pixels: pixels.clone(),
            })),
            Some(Arc::new(GpuFlatField::new(&device, field.clone()).unwrap())),
        )
        .unwrap();
    let evaluation = renderer
        .evaluation()
        .request(
            root,
            Region {
                bounds: crate::geometry::cell_region(region).unwrap(),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
            Tiling { tile: [4, 3] },
        )
        .unwrap();
    let mut count = 0;
    let mut correction_difference: f64 = 0.;
    renderer
        .evaluation()
        .read(
            &queue,
            &evaluation,
            || false,
            |block, actual| {
                let block = crate::geometry::source_region(block)?;
                for (index, pixel) in actual.iter().enumerate() {
                    let point = [
                        block.x + index as u32 % block.width,
                        block.y + index as u32 / block.width,
                    ];
                    let light =
                        pixels[((point[1] - area.y) * area.width + point[0] - area.x) as usize];
                    let raw = DVec3::new(
                        f64::from(light[0]),
                        f64::from(light[1]),
                        f64::from(light[2]),
                    );
                    let expected = raw
                        * field
                            .gain([f64::from(point[0]) + 0.5, f64::from(point[1]) + 0.5])
                            .unwrap();
                    for channel in 0..3 {
                        assert!((f64::from(pixel[channel]) - expected[channel]).abs() < 2e-5);
                    }
                    assert_eq!(pixel[3], 0.);
                    correction_difference =
                        correction_difference.max((expected - raw).abs().max_element());
                    count += 1;
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(count, 70);
    assert!(
        correction_difference > 0.05,
        "the fixture distinguishes correction from raw camera light"
    );
}

#[test]
fn camera_neutral_repair_roll_and_stack_remain_addressable_under_generic_composition() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let tile = [17, 13];
    let area = SourceRegion::from([11, 17, 81, 67]);
    let pixels: Vec<_> = (0..area.width * area.height)
        .map(|i| {
            let v = [0., 0.003, 0.035, 0.18, 0.7, 1.5][i as usize % 6];
            [v, v * 0.7 + 0.004, v * 0.5 + 0.012, 0.]
        })
        .collect();
    let light = Arc::new(CameraLight { area, pixels });
    let field = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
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
    let gpu_field = Arc::new(GpuFlatField::new(&device, field.clone()).unwrap());
    let repair = Repair {
        id: RepairId(1),
        origin: RepairOrigin::Manual,
        mask: RepairMask::new([area.x + 20, area.y + 17], [12, 10], vec![true; 120]).unwrap(),
        offset: [25, 18],
    };
    let repaired =
        Arc::new(crate::repair::evaluate(&repair, area, |_| Ok([-0.4, 2.6, 0.7])).unwrap());
    let snapshot = crate::photographic::stages::healing::fixtures::replacements(
        std::slice::from_ref(&repaired),
    )
    .unwrap();
    let region = SourceRegion::from([area.x + 7, area.y + 9, 51, 35]);
    let matrix = super::test_support::matrix();
    let (roll, stack) = super::test_support::settings(crate::geometry::cell_region(area).unwrap());
    let scalar_roll = BaselineTransform::new(roll);
    let scalar_stack = stack.clone();
    for settings in [
        InputSettings::Digital {},
        InputSettings::negative(Calibration {
            dmin: DVec3::splat(0.7),
        }),
    ] {
        let pipeline = Arc::new(
            AuthoredPhotograph::new(
                &device.limits(),
                &settings,
                roll,
                stack.clone(),
                matrix,
                area,
            )
            .unwrap(),
        );
        let scalar_input = InputPipeline::new(&settings, matrix).unwrap();
        let mut input = AuthoredPhotograph::from(pipeline);
        input.replacements = snapshot.clone();
        let photo = PhotographTaps::new(
            source(light.clone()),
            Some(gpu_field.clone()),
            &input,
            matrix,
        )
        .unwrap();
        let camera = evaluate(&queue, &context, photo.light.clone(), region, tile).0;
        assert_eq!(
            camera,
            light
                .read(crate::geometry::cell_region(region).unwrap())
                .unwrap()
        );
        let mut expected = vec![Vec::new(); 4];
        let mut signed_hdr = [false; 2];
        let mut repair_effect = 0_f64;
        let mut grade_effect = 0_f64;
        let mut correction_effect = 0_f64;
        for (i, raw) in camera.iter().enumerate() {
            let point = [
                region.x + i as u32 % region.width,
                region.y + i as u32 / region.width,
            ];
            let position = SourcePoint(point.map(|v| f64::from(v) + 0.5));
            let raw = DVec3::new(raw[0] as f64, raw[1] as f64, raw[2] as f64);
            let base = scalar_input
                .apply(raw * field.gain(position.0).unwrap())
                .unwrap();
            correction_effect = correction_effect.max(
                (base.rgb - scalar_input.apply(raw).unwrap().rgb)
                    .abs()
                    .max_element(),
            );
            let neutral = DVec3::from_array(
                repaired
                    .pixel(point, base.rgb.to_array().map(|v| v as f32))
                    .map(f64::from),
            );
            repair_effect = repair_effect.max((neutral - base.rgb).abs().max_element());
            signed_hdr[0] |= neutral.min_element() < 0.;
            signed_hdr[1] |= neutral.max_element() > 1.;
            let roll = scalar_roll.apply(neutral).unwrap();
            let graded = scalar_stack.apply_rgb(roll, position).unwrap();
            grade_effect = grade_effect.max((graded - roll).abs().max_element());
            for (output, rgb) in expected.iter_mut().zip([base.rgb, neutral, roll, graded]) {
                output.push([rgb.x, rgb.y, rgb.z, 0.]);
            }
        }
        assert_eq!(signed_hdr, [true, true]);
        assert!(
            repair_effect > 0.01 && grade_effect > 0.01 && correction_effect > 0.01,
            "fixture must distinguish repairs, grading and correction"
        );
        let mut work = Vec::new();
        for (root, expected) in [
            photo.unrepaired.clone(),
            photo.neutral.clone(),
            photo.baseline.clone(),
            photo.graded.clone(),
        ]
        .into_iter()
        .zip(expected)
        {
            let mut counts = Vec::new();
            for tile in [tile, [region.width, region.height]] {
                let (actual, count) = evaluate(&queue, &context, root.clone(), region, tile);
                counts.push(count);
                assert_eq!(actual.len(), expected.len());
                for (actual, expected) in actual.iter().zip(&expected) {
                    assert!(actual.iter().all(|v| v.is_finite()));
                    assert_eq!(actual[3] as f64, expected[3]);
                    for c in 0..3 {
                        assert!(
                            (actual[c] as f64 - expected[c]).abs()
                                < 2e-5
                                    + 2e-5
                                        * expected[..3]
                                            .iter()
                                            .copied()
                                            .map(f64::abs)
                                            .fold(0., f64::max),
                            "{settings:?}: {actual:?} vs {expected:?}"
                        );
                    }
                }
            }
            work.push(counts);
        }
        assert_eq!(
            work[0][0],
            u64::from(region.width.div_ceil(tile[0])) * u64::from(region.height.div_ceil(tile[1])),
            "correction, interpretation and working conversion share one pass per tile"
        );
        let grading = input.grade().unwrap().for_grid(0);
        let doubled = pointwise(
            photo.neutral.clone(),
            Function {
                code: r#"
fn double(p: vec4f, pos: vec2f) -> vec4f {
    return vec4f(p.rgb * 2., p.w);
}
"#
                .into(),
                symbol: "double",
                bindings: vec![],
            },
        );
        let changed = grading.compose(doubled).unwrap();
        let actual = evaluate(&queue, &context, changed, region, tile).0;
        let neutral = evaluate(&queue, &context, photo.neutral, region, tile).0;
        let mut insertion_effect = 0_f64;
        let original = evaluate(&queue, &context, photo.graded, region, tile).0;
        for (i, (actual, neutral)) in actual.iter().zip(neutral).enumerate() {
            let position = SourcePoint([
                f64::from(region.x + i as u32 % region.width) + 0.5,
                f64::from(region.y + i as u32 / region.width) + 0.5,
            ]);
            let rgb = DVec3::new(neutral[0] as f64, neutral[1] as f64, neutral[2] as f64) * 2.;
            let expected = scalar_stack
                .apply_rgb(scalar_roll.apply(rgb).unwrap(), position)
                .unwrap();
            let actual = DVec3::new(actual[0] as f64, actual[1] as f64, actual[2] as f64);
            assert!(
                (actual - expected).abs().max_element()
                    < 2e-5 + 2e-5 * expected.abs().max_element(),
                "{actual:?} != {expected:?}"
            );
            insertion_effect = insertion_effect.max(
                (actual
                    - DVec3::new(
                        original[i][0] as f64,
                        original[i][1] as f64,
                        original[i][2] as f64,
                    ))
                .abs()
                .max_element(),
            );
        }
        assert!(
            insertion_effect > 0.01,
            "an inserted component cannot be skipped by the original-cell implementation"
        );
    }
}

#[test]
fn keeping_a_neutral_image_does_not_retain_its_downstream_grade() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let area = SourceRegion::from([11, 17, 3, 2]);
    let pipeline = Arc::new(
        AuthoredPhotograph::new(
            &device.limits(),
            InputSettings::Digital {},
            Default::default(),
            crate::grade::GradingSnapshot::new(vec![]).unwrap(),
            glam::DMat3::IDENTITY,
            area,
        )
        .unwrap(),
    );
    let grade = Arc::downgrade(pipeline.grade_shared().unwrap());
    let input = AuthoredPhotograph::from(pipeline);
    let pixels = vec![[0.25, 0.5, 1.5, 0.]; 6];
    let photo = PhotographTaps::new(
        source(Arc::new(CameraLight { area, pixels })),
        None,
        &input,
        glam::DMat3::IDENTITY,
    )
    .unwrap();
    let neutral = photo.neutral.clone();
    drop(photo);
    drop(input);
    assert!(
        grade.upgrade().is_none(),
        "a source-side image must not own the downstream photographic recipe"
    );
    let actual = evaluate(&queue, renderer.evaluation(), neutral, area, [17, 13]).0;
    for pixel in actual {
        for (actual, expected) in pixel.into_iter().zip([0.25, 0.5, 1.5, 0.]) {
            assert!((actual - expected).abs() < 1e-6);
        }
    }
}

#[test]
fn branched_neutral_graphs_keep_correction_and_charge_each_resident_buffer_once() {
    let (device, _, _) = crate::photographic::test_support::render_context();
    let area: crate::geometry::SourceRegion = [0, 0, 64, 64].into();
    let values = vec![[0.3, 0.4, 0.5, 0.]; 64 * 64];
    let source = || {
        ProcessingSource::new_continuous(
            &device,
            &values,
            glam::DMat3::IDENTITY,
            Some(
                crate::photographic::camera::SourceGeometry::new([0, 0, 64, 64], [64; 2]).unwrap(),
            ),
        )
        .unwrap()
    };
    let camera = source();
    let field = Arc::new(
        GpuFlatField::new(
            &device,
            Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    [0, 0, 64, 64],
                    [2, 2],
                    vec![glam::DVec3::splat(1.2); 4],
                )
                .unwrap(),
            ),
        )
        .unwrap(),
    );
    let mut input = AuthoredPhotograph::new(
        &device.limits(),
        crate::processing::InputSettings::Digital {},
        Default::default(),
        crate::grade::GradingSnapshot::new(Vec::new()).unwrap(),
        glam::DMat3::IDENTITY,
        area,
    )
    .unwrap()
    .with_flat_field(Some(field.clone()));
    input.repairs = vec![Repair {
        id: RepairId(1),
        origin: RepairOrigin::Manual,
        mask: RepairMask::new([20, 20], [3, 3], vec![true; 9]).unwrap(),
        offset: [16, 0],
    }];
    let graph = |camera: &ProcessingSource| {
        authoring::PhotographTaps::from_resident_fixture(
            camera,
            &input,
            crate::photographic::raster::Raster::region(area, [64; 2]),
        )
        .unwrap()
    };
    let first = graph(&camera);
    assert_eq!(first.neutral.inputs().len(), 2);
    assert!(authoring::has_correction(&first.neutral, Some(&field)));
    assert!(!authoring::has_correction(&first.neutral, None));
    assert_eq!(
        input_transform(&first.neutral).unwrap().as_ref(),
        input.source_transform()
    );
    let alias = graph(&camera);
    let support = RepairMask::new([30, 30], [2, 2], vec![true; 4]).unwrap();
    let shared = crate::photographic::stages::healing::operation::compose_images(
        first.neutral.clone(),
        vec![(support.clone(), alias.unrepaired)],
    )
    .unwrap();
    assert!(
        shared
            .ancestors()
            .filter(|node| node.operation_as::<ResidentCamera>().is_some())
            .count()
            > 1,
        "the charge control must include distinct nodes over one allocation"
    );
    assert_eq!(
        authoring::resident_camera_bytes(&shared),
        camera.input.size()
    );
    let second = source();
    let mixed = crate::photographic::stages::healing::operation::compose_images(
        first.neutral.clone(),
        vec![(support, graph(&second).unrepaired)],
    )
    .unwrap();
    assert_eq!(
        authoring::resident_camera_bytes(&mixed),
        camera.input.size() + second.input.size()
    );

    let other_field = Arc::new(
        GpuFlatField::new(
            &device,
            Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    [0, 0, 64, 64],
                    [2, 2],
                    vec![glam::DVec3::splat(1.3); 4],
                )
                .unwrap(),
            ),
        )
        .unwrap(),
    );
    let different = input.clone().with_flat_field(Some(other_field.clone()));
    let other = authoring::PhotographTaps::from_resident_fixture(
        &camera,
        &different,
        crate::photographic::raster::Raster::region(area, [64; 2]),
    )
    .unwrap();
    let conflicting = crate::photographic::stages::healing::operation::compose_images(
        shared,
        vec![(
            RepairMask::new([30, 30], [2, 2], vec![true; 4]).unwrap(),
            other.unrepaired,
        )],
    )
    .unwrap();
    assert!(
        !authoring::has_correction(&conflicting, Some(&field)),
        "a matching first camera cannot hide a differently corrected branch"
    );
    assert!(!authoring::has_correction(&conflicting, Some(&other_field)));
}
