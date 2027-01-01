use super::*;
use crate::project::Photo;
use tempfile::TempDir;

fn region(bounds: [f64; 4]) -> Region {
    Region::from_picture(
        &PictureGeometry {
            size: [128, 96],
            angle: 0.,
            sides: bounds.map(Some),
        },
        [13, 29, 1280, 1920].into(),
        [true; 4],
    )
    .unwrap()
}

fn fixture() -> (TempDir, Project, Metadata, Vec<Input>) {
    let dir = tempfile::tempdir().unwrap();
    let mut project = Project::default();
    let mut sources = vec![];
    for i in 0..3 {
        let path = dir.path().join(format!("source-{i}.raw"));
        std::fs::write(&path, [i as u8; 16]).unwrap();
        let area = [13, 29, 1280, 1920];
        let id = project
            .add_photo(Photo {
                orientation: Some(Default::default()),
                ..Photo::from_capture(path.clone())
            })
            .unwrap();
        let observation = region([16., 112., 12., 84.]);
        let sampling = SamplingAreas::new(&crate::scan_regions::Areas {
            opening: Some(
                crate::coverage::Coverage::rectangle(area.into())
                    .corners()
                    .map(|p| p.0),
            ),
            picture: observation.physical_quad(),
            opening_shared: true,
            ..Default::default()
        });
        sources.push(SourceRegions {
            input: Input {
                photo: id,
                source: Inputs::Capture(path),
                area,
                correction: None,
            },
            observation: Some(observation.clone()),
            picture: Some(observation),
            film: None,
            holder_opening: None,
            sampling,
            material: None,
        });
    }
    let inputs = sources.iter().map(|s| s.input.clone()).collect();
    let common_size = CommonSize::fit(&sources);
    let metadata = Metadata {
        version: VERSION,
        roll: Some(RollRegions {
            sources,
            common_size,
        }),
    };
    metadata.validate().unwrap();
    (dir, project, metadata, inputs)
}

#[test]
fn every_source_can_be_clipped_while_different_observations_establish_common_axes() {
    let (_dir, project, mut metadata, mut inputs) = fixture();
    let roll = metadata.roll.as_mut().unwrap();
    // Only this scan contributes a height. Its sensor covers a wider area in a different basis.
    inputs[1].area = [5, 18, 1472, 1984];
    roll.sources[1].input.area = inputs[1].area;
    for (source, side) in roll.sources.iter_mut().zip([2, 0, 3]) {
        let observation = source.observation.as_mut().unwrap();
        observation.boundaries[side] = Boundary::CameraClipped;
        source.picture = Some(observation.clone());
        assert!(observation.physical_quad().is_none());
    }
    roll.common_size = CommonSize::fit(&roll.sources);
    assert_eq!(roll.common_size.extent, [Some(960.), Some(1440.)]);
    assert_eq!(roll.common_size.observations[0].len(), 2);
    assert_eq!(roll.common_size.observations[1].len(), 1);
    metadata.validate().unwrap();
    assert_eq!(metadata.matching(&project, &inputs), metadata);
    for source in metadata.sources() {
        let crop = source
            .picture
            .as_ref()
            .unwrap()
            .visible_crop(source.input.area.into(), &[])
            .unwrap();
        crop.region(source.input.area.into()).unwrap();
    }
}

#[test]
fn a_size_hypothesis_records_only_the_measured_donors_used_for_its_median() {
    let (_dir, _, mut metadata, _) = fixture();
    let roll = metadata.roll.as_mut().unwrap();
    roll.sources[1].observation = Some(region([16., 110., 12., 84.]));
    let [widths, heights] = CommonSize::measurements(&roll.sources);
    roll.common_size = CommonSize::from_measurements(&[&widths[..2], &heights[..]]);
    assert_eq!(roll.common_size.extent, [Some(950.), Some(1440.)]);
    assert_eq!(roll.common_size.observations[0].len(), 2);
    metadata.validate().unwrap();

    let roll = metadata.roll.as_mut().unwrap();
    roll.common_size.extent[0] = Some(960.);
    assert!(
        metadata.validate().is_err(),
        "another plausible size still needs the correct donors"
    );
}

#[test]
fn all_tops_clipped_leave_height_unknown_without_discarding_visible_picture_or_width() {
    let (_dir, _, mut metadata, _) = fixture();
    let roll = metadata.roll.as_mut().unwrap();
    for source in &mut roll.sources {
        source.observation.as_mut().unwrap().boundaries[2] = Boundary::CameraClipped;
        source.picture = source.observation.clone();
    }
    roll.common_size = CommonSize::fit(&roll.sources);
    assert_eq!(roll.common_size.extent, [Some(960.), None]);
    assert!(roll.common_size.observations[1].is_empty());
    metadata.validate().unwrap();
    let picture = metadata.sources()[0].picture.as_ref().unwrap();
    let crop = picture
        .visible_crop([13, 29, 1280, 1920].into(), &[])
        .unwrap();
    assert_eq!(
        crop.region([13, 29, 1280, 1920].into()).unwrap(),
        SourceRegion::from([173, 29, 960, 1680])
    );
    let mut unknown = picture.clone();
    unknown.boundaries[2] = Boundary::Unknown;
    assert!(
        unknown
            .visible_crop([13, 29, 1280, 1920].into(), &[])
            .is_err(),
        "unknown is not proof of camera clipping"
    );
}

#[test]
fn common_size_is_a_median_of_measurements_not_a_consumer_or_inference_feedback_loop() {
    let (_dir, _, mut metadata, _) = fixture();
    let roll = metadata.roll.as_mut().unwrap();
    for (source, right) in roll.sources.iter_mut().zip([110., 112., 116.]) {
        source.observation = Some(region([16., right, 12., 84.]));
        let mut inferred = region([10., 120., 8., 88.]);
        inferred.boundaries[1] = Boundary::Inferred {
            plane: inferred.boundaries[1].plane().unwrap(),
        };
        source.picture = Some(inferred);
    }
    roll.common_size = CommonSize::fit(&roll.sources);
    assert_eq!(roll.common_size.extent, [Some(960.), Some(1440.)]);
    roll.sources.reverse();
    assert_eq!(CommonSize::fit(&roll.sources), roll.common_size);
    metadata.validate().unwrap();
    let source = &mut metadata.roll.as_mut().unwrap().sources[0];
    source.observation = source.picture.clone();
    assert!(metadata.validate().is_err());
}

#[test]
fn source_plane_conversion_preserves_rotated_unequal_scale_extents_and_nonzero_origin() {
    let active = SourceRegion::from([13, 29, 1280, 1920]);
    for angle in [-1.25_f64, 0.375, 1.] {
        let frame = PictureGeometry {
            size: [128, 96],
            angle,
            sides: [16., 112., 12., 84.].map(Some),
        };
        let region = Region::from_picture(&frame, active, [true; 4]).unwrap();
        let quad = region.physical_quad().unwrap();
        for (a, b) in quad.iter().zip(frame.frame(active).unwrap()) {
            assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1e-8);
        }
        let (s, c) = angle.to_radians().sin_cos();
        assert!(
            (region.measured_extent(active, 0).unwrap() - 96. * (10. * c).hypot(20. * s)).abs()
                < 1e-8
        );
        assert!(
            (region.measured_extent(active, 1).unwrap() - 72. * (10. * s).hypot(20. * c)).abs()
                < 1e-8
        );
        let crop = region.visible_crop(active, &[]).unwrap();
        crop.region(active).unwrap();
        for point in crop.coverage().unwrap().corners() {
            for [a, b, c] in region.boundaries.iter().filter_map(Boundary::plane) {
                assert!(a * point.0[0] + b * point.0[1] >= c - 1e-7);
            }
        }
    }
}

#[test]
fn rotated_unequal_scale_opposite_only_observations_keep_both_transformed_source_axes() {
    let active = SourceRegion::from([13, 29, 1280, 1920]);
    for angle in [-3.25_f64, 4.75] {
        let (s, c) = angle.to_radians().sin_cos();
        for axis in 0..2 {
            let frame = PictureGeometry {
                size: [128, 96],
                angle,
                sides: std::array::from_fn(|side| {
                    (usize::from(side >= 2) == axis).then_some([16., 112., 12., 84.][side])
                }),
            };
            let observed = Region::from_picture(&frame, active, [true; 4]).unwrap();
            assert!(observed.physical_quad().is_none());
            let expected = if axis == 0 {
                96. * (10. * c).hypot(20. * s)
            } else {
                72. * (10. * s).hypot(20. * c)
            };
            assert!((observed.measured_extent(active, axis).unwrap() - expected).abs() < 1e-8);
            assert!(observed.measured_extent(active, 1 - axis).is_none());
        }
    }
}

#[test]
fn invalid_or_crossed_geometry_never_becomes_available_coverage() {
    for plane in [
        [0., 0., 1.],
        [1., 0., f64::NAN],
        [-1., 0., -1.],
        [2., 0., 1.],
    ] {
        let mut bad = region([16., 112., 12., 84.]);
        bad.boundaries[0] = Boundary::Measured { plane };
        assert!(bad.validate().is_err());
    }
    let mut crossed = region([16., 112., 12., 84.]);
    crossed.boundaries[0] = Boundary::Measured {
        plane: [1., 0., 1200.],
    };
    assert!(crossed.validate().is_err());
    assert!(
        crossed
            .visible_crop([13, 29, 1280, 1920].into(), &[])
            .is_err()
    );
    let valid = region([16., 112., 12., 84.]);
    assert!(
        valid
            .visible_crop([13, 29, 1280, 1920].into(), &[[1., 0., 2000.]])
            .is_err()
    );
}

#[test]
fn compatibility_uses_source_locators_and_measurement_basis_not_grade_order_or_crop() {
    let (_dir, mut project, metadata, mut inputs) = fixture();
    project.photos.reverse();
    let layers = project
        .photo_mut(inputs[0].photo)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 1.)
        .unwrap();
    project.photo_mut(inputs[0].photo).unwrap().crop =
        Some(Crop::from_region([173, 269, 960, 1440].into()));
    inputs.reverse();
    assert_eq!(metadata.matching(&project, &inputs), metadata);
    inputs[0].correction = Some([1; 32]);
    assert!(metadata.matching(&project, &inputs).roll.is_none());
    inputs[0].correction = None;
    inputs[0].source = inputs[0]
        .source
        .map(|path| path.with_file_name("other-source.raw"));
    assert!(metadata.matching(&project, &inputs).roll.is_none());
}

#[test]
fn composite_compatibility_keeps_every_input_order_and_nested_grouping() {
    use crate::project::Source;

    let (_dir, mut project, mut metadata, mut inputs) = fixture();
    let capture = |name: &str| Source::capture(PathBuf::from(name));
    let source = Source::Rgb {
        inputs: Box::new([
            capture("red.raw"),
            capture("green.raw"),
            Source::Rgb {
                inputs: Box::new([
                    capture("blue-red.raw"),
                    capture("blue-green.raw"),
                    capture("blue-blue.raw"),
                ]),
            },
        ]),
    };
    inputs[0].source = source.inputs(|capture| capture.path.clone());
    project.photo_mut(inputs[0].photo).unwrap().source = source;
    metadata.roll.as_mut().unwrap().sources[0].input = inputs[0].clone();
    assert_eq!(metadata.matching(&project, &inputs), metadata);

    let mut changed = inputs.clone();
    let Inputs::Rgb(children) = &mut changed[0].source else {
        unreachable!()
    };
    children.swap(1, 2);
    assert!(metadata.matching(&project, &changed).roll.is_none());

    let mut changed = inputs.clone();
    let Inputs::Rgb(children) = &mut changed[0].source else {
        unreachable!()
    };
    let Inputs::Rgb(nested) = &mut children[2] else {
        unreachable!()
    };
    nested[2] = Inputs::Capture("replacement.raw".into());
    assert!(metadata.matching(&project, &changed).roll.is_none());

    let mut changed = inputs.clone();
    changed[0].source = Inputs::Capture("red.raw".into());
    assert!(metadata.matching(&project, &changed).roll.is_none());

    let encoded = serde_json::to_string(&metadata).unwrap();
    assert_eq!(
        serde_json::from_str::<Metadata>(&encoded).unwrap(),
        metadata
    );
}

#[test]
fn off_camera_lines_cannot_be_forged_into_reusable_dimensions() {
    let (_dir, _, mut outside, _) = fixture();
    let roll = outside.roll.as_mut().unwrap();
    roll.sources[0].observation.as_mut().unwrap().boundaries[0] = Boundary::Measured {
        plane: [1., 0., -100.],
    };
    roll.common_size = CommonSize::fit(&roll.sources);
    assert!(
        outside.validate().is_err(),
        "an off-camera line cannot be a measured dimension donor"
    );
}

#[test]
fn source_conversion_roundoff_does_not_remove_whole_pixels_or_swallow_real_insets() {
    let active = SourceRegion::from([13, 29, 1280, 1920]);
    let exact = region([16., 112., 12., 84.]);
    assert_eq!(exact.visible_crop(active, &[]).unwrap().size, [960, 1440]);
    let mut shifted = exact;
    let Boundary::Measured { plane } = &mut shifted.boundaries[0] else {
        unreachable!()
    };
    plane[2] += 1e-6;
    let crop = shifted.visible_crop(active, &[]).unwrap();
    assert_eq!(
        crop.region(active).unwrap(),
        SourceRegion::from([174, 269, 959, 1440])
    );
}

#[test]
fn crop_uses_nominal_picture_even_when_film_holder_and_material_cover_less() {
    let (_dir, _, mut metadata, _) = fixture();
    let source = &mut metadata.roll.as_mut().unwrap().sources[0];
    source.film = Some(region([40., 70., 10., 60.]));
    source.holder_opening = Some(region([32., 96., 24., 72.]));
    source.material = Some(crate::scan_regions::Material {
        size: [128, 96],
        xs: vec![64],
        ys: vec![48],
        labels: "L".into(),
    });
    let nominal = crate::auto_crop::propose_spatial(source).unwrap();
    assert_eq!(
        nominal.region(source.input.area.into()).unwrap(),
        SourceRegion::from([173, 269, 960, 1440])
    );
    assert_eq!(
        source.picture_sampling(10.).unwrap(),
        [[183., 279.], [1123., 279.], [1123., 1699.], [183., 1699.]]
    );
    assert_eq!(source.observation, source.picture);
}

#[test]
fn a_roll_cannot_be_reused_or_published_with_missing_extra_or_ambiguous_inputs() {
    let (_dir, mut project, metadata, mut inputs) = fixture();
    let mut store = Store::restored(metadata.clone());
    let saved = store.ready();
    let mut reject = |project: &Project, inputs: &[Input]| {
        assert!(store.snapshot(project, inputs).roll.is_none());
        let request = store.begin().unwrap();
        assert!(
            !store
                .publish(request, metadata.clone(), project, inputs)
                .unwrap()
        );
    };

    let mut ambiguous = inputs.clone();
    ambiguous[1] = ambiguous[0].clone();
    reject(&project, &ambiguous);
    reject(&project, &inputs[..2]);

    let mut changed = inputs.clone();
    changed[1].area[0] += 1;
    reject(&project, &changed);

    let removed = project.photos.pop().unwrap();
    reject(&project, &inputs[..2]);
    reject(&project, &inputs);
    let mut replacement = removed.clone();
    replacement.id = PhotoId(100);
    project.photos.push(replacement);
    reject(&project, &inputs);
    project.photos[2] = removed;

    let mut extra = project.photos[0].clone();
    let crate::project::Source::Capture(capture) = &mut extra.source else {
        unreachable!()
    };
    capture.path = capture.path.with_file_name("new-source.raw");
    let capture_path = capture.path.clone();
    let photo = project.add_photo(extra).unwrap();
    reject(&project, &inputs); // New frame is not known yet.
    inputs.push(Input {
        photo,
        source: Inputs::Capture(capture_path),
        ..inputs[0].clone()
    });
    reject(&project, &inputs);
    assert!(std::sync::Arc::ptr_eq(&store.ready(), &saved));
}

#[test]
fn an_empty_reply_cannot_replace_the_ready_roll_and_old_versions_are_not_restored() {
    let (_dir, project, mut metadata, inputs) = fixture();
    let mut store = Store::restored(metadata.clone());
    let request = store.begin().unwrap();
    assert!(
        !store
            .publish(request, Metadata::default(), &project, &inputs)
            .unwrap()
    );
    assert_eq!(store.snapshot(&project, &inputs), metadata);

    metadata.version = VERSION - 1;
    assert!(Store::restored(metadata).ready().roll.is_none());
}

#[test]
fn store_rejects_retired_and_foreign_requests_and_snapshots_survive_later_publication() {
    let (_dir, project, metadata, inputs) = fixture();
    let accepted = project.clone();
    let mut store = Store::default();
    let old = store.begin().unwrap();
    assert!(
        store.snapshot(&project, &inputs).roll.is_none(),
        "pending work does not produce ready regions"
    );
    let current = store.begin().unwrap();
    assert!(
        !store
            .publish(old, metadata.clone(), &project, &inputs)
            .unwrap()
    );
    assert!(
        store
            .publish(current, metadata.clone(), &project, &inputs)
            .unwrap()
    );
    let saved = store.snapshot(&project, &inputs);
    let mut later = metadata.clone();
    later.roll.as_mut().unwrap().sources[0].picture = None;
    let request = store.begin().unwrap();
    assert!(
        store
            .publish(request, later.clone(), &project, &inputs)
            .unwrap()
    );
    assert_eq!(saved, metadata);
    assert_eq!(store.snapshot(&project, &inputs), later);
    assert_eq!(
        project, accepted,
        "derived publication never touches accepted state or its equality"
    );
    let foreign = store.begin().unwrap();
    let mut another = Store::default();
    another.begin().unwrap();
    assert!(
        !another
            .publish(foreign, metadata.clone(), &project, &inputs)
            .unwrap()
    );
    let cancelled = store.begin().unwrap();
    store.cancel();
    assert!(
        !store
            .publish(cancelled, metadata.clone(), &project, &inputs)
            .unwrap()
    );
    let retired = store.begin().unwrap();
    store.close();
    assert!(!store.publish(retired, metadata, &project, &inputs).unwrap());
    assert!(store.begin().is_none());
    assert_eq!(
        saved.sources().len(),
        inputs.len(),
        "retiring publication does not invalidate captured data"
    );
}
