use super::*;

fn uninspected(request: &Request) -> Document {
    let mut document = Document::default();
    for source in &request.document.project.photos {
        assert_eq!(document.register(source.clone()).unwrap(), source.id);
    }
    document.project.input = request.document.project.input.clone();
    document
}

#[test]
fn cold_fit_acquires_capture_facts_before_computation_and_needs_no_loader_afterward() {
    use std::sync::atomic::Ordering;
    let (mut request, _directory, device, queue) = request();
    let expected = request.document.clone();
    let mut document = uninspected(&request);
    let before = document.project.clone();
    for id in document.project.photo_ids() {
        assert!(document.image_recipe(id).is_err());
    }
    document.spatial_metadata = Arc::new(testing::AuthoredRebate::Roll.metadata(&request.document));
    request.document = document;
    let (loader, loads) = observed();
    let resources = Resources {
        captures: loader.provider(),
        sampling_inputs: Default::default(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let fit = resources.fit(request.clone(), None).unwrap();
    assert_eq!(loads.load(Ordering::Relaxed), 2);
    assert_eq!(fit.capture.request.document.project, before);
    for id in before.photo_ids() {
        assert_eq!(
            fit.capture
                .request
                .document
                .image_recipe(id)
                .unwrap()
                .neutral
                .source
                .transforms(),
            &expected.known_info(id).unwrap().transforms
        );
    }
    loader.close();
    assert!(
        resources.fit(request.clone(), None).is_err(),
        "without retained sample grids the closed loader must prevent a fresh acquisition"
    );
    let requests_before_fit = loads.load(Ordering::Relaxed);
    assert_eq!(
        requests_before_fit, 3,
        "the fresh fit attempted its first source before failing"
    );
    let outcome = pollster::block_on(fit.run_for_test(Cancellation::default(), |_, _| {}))
        .unwrap()
        .unwrap();
    assert_eq!(outcome.frames, 2);
    assert!(
        outcome
            .grade
            .calibration
            .dmin
            .to_array()
            .iter()
            .all(|value| (value - 3000. / 4031.).abs() <= 2. / 65535.)
    );

    assert_eq!(loads.load(Ordering::Relaxed), requests_before_fit);
    assert_eq!(request.document.project, before);
}

#[test]
fn acquired_rasters_establish_facts_before_matching_captured_region_evidence() {
    use std::sync::atomic::Ordering;
    let (mut request, _directory, device, queue) = request();
    let mut document = uninspected(&request);
    let before = document.project.clone();
    let (loader, loads) = observed();
    assert!(document.known_info(document.project.photos[0].id).is_err());
    let retained = crate::editor::source_sampling::SamplingInputs::fixture(&document);
    let prepared = pollster::block_on(crate::editor::spatial::preparation::prepare(
        Arc::new(document.clone()),
        loader.provider(),
        retained.access(),
        Cancellation::default(),
        |_| {},
    ))
    .unwrap()
    .unwrap();
    document.spatial_metadata = Arc::new(prepared);
    assert!(document.image_recipe(document.project.photos[0].id).is_ok());
    assert_eq!(document.project, before);
    request.document = document;
    request.areas = approved(&request.document);
    loader.close();
    let resources = Resources {
        captures: loader.provider(),
        sampling_inputs: retained.access(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let mut fit = resources.fit(request.clone(), None).unwrap();
    assert_eq!(loads.load(Ordering::Relaxed), 2);
    let document = &mut Arc::make_mut(&mut fit.capture.request).document;
    document.spatial_metadata = Arc::new(testing::AuthoredRebate::Roll.metadata(document));
    let outcome = pollster::block_on(fit.run_for_test(Cancellation::default(), |_, _| {}))
        .unwrap()
        .unwrap();
    assert_eq!(outcome.frames, 2);
    assert_eq!(request.document.project, before);
    assert_eq!(loads.load(Ordering::Relaxed), 2);
}

#[test]
fn fitting_uses_each_acquired_camera_mapping_across_capture_whites_and_correction() {
    for (corrected, mixed_matrices) in [(false, false), (true, false), (false, true), (true, true)]
    {
        let (mut request, directory, device, queue) = request();
        let paths: Vec<_> = request
            .document
            .project
            .photo_ids()
            .map(|id| request.document.capture_path(id).unwrap())
            .collect();
        let mut bytes = std::fs::read(&paths[1]).unwrap();
        let ifd = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        let count = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().unwrap()) as usize;
        let neutral = (0..count)
            .map(|index| ifd + 2 + index * 12)
            .find(|entry| {
                u16::from_le_bytes(bytes[*entry..*entry + 2].try_into().unwrap()) == 50728
            })
            .expect("authored AsShotNeutral tag");
        let offset =
            u32::from_le_bytes(bytes[neutral + 8..neutral + 12].try_into().unwrap()) as usize;
        for (index, gain) in [2u32, 1, 3].into_iter().enumerate() {
            bytes[offset + index * 8..offset + index * 8 + 4].copy_from_slice(&1u32.to_le_bytes());
            bytes[offset + index * 8 + 4..offset + index * 8 + 8]
                .copy_from_slice(&gain.to_le_bytes());
        }
        if mixed_matrices {
            let matrix = (0..count)
                .map(|index| ifd + 2 + index * 12)
                .find(|entry| {
                    u16::from_le_bytes(bytes[*entry..*entry + 2].try_into().unwrap()) == 50721
                })
                .expect("authored ColorMatrix1 tag");
            assert_eq!(
                u16::from_le_bytes(bytes[matrix + 2..matrix + 4].try_into().unwrap()),
                10
            );
            assert_eq!(
                u32::from_le_bytes(bytes[matrix + 4..matrix + 8].try_into().unwrap()),
                9
            );
            let offset =
                u32::from_le_bytes(bytes[matrix + 8..matrix + 12].try_into().unwrap()) as usize;
            let numerator = i32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
            let denominator = i32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().unwrap());
            // Perturb the declared XYZ-to-camera red response without changing camera codes.
            bytes[offset..offset + 4]
                .copy_from_slice(&(numerator + denominator / 10).to_le_bytes());
        }
        std::fs::write(&paths[1], bytes).unwrap();
        let mut document = Document::default();
        document.import(&paths[..1]).unwrap();
        document.project.input = InputSettings::Digital {};
        document.import(&paths[1..]).unwrap();

        document.project.input = request.document.project.input.clone();
        let mut scope: DocumentScope = document.into();
        let scheduler = capture_loading::CaptureLoader::new();
        let captures = scheduler.provider(None);
        let retained = crate::editor::source_sampling::SamplingInputs::fixture(&scope.accepted());
        let sampling_inputs = retained.access();
        let document = scope.accepted();
        let mut acquired_bases = Vec::new();
        for id in document.project.photo_ids() {
            let photo = pollster::block_on(
                crate::editor::source::acquire(&document, id, captures.clone()).unwrap(),
            )
            .unwrap();
            let basis = crate::source_recipe::SourceRecipe::from_key(photo.key()).scan_basis();
            let samples = pollster::block_on(sampling_inputs.acquire(
                &document,
                id,
                captures.clone(),
                &Cancellation::default(),
            ))
            .unwrap()
            .unwrap();
            assert_eq!(samples.key.info(), photo.info());
            assert_eq!(basis, samples.scan_basis);
            acquired_bases.push(basis);
            assert_eq!(&samples.key, &document.source_key(id).unwrap());
        }
        assert_eq!(
            acquired_bases[0].matrix() != acquired_bases[1].matrix(),
            mixed_matrices
        );
        for (id, basis) in document.project.photo_ids().zip(&acquired_bases) {
            let resolved = document.known_info(id).unwrap();
            assert_eq!(resolved.transforms.unity, basis.matrix());
        }
        if corrected {
            let map = Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    [0, 0, 512, 512],
                    [2, 2],
                    vec![glam::DVec3::splat(1.05); 4],
                )
                .unwrap(),
            );
            *scope.fixture().project.input.flat_field_mut().unwrap() = Some(
                crate::flat_field::FlatFieldSettings::new("reference.dng", map),
            );
        }
        request.document = scope.capture();
        request.document.spatial_metadata =
            Arc::new(testing::AuthoredRebate::Roll.metadata(&request.document));
        request.areas = approved(&request.document);
        let resources = Resources {
            captures,
            sampling_inputs,
            device: device.clone(),
            queue,
            renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        };
        let correction = input(&resources, &request);
        let before = request.document.project.clone();
        let fit = resources.fit(request.clone(), correction).unwrap();
        assert_eq!(fit.capture.frames.len(), acquired_bases.len());
        for (frame, basis) in fit.capture.frames.iter().zip(acquired_bases) {
            assert_eq!(frame.scan_basis, basis);
        }
        let outcome = pollster::block_on(fit.run_for_test(Cancellation::default(), |_, _| {}))
            .unwrap()
            .unwrap();
        assert_eq!(outcome.frames, 2);
        let gain = if corrected { 1.05 } else { 1. };
        assert!(
            outcome
                .grade
                .calibration
                .dmin
                .to_array()
                .iter()
                .all(|value| (value - (3000. / 4031.) * gain).abs() <= (2. / 65535.) * gain)
        );
        assert_eq!(request.document.project, before);
        for (after, before) in outcome.project(&before).photos.iter().zip(&before.photos) {
            assert_eq!(
                (after.id, &after.source, after.orientation),
                (before.id, &before.source, before.orientation)
            );
        }
        scheduler.close();
        drop(directory);
    }
}
