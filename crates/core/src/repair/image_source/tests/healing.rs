use super::*;
use crate::{
    grade::GradingSnapshot,
    image_recipe::ImageRecipe,
    processing::{Calibration, InputPipeline},
    repair::{Repair, RepairId, RepairMask, RepairOrigin},
};

fn fixture() -> std::path::PathBuf {
    std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng")
}

fn pixels(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    context: &evaluation::Context,
    scan: &Arc<DevelopedSource>,
    recipe: &ImageRecipe,
    repair: &Repair,
) -> Vec<([u32; 2], [f32; 3])> {
    let field = recipe
        .neutral
        .correction()
        .cloned()
        .map(|map| Arc::new(GpuFlatField::new(device, map).unwrap()));
    let base = Source::from_recipe(field, context, queue, scan, recipe).unwrap();
    let healed =
        crate::photographic::stages::healing::operation::healing_image(base.image(), repair)
            .unwrap();
    let mut reader = Source::from_image(context, queue, healed).unwrap();
    let [x, y] = repair.mask.origin();
    let [width, height] = repair.mask.size();
    let values = reader
        .read(
            SourceRegion {
                x,
                y,
                width,
                height,
            },
            None,
            &|| false,
        )
        .unwrap()
        .unwrap();
    repair
        .mask
        .selected_points()
        .map(|point| {
            (
                point,
                values[((point[1] - y) * width + point[0] - x) as usize],
            )
        })
        .collect()
}

#[test]
fn corrected_repair_evaluation_uses_the_ungraded_positive_with_black_and_hdr() {
    let scan = DevelopedSource::open_fixture(&fixture(), None).unwrap();
    let area = scan.area();
    let field = Arc::new(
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
    );
    let scan_field = Some(field);
    let calibration = Calibration {
        dmin: DVec3::splat(0.2),
    };
    let repair = Repair {
        id: RepairId(1),
        origin: RepairOrigin::Manual,
        // Independently include the authored dense and above-base patch centres.
        mask: RepairMask::new(
            [94, 30],
            [68, 68],
            (0..68 * 68)
                .map(|i| {
                    let (x, y) = (i % 68, i / 68);
                    (x < 3 && y < 3) || (x >= 65 && y >= 65)
                })
                .collect(),
        )
        .unwrap(),
        offset: [-45, 25],
    };
    let negative = crate::processing::NegativeInput {
        characteristic: crate::processing::Characteristic {
            gamma: 0.30,
            ..Default::default()
        },
        ..calibration.into()
    };
    let mut recipe = super::recipe(&scan, negative.into());
    recipe.neutral.set_correction(scan_field.clone());
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let pixels = |recipe| {
        pixels(
            &device,
            &queue,
            renderer.evaluation(),
            &scan,
            recipe,
            &repair,
        )
    };
    let result = pixels(&recipe);
    let mut graded = recipe.clone();
    graded.baseline.exposure = 3.;
    let mut layers = graded.grade.layers().to_vec();
    layers[0].grade.exposure = 2.;
    graded.grade = GradingSnapshot::new(layers).unwrap();
    assert_eq!(result, pixels(&graded));
    let mut interpreted = recipe.clone();
    let crate::image_recipe::SourceInput::Scan { interpretation, .. } =
        &mut interpreted.neutral.input
    else {
        panic!("negative fixture")
    };
    interpretation.characteristic.gamma = 1.2;
    let changed = pixels(&interpreted);
    assert!(
        result
            .iter()
            .zip(changed.iter())
            .any(|((_, a), (_, b))| (0..3).any(|c| (a[c] - b[c]).abs() > 1e-4))
    );
    let pipeline = InputPipeline::new(negative, scan.camera_to_ap1()).unwrap();
    let expected = crate::repair::evaluate(&repair, scan.area(), |p| {
        Ok(pipeline
            .apply(crate::flat_field::sample_camera_light(
                &scan,
                scan_field.as_deref(),
                [p[0], p[1]],
            )?)?
            .rgb
            .as_vec3()
            .to_array())
    })
    .unwrap();
    let expected = expected.pixels().collect::<Vec<_>>();
    assert_eq!(result.len(), expected.len());
    for ((point, actual), (reference_point, reference)) in result.iter().zip(expected) {
        assert_eq!(*point, reference_point);
        for channel in 0..3 {
            assert!(
                (actual[channel] - reference[channel]).abs()
                    < 2e-5 * reference[channel].abs().max(1.),
                "{point:?}: {actual:?} != {reference:?}"
            );
        }
    }
    let original = repair
        .mask
        .selected_points()
        .map(|p| {
            pipeline
                .apply(
                    crate::flat_field::sample_camera_light(
                        &scan,
                        scan_field.as_deref(),
                        [p[0], p[1]],
                    )
                    .unwrap(),
                )
                .unwrap()
                .rgb
                .as_vec3()
                .to_array()
        })
        .collect::<Vec<_>>();
    assert!(
        original.contains(&[0.; 3]),
        "the above-base patch maps to black"
    );
    assert!(original.iter().flatten().any(|v| *v > 1.));
}

#[test]
fn failed_graph_region_does_not_poison_an_independent_repair_demand() {
    use crate::repair::BaseImage;
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let scan = DevelopedSource::open_fixture(&fixture(), None).unwrap();
    let a = scan.area();
    let mut recipe = super::recipe(
        &scan,
        Calibration {
            dmin: DVec3::splat(0.8),
        }
        .into(),
    );
    recipe.repairs = [[a.x, a.y], [80, 80]]
        .into_iter()
        .enumerate()
        .map(|(index, origin)| Repair {
            id: RepairId(index as u64 + 1),
            origin: RepairOrigin::Manual,
            mask: RepairMask::new(origin, [3, 3], vec![true; 9]).unwrap(),
            offset: [30, 0],
        })
        .collect();
    let base = crate::repair::image_source::Source::from_recipe(
        None,
        renderer.evaluation(),
        &queue,
        &scan,
        &recipe,
    )
    .unwrap();
    let root = crate::photographic::stages::healing::operation::compose(
        base.image().clone(),
        &recipe.repairs,
    )
    .unwrap();
    let mut reader =
        crate::repair::image_source::Source::from_image(renderer.evaluation(), &queue, root)
            .unwrap();
    let failed = reader
        .read(
            SourceRegion {
                x: a.x,
                y: a.y,
                width: 3,
                height: 3,
            },
            None,
            &|| false,
        )
        .unwrap()
        .unwrap();
    let input = crate::scan::ImageSource::from_recipe(&scan, &recipe.neutral).unwrap();
    for (index, actual) in failed.iter().enumerate() {
        let expected = input
            .sample([a.x + index as u32 % 3, a.y + index as u32 / 3])
            .unwrap();
        for c in 0..3 {
            assert!((f64::from(actual[c]) - expected[c]).abs() < 2e-6);
        }
    }
    let values = reader
        .read(
            SourceRegion {
                x: 80,
                y: 80,
                width: 3,
                height: 3,
            },
            None,
            &|| false,
        )
        .unwrap()
        .unwrap();
    let input = crate::scan::ImageSource::from_recipe(&scan, &recipe.neutral).unwrap();
    let expected = crate::repair_source::evaluate(&input, &recipe.repairs[1])
        .unwrap()
        .pixels()
        .collect::<Vec<_>>();
    assert_eq!(values.len(), expected.len());
    for (actual, (_, expected)) in values.iter().zip(expected) {
        for c in 0..3 {
            assert!((actual[c] - expected[c]).abs() < 2e-5 * expected[c].abs().max(1.));
        }
    }
}

#[test]
fn healing_feedback_distinguishes_success_failure_and_cancellation_without_poisoning_composition() {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = evaluation::Context::new(&device, evaluation::CachePolicy { generated_bytes: 0 });
    let scan = DevelopedSource::open_fixture(&fixture(), Some([1.; 4])).unwrap();
    let recipe = recipe(&scan, InputSettings::Digital {});
    let mut original = Source::from_recipe(None, &context, &queue, &scan, &recipe).unwrap();
    let repair = |id, origin| Repair {
        id: RepairId(id),
        origin: RepairOrigin::Manual,
        mask: RepairMask::new(origin, [3, 3], vec![true; 9]).unwrap(),
        offset: [30, 0],
    };
    let failed = repair(1, [scan.area().x, scan.area().y]);
    let healthy = repair(2, [scan.area().x + 50, scan.area().y + 50]);
    assert_eq!(
        original.repair_succeeded(&healthy, &|| false).unwrap(),
        Some(true)
    );
    assert_eq!(
        original.repair_succeeded(&failed, &|| false).unwrap(),
        Some(false)
    );
    assert_eq!(original.repair_succeeded(&healthy, &|| true).unwrap(), None);

    let region = SourceRegion::from([scan.area().x, scan.area().y, 3, 3]);
    let expected = original.read(region, None, &|| false).unwrap().unwrap();
    let image = crate::photographic::stages::healing::operation::compose(
        original.image().clone(),
        &[failed, healthy],
    )
    .unwrap();
    let mut repaired = Source::from_image(&context, &queue, image).unwrap();
    assert_eq!(
        repaired.read(region, None, &|| false).unwrap().unwrap(),
        expected
    );
    assert_eq!(context.retained_bytes(), 0);
}
