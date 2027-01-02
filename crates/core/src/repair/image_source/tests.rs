use super::*;
use crate::scan::LoadedCapture;
mod healing;
use crate::processing::InputSettings;
use glam::{DMat3, DVec3};

fn recipe(scan: &LoadedCapture, input: InputSettings) -> crate::image_recipe::ImageRecipe {
    let mut project = crate::project::Project {
        input,
        ..Default::default()
    };
    let id = project
        .add_photo(crate::project::Photo::from_capture(scan.path().into()))
        .unwrap();
    let reference = (!project.input.is_negative())
        .then_some(crate::exposure_reference::ReferenceExposure::Recorded(0.));
    project
        .image_recipe_for_capture(id, scan, reference)
        .unwrap()
}

#[test]
fn repair_inputs_share_corrected_signed_hdr_and_negative_values_across_blocks_and_cache_policies() {
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let no_cache =
        evaluation::Context::new(&device, evaluation::CachePolicy { generated_bytes: 0 });
    let file = crate::raw::fixture::bayer_dng_with_camera(
        [260, 1000, 600],
        glam::DMat3::IDENTITY.to_cols_array(),
    );
    let scan = LoadedCapture::open(file.path()).unwrap();
    let area = scan.area();
    let field = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![
                DVec3::new(0.9, 1.1, 0.8),
                DVec3::new(1.2, 0.9, 1.1),
                DVec3::new(1., 1.2, 0.9),
                DVec3::new(0.8, 1., 1.2),
            ],
        )
        .unwrap(),
    );
    let scan_field = Some(field);
    let region = SourceRegion::from([area.x + 11, area.y + 13, 17, 9]);
    let needed: Vec<_> = (0..region.width * region.height)
        .map(|index| index % 3 != 0)
        .collect();

    for (input, ev) in [
        (InputSettings::Digital {}, 0.),
        (InputSettings::Digital {}, 8.),
        (
            crate::processing::Calibration {
                dmin: DVec3::splat(0.8),
            }
            .into(),
            0.,
        ),
    ] {
        let scan_field = if input.is_negative() {
            scan_field.clone()
        } else {
            None
        };
        let scan_reference = Some(crate::exposure_reference::ReferenceExposure::Matched(
            crate::exposure_reference::StartingExposure {
                ev,
                samples: 1024,
                spread: 0.,
            },
        ));
        let reference = crate::scan::ImageSource::new(
            &scan,
            &input,
            scan_reference.as_ref().map(|reference| reference.ev()),
            scan_field.clone(),
            renderer.evaluation(),
            &queue,
        )
        .unwrap();
        let uncorrected = crate::scan::ImageSource::new(
            &scan,
            &input,
            Some(ev),
            None,
            renderer.evaluation(),
            &queue,
        )
        .unwrap();
        let mut recipe = recipe(&scan, input.clone());
        recipe.neutral = crate::image_recipe::NeutralRecipe::new(
            crate::source_recipe::SourceRecipe::from_capture(&scan, scan_field.clone()),
            input.interpretation(),
            scan_reference,
        );
        let gpu_field = scan_field
            .clone()
            .map(|map| Arc::new(GpuFlatField::new(&device, map).unwrap()));
        let mut source =
            Source::from_recipe(gpu_field, renderer.evaluation(), &queue, &scan, &recipe).unwrap();
        let pixels = source
            .read(region, Some(&needed), &|| false)
            .unwrap()
            .unwrap();
        assert_eq!(pixels.len(), needed.len());
        let mut correction_difference: f64 = 0.;
        let mut signed = false;
        let mut hdr = false;

        for (index, pixel) in pixels.iter().enumerate() {
            if !needed[index] {
                assert_eq!(*pixel, [0.; 3]);
                continue;
            }
            let point = [
                region.x + index as u32 % region.width,
                region.y + index as u32 / region.width,
            ];
            let expected = reference.sample(point).unwrap();
            correction_difference = correction_difference.max(
                (expected - uncorrected.sample(point).unwrap())
                    .abs()
                    .max_element(),
            );
            signed |= expected.min_element() < 0.;
            hdr |= expected.max_element() > 1.;
            for channel in 0..3 {
                assert!(
                    (f64::from(pixel[channel]) - expected[channel]).abs()
                        < 2e-5 * expected.abs().max_element().max(1.),
                    "{input:?} {point:?}: {pixel:?} != {expected:?}"
                );
            }
        }
        assert!(
            (correction_difference > 1e-4) == input.is_negative(),
            "only scans have a field correction"
        );
        if !input.is_negative() {
            assert!(
                signed,
                "the camera profile must exercise signed working light"
            );
            if ev != 0. {
                assert!(hdr, "the captured exposure must exercise HDR light");
            }
        }

        let mask = crate::repair::RepairMask::new([region.x + 3, region.y + 2], [1, 1], vec![true])
            .unwrap();
        let mut local = neighbourhood::Neighbourhood::new(&mut source, &mask, area);
        assert_eq!(
            local
                .read(region, Some(&needed), &|| false)
                .unwrap()
                .unwrap(),
            pixels
        );
        for tile in [[3, 2], [5, 3]] {
            let blocks = crate::photographic::test_support::block_readback::read(
                source.context,
                &queue,
                source.image().clone(),
                crate::geometry::cell_region(region).unwrap(),
                tile,
            );
            let rgb = blocks.into_iter().map(|[r, g, b, _]| [r, g, b]).collect();
            assert_eq!(select(rgb, Some(&needed)).unwrap(), pixels);
        }
        source.context = &no_cache;
        assert_eq!(
            source
                .read(region, Some(&needed), &|| false)
                .unwrap()
                .unwrap(),
            pixels
        );
        assert!(source.read(region, None, &|| true).unwrap().is_none());
        assert_eq!(
            source
                .read(region, Some(&needed), &|| false)
                .unwrap()
                .unwrap(),
            pixels
        );
    }
    assert_eq!(no_cache.retained_bytes(), 0);
}

#[test]
fn repair_inputs_keep_masked_values_zero_and_dense_negatives_finite_independently_of_camera_scale()
{
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([0; 3]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let mut input = InputSettings::negative(crate::processing::Calibration {
        dmin: DVec3::splat(0.7),
    });
    if let InputSettings::Film {
        interpretation:
            crate::processing::FilmInterpretation::Negative {
                characteristic: crate::processing::Characteristic { gamma, .. },
                ..
            },
        ..
    } = &mut input
    {
        *gamma = 0.1;
    }
    let region = SourceRegion::from([scan.area().x + 16, scan.area().y + 16, 2, 2]);
    // The camera profile describes scanner sensitivities. Its overall scale must
    // not blow up the positive when the characteristic reaches its finite endpoint.
    let matrix = DMat3::from_diagonal(DVec3::splat(1e33));
    let scalar = crate::processing::InputPipeline::new(&input, DMat3::IDENTITY).unwrap();
    let endpoint = scalar.apply(DVec3::ZERO).unwrap().rgb;
    assert!(endpoint.min_element() > 65536.);
    let graph = crate::photographic::graph::authoring::PhotographTaps::authored_original(
        crate::photographic::camera::camera_source(&scan).unwrap(),
        None,
        crate::photographic::stages::interpretation::InputTransform::new(input, matrix).unwrap(),
        crate::photographic::stages::grading::Grading::new(
            &device.limits(),
            Default::default(),
            crate::grade::GradingSnapshot::new(vec![]).unwrap(),
            scan.area(),
        )
        .unwrap(),
        vec![],
        &Default::default(),
    )
    .unwrap();
    let mut source = Source::from_image(renderer.evaluation(), &queue, graph.neutral).unwrap();
    assert_eq!(
        source
            .read(region, Some(&[false; 4]), &|| false)
            .unwrap()
            .unwrap(),
        vec![[0.; 3]; 4]
    );
    let required = source.read(region, None, &|| false).unwrap().unwrap();
    assert_eq!(required.len(), 4);
    for value in required {
        let actual = DVec3::from_array(value.map(f64::from));
        assert!(
            (actual / endpoint - DVec3::ONE).abs().max_element() < 1e-5,
            "{actual} vs {endpoint}"
        );
    }
    assert_eq!(
        source
            .read(region, Some(&[false; 4]), &|| false)
            .unwrap()
            .unwrap(),
        vec![[0.; 3]; 4]
    );
}

#[test]
fn masked_nonfinite_authored_values_are_unused_but_required_values_reject() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([0; 3]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let input = InputSettings::negative(crate::processing::Calibration {
        dmin: DVec3::splat(0.7),
    });
    let mut source = Source::from_recipe(
        None,
        renderer.evaluation(),
        &queue,
        &scan,
        &recipe(&scan, input),
    )
    .unwrap();
    source.image = crate::evaluation::pointwise(
        source.image.clone(),
        crate::evaluation::Function::new(
            "fn overflow(p:vec4f, position:vec2f)->vec4f{return vec4f(p.rgb*1e35,p.w);}",
            "overflow",
        ),
    );
    let region = SourceRegion::from([scan.area().x + 16, scan.area().y + 16, 2, 2]);
    assert_eq!(
        source
            .read(region, Some(&[false; 4]), &|| false)
            .unwrap()
            .unwrap(),
        vec![[0.; 3]; 4]
    );
    assert!(matches!(
        source.read(region, Some(&[true, false, false, false]), &|| false),
        Err(Error::NumericalOverflow)
    ));
    let support =
        crate::repair::RepairMask::new([region.x, region.y], [2, 2], vec![true; 4]).unwrap();
    let mut source = neighbourhood::Neighbourhood::new(&mut source, &support, scan.area());
    assert_eq!(
        source
            .read(region, Some(&[false; 4]), &|| false)
            .unwrap()
            .unwrap(),
        vec![[0.; 3]; 4]
    );
    assert!(matches!(
        source.read(region, None, &|| false),
        Err(Error::NumericalOverflow)
    ));
    assert!(source.read(region, None, &|| true).unwrap().is_none());
    assert_eq!(
        source
            .read(region, Some(&[false; 4]), &|| false)
            .unwrap()
            .unwrap(),
        vec![[0.; 3]; 4]
    );
}

#[test]
fn repair_inputs_accept_developed_zero_and_native_white() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([0, 65535, 600]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let region = SourceRegion::from([scan.area().x + 16, scan.area().y + 16, 8, 8]);
    let camera = crate::scan::CameraReference::new(&scan, renderer.evaluation(), &queue)
        .unwrap()
        .sample([region.x, region.y])
        .unwrap();
    assert_eq!(camera.x, 0.);
    assert_eq!(camera.y, 1.);
    let recipe = recipe(&scan, InputSettings::Digital {});
    let mut source =
        Source::from_recipe(None, renderer.evaluation(), &queue, &scan, &recipe).unwrap();
    let pixels = source.read(region, None, &|| false).unwrap().unwrap();
    assert_eq!(pixels.len(), 64);
    assert!(pixels.iter().flatten().all(|value| value.is_finite()));
}

#[test]
fn donor_search_reads_original_unrepaired_neutral_not_repaired_or_graded_output() {
    use crate::repair::{Repair, RepairId, RepairMask, RepairOrigin};
    let (device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::dng_fixture::Fixture {
        side: 192,
        bits: 16,
        ramp: true,
        marker: Some((70, 90, 60000)),
        ..Default::default()
    }
    .write();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let mut recipe = recipe(&scan, InputSettings::Digital {});
    recipe.neutral.interpretation = crate::image_recipe::Interpretation::Digital {
        reference: Some(crate::exposure_reference::ReferenceExposure::Recorded(2.)),
    };
    recipe.baseline.exposure = 1.;
    let mut layers = recipe.grade.layers().to_vec();
    layers[0].grade.exposure = 1.;
    recipe.grade = crate::grade::GradingSnapshot::new(layers).unwrap();
    recipe.repairs = vec![Repair {
        id: RepairId(1),
        origin: RepairOrigin::Manual,
        mask: RepairMask::new([66, 86], [9, 9], vec![true; 81]).unwrap(),
        offset: [40, 0],
    }];
    let recipe_reference = recipe.neutral.starting_exposure().cloned();
    let mut recipe = recipe.with_acquired_reference(&scan, None).unwrap();
    assert_eq!(
        recipe.neutral.starting_exposure().cloned(),
        recipe_reference
    );
    let region = SourceRegion::from([66, 86, 9, 9]);
    use crate::photographic::graph::composition::{
        Finish, Measurements, graded, original_repaired, original_unrepaired,
    };

    let light = crate::photographic::camera::camera_source(&scan).unwrap();
    let original = original_unrepaired(light.clone(), None, &recipe).unwrap();
    let read = |image| {
        Source::from_image(renderer.evaluation(), &queue, image)
            .unwrap()
            .read(region, None, &|| false)
            .unwrap()
            .unwrap()
    };
    let mut search =
        Source::from_recipe(None, renderer.evaluation(), &queue, &scan, &recipe).unwrap();
    assert_eq!(
        search.image().domain().grid,
        evaluation::Grid::axis_aligned([0.; 2], [1.; 2])
    );
    assert!(search.image().same_definition(&original));
    let scene = graded(
        &device.limits(),
        Measurements::Original(recipe.neutral.source.original(&scan, None).unwrap()),
        None,
        &recipe,
        Finish::SampleGrid,
    )
    .unwrap();
    assert!(
        scene
            .ancestors()
            .any(|node| node.same_definition(search.image())),
        "donor search must see the actual input to healing"
    );
    let searched = search.read(region, None, &|| false).unwrap().unwrap();
    assert_eq!(searched, read(original));
    let repaired = read(original_repaired(light.clone(), None, &recipe).unwrap());
    let graded = read(scene);
    let different = |a: &Vec<[f32; 3]>, b: &Vec<[f32; 3]>| {
        a.iter()
            .zip(b)
            .any(|(a, b)| (0..3).any(|c| (a[c] - b[c]).abs() > 1e-4))
    };
    assert!(
        different(&searched, &repaired),
        "the defect fixture must distinguish the repaired tap"
    );
    assert!(
        different(&repaired, &graded),
        "the grade must distinguish the downstream tap"
    );

    // A previously accepted but unsolvable repair cannot prevent searching its unrepaired input.
    recipe.repairs[0].mask =
        RepairMask::new([scan.area().x, scan.area().y], [3, 3], vec![true; 9]).unwrap();
    recipe.repairs[0].offset = [30, 0];
    let edge = SourceRegion::from([scan.area().x, scan.area().y, 3, 3]);
    let values = Source::from_recipe(None, renderer.evaluation(), &queue, &scan, &recipe)
        .unwrap()
        .read(edge, None, &|| false)
        .unwrap()
        .unwrap();
    assert_eq!(values.len(), 9);
    assert!(values.iter().flatten().all(|value| value.is_finite()));
    let repaired = original_repaired(light, None, &recipe).unwrap();
    let fallback = Source::from_image(renderer.evaluation(), &queue, repaired)
        .unwrap()
        .read(edge, None, &|| false)
        .unwrap()
        .unwrap();
    assert_eq!(
        fallback, values,
        "failed healing preserves the unrepaired search input"
    );
}
