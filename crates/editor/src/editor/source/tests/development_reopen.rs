use super::*;
use crate::{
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
    let id = opened.photos[0].id;
    let facts =
        crate::photo_acquisition::PhotoFacts::new(crate::capture::FileKey::new(raw.path()), None);
    let photos = crate::photo_acquisition::Photos {
        captures: crate::capture::CaptureLoader::new().provider(None),
    };
    let key = pollster::block_on(photos.source_key(&facts)).unwrap();
    let area = crate::geometry::SourceRegion::from(key.area());
    opened.photo_mut(id).unwrap().crop = Some(crate::crop::Crop::from_region(
        [area.x + 8, area.y + 8, 24, 16].into(),
    ));
    assert!(matches!(
        opened.image_recipe(id, facts.uncorrected_source().unwrap()),
        Err(Error::UnusableSample(
            "photo orientation has not been acquired"
        ))
    ));
    let composition = opened
        .image_recipe_from_source(
            opened.photo(id).unwrap(),
            facts.uncorrected_source().unwrap(),
            None,
            facts.initial_orientation(),
        )
        .unwrap()
        .composition;
    assert_eq!(composition.size(), [16, 24]);

    opened.photo_mut(id).unwrap().orientation = Some(Default::default());
    let recipe = opened
        .image_recipe(id, facts.uncorrected_source().unwrap())
        .unwrap();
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
    let id = document.project.photos[0].id;
    let layers = document
        .project
        .photo_mut(id)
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
    let baseline = LoadedCapture::open(&path).unwrap();
    let pixels = camera_cells(&baseline);
    assert!(
        pixels
            .iter()
            .any(|pixel| pixel[..3].iter().all(|v| *v > 0.))
    );
    let previous = baseline.info().transforms.as_shot.unwrap();
    drop((baseline, document));
    // Only the declared as-shot neutral changes; sensor samples and camera profile are identical.
    std::fs::remove_file(&path).unwrap();
    std::fs::copy(changed.path(), &path).unwrap();
    let current_default = LoadedCapture::open(&path).unwrap();
    assert_eq!(
        current_default.raw().header().colour.capture_balance(),
        Some([4., 1., 2.])
    );
    assert_ne!(current_default.info().transforms.as_shot.unwrap(), previous);
    assert_eq!(
        camera_cells(&current_default),
        pixels,
        "viewing WB cannot scale camera light"
    );
    let opened = Document::open(&project_path).unwrap();
    assert!(!opened.dirty());
    assert_eq!(
        opened.project.photo(id).unwrap().grade_snapshot().layers()[0]
            .grade
            .wb
            .warmth,
        0.125
    );
    let loader = capture_loading::CaptureLoader::new();
    let scan = crate::editor::prepare_photo(&opened, id, &loader, None);
    assert_eq!(*scan.key().capture_info().unwrap(), current_default.info());
    assert_eq!(
        camera_cells(scan.inputs().first()),
        camera_cells(&current_default)
    );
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
    let id = document.project.photos[0].id;
    document.project.input = InputSettings::Digital {};
    let scope: DocumentScope = document.into();
    let ev = 1.25;
    scope
        .accepted()
        .exposure_slot(id)
        .set(ReferenceExposure::Recorded(ev))
        .unwrap();
    let loader = capture_loading::CaptureLoader::new();
    let load = |scope: &DocumentScope| {
        pollster::block_on(acquire(&scope.accepted(), id, loader.provider(None)).unwrap()).unwrap()
    };
    let first = load(&scope);
    assert_eq!(
        first
            .inputs()
            .first()
            .raw()
            .header()
            .colour
            .capture_balance(),
        Some([2., 1., 3.])
    );
    let original_matrix = first.transforms().as_shot.unwrap();
    assert_eq!(first.key(), &scope.accepted().source_key(id).unwrap());

    let path = directory.path().join("roll.antitone");
    scope.capture().save(&path, Save::New).unwrap();
    let wire: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(wire.get("development_metadata").is_none());
    assert_eq!(wire["photos"][0]["source"]["starting_ev"], ev);

    drop((first, scope));
    loader.close();
    std::fs::remove_file(&raw).unwrap();
    std::fs::copy(updated.path(), &raw).unwrap();
    let reopened: DocumentScope = Document::open(&path).unwrap().into();
    let loader = capture_loading::CaptureLoader::new();
    let second = crate::editor::prepare_photo(&reopened.accepted(), id, &loader, None);
    assert_eq!(
        second
            .inputs()
            .first()
            .raw()
            .header()
            .colour
            .capture_balance(),
        Some([4., 1., 2.])
    );
    assert_ne!(second.transforms().as_shot.unwrap(), original_matrix);
    assert_eq!(
        reopened.accepted().exposure_slot(id).get(),
        Some(&ReferenceExposure::Recorded(ev))
    );
    let recipe = reopened.accepted().image_recipe(id).unwrap();
    let (_, matrix) = recipe.neutral.processing_transform().unwrap();
    assert_eq!(
        matrix.matrix(),
        second.transforms().as_shot.unwrap() * ev.exp2()
    );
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
    let id = document.project.photos[0].id;
    let ev = 0.75;
    document
        .exposure_slot(id)
        .set(ReferenceExposure::Recorded(ev))
        .unwrap();
    let original_matrix = document.known_info(id).unwrap().transforms.as_shot.unwrap();
    let path = dir.path().join("roll.antitone");
    document.save(&path, Save::New).unwrap();
    let wire: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(wire["photos"][0]["source"].get("white_balance").is_none());
    assert!(wire["photos"][0]["source"].get("camera_to_ap1").is_none());

    std::fs::remove_file(&raw).unwrap();
    let missing = Document::open(&path).unwrap();
    assert!(missing.image_recipe(id).is_err());
    std::fs::copy(updated.path(), &raw).unwrap();
    let reopened: DocumentScope = Document::open(&path).unwrap().into();

    let loader = capture_loading::CaptureLoader::new();
    let acquired = crate::editor::prepare_photo(&reopened.accepted(), id, &loader, None);
    let preview = reopened.accepted().image_recipe(id).unwrap();
    let current_matrix = acquired.transforms().as_shot.unwrap();
    assert_ne!(original_matrix, current_matrix);
    assert_eq!(
        preview.neutral.processing_transform().unwrap().1.matrix(),
        current_matrix * ev.exp2()
    );

    let project = Project::load(&path).unwrap();
    let export = project
        .image_recipe_for_capture(id, acquired.inputs().first().as_ref(), None)
        .unwrap();
    assert_eq!(
        export.neutral.processing_transform().unwrap().1.matrix(),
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
    let photo_id = document.project.photos[0].id;
    let reference_id = document.project.photos[1].id;
    let actual = document.fixture_area(photo_id);
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(actual, [2, 2], vec![DVec3::splat(1.1); 4])
            .unwrap(),
    );
    let settings = FlatFieldSettings::new(
        document
            .project
            .photo(reference_id)
            .unwrap()
            .source
            .file_name()
            .unwrap(),
        map.clone(),
    );
    *document.project.input.flat_field_mut().unwrap() = Some(settings);
    document
        .project
        .remove_from_filmstrip(reference_id)
        .unwrap();
    document.project.input.film_baseline_mut().unwrap().exposure = 0.375;
    let recorded = document.project.photo(photo_id).unwrap().clone();
    let path = directory.path().join("map.antitone");
    document.save(&path, Save::New).unwrap();
    std::fs::remove_file(reference).unwrap();
    let opened = Document::open(&path).unwrap();
    assert!(!opened.dirty());
    assert_eq!(opened.project.photo(photo_id).unwrap(), &recorded);
    assert_eq!(opened.project.input.film_baseline().exposure, 0.375);
    assert_eq!(opened.project.input.flat_field().unwrap().map, map);
    assert!(opened.project.photo(reference_id).is_err());
}

#[test]
fn cold_preparation_and_export_acquire_captures_on_both_backends() {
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
            let id = document.project.photos[0].id;
            let expected = document.known_info(id).unwrap();
            assert_eq!(
                crate::raw::capture::Decode::new(&path).unwrap().uses_sdk(),
                sdk,
                "the fixture must exercise the named decoder"
            );
            let record = document.project.photo_mut(id).unwrap();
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
                let field = FlatFieldSettings::new(
                    document
                        .project
                        .photo(id)
                        .unwrap()
                        .source
                        .file_name()
                        .unwrap(),
                    map,
                );
                *document.project.input.flat_field_mut().unwrap() = Some(field);
            }
            let baseline = ReferenceExposure::Matched(StartingExposure {
                ev: 0.5,
                samples: 512,
                spread: 0.1,
            });
            if digital {
                document.exposure_slot(id).set(baseline.clone()).unwrap();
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
                reopened_project.photo(id).unwrap().source.starting_ev(),
                digital.then(|| baseline.ev())
            );
            let opened: DocumentScope = opened.into();
            let correction = Arc::new(crate::editor::correction::Cache::new(&device)).prepare(
                opened
                    .accepted()
                    .project
                    .input
                    .flat_field()
                    .map(|settings| &settings.map),
            );
            pollster::block_on(correction.clone().wait_until_ready()).unwrap();
            assert_eq!(correction.prepared().is_some(), !digital);
            let loader = capture_loading::CaptureLoader::new();
            let ready = crate::editor::prepare_photo(
                &opened.accepted(),
                id,
                &loader,
                Some(opened.cache.clone()),
            );
            assert!(matches!(
                ready.inputs().first().raw().samples(),
                crate::raw::capture::Samples::Mosaic { pattern, .. } if pattern.period() == 2
            ));
            let context = Context {
                pixels: ready,
                reference: opened.accepted().exposure_slot(id).get().cloned(),
                correction,
            };
            assert_eq!(context.pixels.key().capture_info().unwrap(), &expected);
            if digital {
                assert_eq!(
                    context.reference,
                    Some(ReferenceExposure::Recorded(baseline.ev()))
                );
            }
            let capture = context.pixels.inputs().first();
            assert_eq!(context.pixels.area(), capture.area());
            let provider = loader.provider(None);
            let key = context.pixels.key().inputs().first().clone();
            assert!(
                pollster::block_on(provider.load_preview(key))
                    .unwrap()
                    .is_some()
            );
            let recipe = reopened_project
                .image_recipe_for_capture(id, capture, None)
                .unwrap();
            assert_eq!(recipe.composition.area(), context.pixels.area());
            let prepared_recipe = recipe
                .with_acquired_reference(&context.pixels, context.reference.as_ref())
                .unwrap();
            assert_eq!(
                prepared_recipe.neutral.starting_exposure(),
                context.reference.as_ref()
            );
            assert_eq!(
                prepared_recipe.neutral.source.correction(),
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
                    .calculation(&context.pixels, &prepared_recipe),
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
