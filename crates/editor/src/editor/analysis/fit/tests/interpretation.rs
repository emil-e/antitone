use super::*;

#[test]
fn cold_fit_acquires_unresolved_interpretations_before_computation_and_needs_no_loader_afterward() {
    use std::sync::atomic::Ordering;
    let (mut request, _directory, device, queue) = request();
    let paths: Vec<_> = request
        .document
        .project
        .source_ids()
        .map(|id| request.document.source_path(id).unwrap())
        .collect();
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document.import(&paths).unwrap();
    document.project.input = request.document.project.input.clone();
    let before = document.project.clone();
    for id in document.project.source_ids() {
        assert!(document.image_recipe(id).is_err());
    }
    document.spatial_metadata = Arc::new(testing::AuthoredRebate::Roll.metadata(&request.document));
    request.document = document;
    request.areas = approved(&request.document);
    let (loader, developments) = observed();
    let resources = Resources {
        sources: loader.provider(),
        sampling_inputs: Default::default(),
        initialization: Arc::default(),
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let fit = resources.fit(request.clone(), None).unwrap();
    assert_eq!(developments.load(Ordering::Relaxed), 2);
    assert_eq!(fit.request.document.project, before);
    for id in before.source_ids() {
        assert_eq!(
            fit.request
                .document
                .image_recipe(id)
                .unwrap()
                .neutral
                .binding
                .development()
                .white_balance,
            crate::source::UNITY_WB
        );
    }
    loader.close();
    assert!(
        resources.fit(request.clone(), None).is_err(),
        "without retained sample grids the closed loader must prevent a fresh acquisition"
    );
    let requests_before_fit = developments.load(Ordering::Relaxed);
    assert_eq!(
        requests_before_fit, 3,
        "the fresh fit attempted its first source before failing"
    );
    let outcome = pollster::block_on(fit.run(
        resources.classifier_drt(),
        crate::inference::semantic_wb(),
        Cancellation::default(),
        |_, _| {},
    ))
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

    assert_eq!(developments.load(Ordering::Relaxed), requests_before_fit);
    assert_eq!(request.document.project, before);
}

#[test]
fn acquired_rasters_establish_facts_before_matching_captured_region_evidence() {
    use std::sync::atomic::Ordering;
    let (mut request, _directory, device, queue) = request();
    let paths: Vec<_> = request
        .document
        .project
        .source_ids()
        .map(|id| request.document.source_path(id).unwrap())
        .collect();
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document.import(&paths).unwrap();
    document.project.input = request.document.project.input.clone();
    let before = document.project.clone();
    let initialization = Arc::new(crate::photo_acquisition::Initialization::default());
    let (loader, developments) = observed();
    let retained =
        crate::editor::source_sampling::SamplingInputs::for_document(&document, &initialization);
    let prepared = pollster::block_on(crate::editor::spatial::preparation::prepare(
        Arc::new(document.clone()),
        loader.provider(),
        retained.access(),
        initialization.clone(),
        Cancellation::default(),
        |_| {},
    ))
    .unwrap()
    .unwrap();
    document.spatial_metadata = Arc::new(prepared);
    assert!(
        document
            .image_recipe(document.project.sources[0].id)
            .is_err(),
        "the snapshot must not already contain the independently acquired initialization facts"
    );
    request.document = document;
    request.areas = approved(&request.document);
    loader.close();
    let resources = Resources {
        sources: loader.provider(),
        sampling_inputs: retained.access(),
        initialization,
        device: device.clone(),
        queue,
        renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
    };
    let mut fit = resources.fit(request.clone(), None).unwrap();
    assert_eq!(developments.load(Ordering::Relaxed), 2);
    let document = &mut Arc::make_mut(&mut fit.request).document;
    document.spatial_metadata = Arc::new(testing::AuthoredRebate::Roll.metadata(document));
    let outcome = pollster::block_on(fit.run(
        resources.classifier_drt(),
        crate::inference::semantic_wb(),
        Cancellation::default(),
        |_, _| {},
    ))
    .unwrap()
    .unwrap();
    assert_eq!(outcome.frames, 2);
    assert_eq!(request.document.project, before);
    assert_eq!(developments.load(Ordering::Relaxed), 2);
}

#[test]
fn fitting_uses_each_acquired_camera_mapping_across_development_modes_and_correction() {
    for (corrected, mixed_matrices) in [(false, false), (true, false), (false, true), (true, true)]
    {
        let (mut request, directory, device, queue) = request();
        let paths: Vec<_> = request
            .document
            .project
            .source_ids()
            .map(|id| request.document.source_path(id).unwrap())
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
        let scheduler = source_loading::SourceLoader::new();
        let sources = scheduler.provider(None);
        let sampling_inputs = scope.sampling_inputs.access();
        let mut acquired_matrices = Vec::new();
        for id in scope.project.source_ids() {
            let acquired = pollster::block_on(
                scope
                    .source_input(id)
                    .unwrap()
                    .source(sources.as_ref(), source_loading::Priority::Foreground),
            )
            .unwrap();
            let matrix = acquired.developed().camera_to_ap1();
            let samples = pollster::block_on(sampling_inputs.acquire(
                &scope.state,
                id,
                &scope.initialization,
                sources.as_ref(),
                &Cancellation::default(),
            ))
            .unwrap()
            .unwrap();
            assert_eq!(
                samples.key.development().white_balance,
                crate::source::UNITY_WB
            );
            assert_eq!(
                matrix,
                glam::DMat3::from_cols_array_2d(&samples.key.development().camera_to_ap1),
            );
            acquired_matrices.push(matrix);
            assert_eq!(
                &samples.key,
                &scope
                    .state
                    .source_key_with(id, &scope.initialization)
                    .unwrap()
            );
        }
        assert_eq!(acquired_matrices[0] != acquired_matrices[1], mixed_matrices);
        scope.state.capture_initialization(&scope.initialization);
        for (id, matrix) in scope.project.source_ids().zip(&acquired_matrices) {
            let resolved = scope.source_input(id).unwrap().development().unwrap();
            assert_eq!(
                glam::DMat3::from_cols_array_2d(&resolved.resolved().unwrap().camera_to_ap1),
                *matrix,
            );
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
            *scope.project.input.flat_field_mut().unwrap() = Some(
                crate::flat_field::FlatFieldSettings::new("reference.dng", map),
            );
        }
        request.document = scope.capture();
        request.document.spatial_metadata =
            Arc::new(testing::AuthoredRebate::Roll.metadata(&request.document));
        request.areas = approved(&request.document);
        let resources = Resources {
            sources,
            sampling_inputs,
            initialization: scope.initialization.clone(),
            device: device.clone(),
            queue,
            renderers: Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
        };
        let correction = input(&resources, &request);
        let before = request.document.project.clone();
        let fit = resources.fit(request.clone(), correction).unwrap();
        assert_eq!(fit.frames.len(), acquired_matrices.len());
        for (frame, matrix) in fit.frames.iter().zip(&acquired_matrices) {
            assert_eq!(frame.camera_to_ap1, *matrix);
        }
        let outcome = pollster::block_on(fit.run(
            resources.classifier_drt(),
            crate::inference::semantic_wb(),
            Cancellation::default(),
            |_, _| {},
        ))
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
        for (after, before) in outcome.project(&before).sources.iter().zip(&before.sources) {
            assert_eq!(
                (after.id, &after.path, after.orientation),
                (before.id, &before.path, before.orientation)
            );
        }
        scheduler.close();
        drop(directory);
    }
}
