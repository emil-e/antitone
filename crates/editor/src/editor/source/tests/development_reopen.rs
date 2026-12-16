use super::*;
use crate::{
    editor::Correction,
    exposure_metadata::{Entry, Metadata},
    exposure_reference::{ReferenceExposure, StartingExposure},
    flat_field::FlatFieldSettings,
    processing::{Calibration, InputSettings},
    project::{Project, Save},
    sony_fixture,
};
use glam::DVec3;

#[test]
fn cold_uninspected_recipe_requires_header_orientation_unless_an_edit_supplies_it() {
    let raw = sony_fixture::source_oriented(sony_fixture::Order::Little, vec![], false, false, 6);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let mut document = Document::default();
    document
        .import_with_progress(&[raw.path().into()], &Default::default(), |_, _| {})
        .unwrap();
    document.save(&path, Save::New).unwrap();
    let mut opened = Project::load(&path).unwrap();
    let id = opened.sources[0].id;
    let row = opened.source(id).unwrap();
    let mode = crate::photo_acquisition::development_request(&opened.input).mode;
    let capture = crate::development_metadata::Capture::for_source(
        row,
        raw.path(),
        mode,
        &Default::default(),
    );
    let development =
        pollster::block_on(capture.acquire(&crate::source::SourceLoader::new())).unwrap();
    let area = crate::geometry::SourceRegion::from(development.layout.active_area);
    opened.source_mut(id).unwrap().crop = Some(crate::crop::Crop::from_region(
        [area.x + 8, area.y + 8, 24, 16].into(),
    ));
    assert!(matches!(
        opened.image_recipe(id, capture.binding().unwrap()),
        Err(Error::UnusableSample(
            "photo orientation has not been acquired"
        ))
    ));
    let composition = opened
        .image_recipe_with_reference(
            opened.source(id).unwrap(),
            capture.binding().unwrap(),
            None,
            capture.initial_photo().and_then(|photo| photo.orientation),
        )
        .unwrap()
        .composition;
    assert_eq!(composition.size(), [16, 24]);

    opened.source_mut(id).unwrap().orientation = Some(Default::default());
    let recipe = opened.image_recipe(id, capture.binding().unwrap()).unwrap();
    assert_eq!(recipe.composition.size(), [24, 16]);
}

#[test]
fn cold_digital_reopen_uses_current_as_shot_wb_and_keeps_authored_wb() {
    let original =
        sony_fixture::source_with_as_shot(sony_fixture::Order::Little, vec![], [2, 1, 3]);
    let changed = sony_fixture::source_with_as_shot(sony_fixture::Order::Little, vec![], [4, 1, 2]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("source.arw");
    std::fs::copy(original.path(), &path).unwrap();
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document.import(std::slice::from_ref(&path)).unwrap();
    let id = document.project.sources[0].id;
    let layers = document
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| {
            layer.grade.wb.warmth = 0.125
        })
        .unwrap();
    let project_path = directory.path().join("accepted.antitone");
    document.save(&project_path, Save::New).unwrap();
    let baseline = DevelopedSource::open(&path, None).unwrap();
    let samples = |scan: &DevelopedSource| {
        let (width, height) = scan.dimensions().unwrap();
        (0..height)
            .flat_map(|y| (0..width).map(move |x| scan.pixel(x, y).unwrap()))
            .collect::<Vec<_>>()
    };
    let pixels = samples(&baseline);
    assert!(pixels.iter().any(|pixel| pixel.min_element() > 0.));
    // Only the declared as-shot neutral changes; sensor samples and camera profile are identical.
    std::fs::copy(changed.path(), &path).unwrap();
    let current_default = DevelopedSource::open(&path, None).unwrap();
    assert_eq!(current_default.white_balance(), [4., 1., 2., 1.]);
    assert_ne!(
        samples(&current_default),
        pixels,
        "the fixture must expose WB drift"
    );
    let opened = Document::open(&project_path).unwrap();
    assert!(!opened.dirty());
    assert_eq!(
        opened.project.source(id).unwrap().grade_snapshot().layers()[0]
            .grade
            .wb
            .warmth,
        0.125
    );
    let loader = source_loading::SourceLoader::new();
    let developed = Request {
        source: opened.source_input(id, &Default::default()).unwrap(),
        sources: None,
        correction: Default::default(),
    }
    .load(&loader, &|| false)
    .unwrap();
    let scan = developed.context.source.clone();
    assert_eq!(scan.white_balance(), current_default.white_balance());
    assert_eq!(samples(&scan), samples(&current_default));
    loader.close();
}

#[test]
fn alternate_wb_resolves_again_from_raw_on_reopen_without_remetering_digital() {
    let original =
        sony_fixture::source_with_as_shot(sony_fixture::Order::Little, vec![], [2, 1, 3]);
    let updated = sony_fixture::source_with_as_shot(sony_fixture::Order::Little, vec![], [4, 1, 2]);
    let directory = tempfile::tempdir().unwrap();
    let raw = directory.path().join("source.arw");
    std::fs::copy(original.path(), &raw).unwrap();
    let mut document = Document::default();
    document.import(std::slice::from_ref(&raw)).unwrap();
    let id = document.project.sources[0].id;
    document.project.input = InputSettings::Digital {};
    let scope: DocumentScope = document.into();
    let ev = 1.25;
    scope
        .exposure_slot(&scope.initialization, id)
        .set(ReferenceExposure::Recorded(ev))
        .unwrap();
    let loader = source_loading::SourceLoader::new();
    let load = |scope: &DocumentScope| {
        Request {
            source: scope.source_input(id).unwrap(),
            sources: None,
            correction: Default::default(),
        }
        .load(&loader, &|| false)
        .unwrap()
    };
    let first = load(&scope);
    assert_eq!(first.context.source.white_balance(), [2., 1., 3., 1.]);
    assert_eq!(
        first.record.development.mode,
        crate::source::DevelopmentWhiteBalance::AsShot
    );
    assert_eq!(&first.record.source, scope.project.source(id).unwrap());

    let path = directory.path().join("roll.antitone");
    scope.capture().save(&path, Save::New).unwrap();
    let wire: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(wire.get("development_metadata").is_none());
    assert_eq!(wire["sources"][0]["starting_ev"], ev);

    std::fs::copy(updated.path(), &raw).unwrap();
    let reopened: DocumentScope = Document::open(&path).unwrap().into();
    let second = load(&reopened);
    assert_eq!(second.context.source.white_balance(), [4., 1., 2., 1.]);
    assert_eq!(
        second.context.reference,
        Some(ReferenceExposure::Recorded(ev))
    );
    assert!(second.camera_proxy.is_none());
    let recipe = reopened.image_recipe(id).unwrap();
    let (_, matrix) = recipe.neutral.processing_transform().unwrap();
    assert_eq!(matrix, second.context.source.camera_to_ap1() * ev.exp2());
    assert!(!reopened.dirty());
    loader.close();
}

#[test]
fn cold_acquisition_uses_the_current_dng_matrix_for_preview_and_export() {
    let rgb = [8000, 16000, 24000];
    let original = crate::raw_fixture::bayer_dng_with_rgb(rgb);
    let updated = crate::raw_fixture::bayer_dng_with_camera(
        rgb,
        [2.4, -0.8, -0.3, -0.5, 1.4, 0.1, 0.1, -0.15, 1.2],
    );
    let dir = tempfile::tempdir().unwrap();
    let raw = dir.path().join("source.dng");
    std::fs::copy(original.path(), &raw).unwrap();
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document.import(std::slice::from_ref(&raw)).unwrap();
    let id = document.project.sources[0].id;
    let ev = 0.75;
    document.exposure_metadata = Arc::new(Metadata {
        entries: vec![Entry {
            source: id,
            reference: ReferenceExposure::Recorded(ev),
        }],
    });
    let original_matrix = DevelopedSource::open(&raw, None).unwrap().camera_to_ap1();
    let path = dir.path().join("roll.antitone");
    document.save(&path, Save::New).unwrap();
    let wire: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(wire["sources"][0].get("white_balance").is_none());
    assert!(wire["sources"][0].get("camera_to_ap1").is_none());

    std::fs::remove_file(&raw).unwrap();
    let missing = Document::open(&path).unwrap();
    assert!(missing.image_recipe(id).is_err());
    std::fs::copy(updated.path(), &raw).unwrap();
    let reopened: DocumentScope = Document::open(&path).unwrap().into();

    let loader = source_loading::SourceLoader::new();
    let acquired = Request {
        source: reopened.source_input(id).unwrap(),
        sources: None,
        correction: Default::default(),
    }
    .load(&loader, &|| false)
    .unwrap();
    let preview = reopened.image_recipe(id).unwrap();
    let current_matrix = acquired.context.source.camera_to_ap1();
    assert_ne!(original_matrix, current_matrix);
    assert_eq!(
        preview.neutral.processing_transform().unwrap().1,
        current_matrix * ev.exp2()
    );

    let project = Project::load(&path).unwrap();
    let export = project
        .image_recipe_for_native(id, &acquired.context.source, None)
        .unwrap();
    assert_eq!(
        export.neutral.processing_transform().unwrap().1,
        current_matrix * ev.exp2()
    );
    assert!(!reopened.dirty());
    loader.close();
}

#[test]
fn open_keeps_the_map_when_the_reference_is_unavailable() {
    let directory = tempfile::tempdir().unwrap();
    let photo = directory.path().join("photo.dng");
    let reference = directory.path().join("reference.dng");
    for path in [&photo, &reference] {
        std::fs::copy(fixture("patches.dng"), path).unwrap();
    }
    let mut document = Document::default();
    document.import(&[photo, reference.clone()]).unwrap();
    let photo_id = document.project.sources[0].id;
    let reference_id = document.project.sources[1].id;
    let actual = document.fixture_area(photo_id);
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(actual, [2, 2], vec![DVec3::splat(1.1); 4])
            .unwrap(),
    );
    let settings = FlatFieldSettings::new(
        document.project.source(reference_id).unwrap().path.clone(),
        map.clone(),
    );
    *document.project.input.flat_field_mut().unwrap() = Some(settings);
    document
        .project
        .remove_from_filmstrip(reference_id)
        .unwrap();
    document.project.input.film_baseline_mut().unwrap().exposure = 0.375;
    let recorded = document.project.source(photo_id).unwrap().clone();
    let path = directory.path().join("map.antitone");
    document.save(&path, Save::New).unwrap();
    std::fs::remove_file(reference).unwrap();
    let opened = Document::open(&path).unwrap();
    assert!(!opened.dirty());
    assert_eq!(opened.project.source(photo_id).unwrap(), &recorded);
    assert_eq!(opened.project.input.film_baseline().exposure, 0.375);
    assert_eq!(opened.project.input.flat_field().unwrap().map, map);
    assert!(opened.project.source(reference_id).is_err());
}

#[test]
fn cold_preparation_and_export_acquire_development_on_both_backends() {
    let source = sony_fixture::source_with_as_shot(sony_fixture::Order::Little, vec![], [2, 1, 3]);
    let source =
        crate::preview_fixture::append(source.path(), [32, 32], &[128; 32 * 32 * 3], true, Some(2));
    let (device, queue) = gpu();
    let display = crate::editor::display::DisplayFixture::for_device(&device);
    let renderer = display.renderer(&queue);
    let directory = tempfile::tempdir().unwrap();
    for (sdk, path) in [
        (false, source.path().to_owned()),
        (true, fixture("preview.dng")),
    ] {
        for digital in [false, true] {
            let mut document = Document::default();
            document.project.input = if digital {
                InputSettings::Digital {}
            } else {
                Calibration {
                    dmin: DVec3::splat(0.8),
                }
                .into()
            };
            document.import(std::slice::from_ref(&path)).unwrap();
            let id = document.project.sources[0].id;
            let expected_wb = document.development_metadata.entries[0]
                .development
                .white_balance;
            assert_eq!(
                crate::raw::RawFile::open(&path)
                    .unwrap()
                    .metadata()
                    .uses_sdk(),
                sdk,
                "the fixture must exercise the named decoder"
            );
            let record = document.project.source_mut(id).unwrap();
            let layers = record.adjustment_layers.as_mut().unwrap();
            layers
                .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.375)
                .unwrap();
            if !digital {
                document.project.input.film_baseline_mut().unwrap().exposure = 0.25;
                let area = document.fixture_area(id);
                let map = Arc::new(
                    crate::flat_field::FlatField::from_nodes(
                        area,
                        [2, 2],
                        vec![DVec3::splat(1.1); 4],
                    )
                    .unwrap(),
                );
                let field =
                    FlatFieldSettings::new(document.project.source(id).unwrap().path.clone(), map);
                *document.project.input.flat_field_mut().unwrap() = Some(field);
            }
            let baseline = ReferenceExposure::Matched(StartingExposure {
                ev: 0.5,
                samples: 512,
                spread: 0.1,
            });
            if digital {
                document.exposure_metadata = Arc::new(Metadata {
                    entries: vec![Entry {
                        source: id,
                        reference: baseline.clone(),
                    }],
                });
            }
            let project_path = directory
                .path()
                .join(format!("cold-{sdk}-{digital}.antitone"));
            let saved = document.save(&project_path, Save::New).unwrap();
            let reopened_project = Project::load(&project_path).unwrap();
            let opened = Document::open(&project_path).unwrap();
            assert!(!opened.dirty(), "opening metadata must not edit the grade");
            assert_eq!(opened.project, saved.project);
            assert_eq!(
                reopened_project.source(id).unwrap().starting_ev,
                digital.then(|| baseline.ev())
            );
            let opened: DocumentScope = opened.into();
            let correction =
                Correction::prepare(&device, opened.project.input.flat_field(), None).unwrap();
            assert_eq!(correction.is_some(), !digital);
            let loader = source_loading::SourceLoader::new();
            let physical = opened.source_input(id).unwrap();
            let developed = Request {
                source: physical,
                sources: Some(loader.provider(Some(opened.cache.clone()))),
                correction: correction.clone().into(),
            }
            .load(&loader, &|| false)
            .unwrap();
            let context = developed.context.clone();
            assert_eq!(
                context.source.layout().unwrap().active_area,
                document.fixture_area(id)
            );
            assert_eq!(context.source.white_balance(), expected_wb);
            if digital {
                assert_eq!(
                    developed.context.reference,
                    Some(ReferenceExposure::Recorded(baseline.ev()))
                );
            }
            let ready = developed.into_ready();
            assert_eq!(ready.area, context.source.area());
            let provider = loader.provider(None);
            assert!(
                pollster::block_on(provider.load_preview(ready.key()))
                    .unwrap()
                    .is_some()
            );
            let recipe = reopened_project
                .image_recipe_for_native(id, &ready.developed, None)
                .unwrap();
            assert_eq!(recipe.composition.area(), ready.area);
            let prepared_recipe = recipe
                .with_acquired_reference(&context.source, context.reference.as_ref())
                .unwrap();
            assert_eq!(prepared_recipe.neutral.reference, context.reference);
            assert_eq!(
                prepared_recipe.neutral.correction.as_ref(),
                context.correction.map()
            );
            assert!(prepared_recipe.repairs.is_empty());
            let composition = recipe.composition;
            let output = directory.path().join(format!("cold-{sdk}-{digital}.tif"));
            let plan =
                crate::export_fixture::Format::Tiff(crate::rendering::OutputTarget::Srgb).plan();
            let request = pollster::block_on(
                crate::gpu_export::PreparedExport::new(&renderer, plan)
                    .unwrap()
                    .calculation(&context.source, &prepared_recipe),
            )
            .unwrap();
            crate::gpu_export::write(
                display.evaluation(),
                &queue,
                request,
                &output,
                crate::export::Overwrite::Refuse,
            )
            .unwrap();
            let mut decoder =
                tiff::decoder::Decoder::new(std::fs::File::open(output).unwrap()).unwrap();
            assert_eq!(
                decoder.dimensions().unwrap(),
                (composition.size()[0], composition.size()[1])
            );
            assert!(matches!(
                decoder.read_image().unwrap(),
                tiff::decoder::DecodingResult::U16(_)
            ));
            loader.close();
        }
    }
}
