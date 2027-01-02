use super::*;
use crate::{
    color::Balance,
    grade::GradeSettings,
    repair::{RepairId, RepairMask, RepairOrigin},
    scan::LoadedCapture,
};

mod admission;

fn acquired_source(document: &Document, id: PhotoId) -> Arc<crate::scan::LoadedCapture> {
    let loader = crate::capture::CaptureLoader::new();
    let source = crate::editor::prepare_photo(document, id, &loader, None);
    let capture = source.inputs().first().clone();
    loader.close();
    capture
}

#[test]
fn antitone_and_legacy_json_projects_open_and_save_in_place() {
    for name in [
        "grade.antitone",
        "grade.ANTITONE",
        "grade.json",
        "grade.antitone.json",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(name);
        let mut document = Document::default().save(&path, Save::New).unwrap();
        assert_eq!(document.path.as_deref(), Some(path.as_path()));
        assert!(!document.dirty());
        document.project.input.film_baseline_mut().unwrap().exposure = 0.25;
        assert!(document.dirty());
        let saved = document.save(&path, Save::Replace).unwrap();
        let opened = Document::open(&path).unwrap();
        assert_eq!(opened.project, saved.project);
        assert_eq!(opened.path.as_deref(), Some(path.as_path()));
        assert!(!opened.dirty());
    }
}

#[test]
fn unsupported_project_suffixes_do_not_overwrite_the_destination() {
    let directory = tempfile::tempdir().unwrap();
    for name in ["grade", "photo.ARW", "photo.tiff"] {
        let path = directory.path().join(name);
        std::fs::write(&path, b"existing file").unwrap();
        assert!(Document::default().save(&path, Save::Replace).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"existing file");
    }
}

#[test]
fn uncalibrated_adjustment_stacks_are_durable_and_malformed_coverage_cannot_replace_saved_intent() {
    use crate::{
        adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
        geometry::SourcePoint,
        project::AdjustmentLayers,
    };
    let directory = tempfile::tempdir().unwrap();
    let mut document = Document::default();
    document
        .import(&[Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng")])
        .unwrap();
    assert!(!document.project.input.ready());
    let path = directory.path().join("layers.json");
    let mut document = document.save(&path, Save::New).unwrap();
    let id = document.project.photos[0].id;
    document.project.photo_mut(id).unwrap().adjustment_layers = Some(AdjustmentLayers::default());
    let mut document = document.save(&path, Save::Replace).unwrap();
    assert!(!document.dirty());
    document
        .project
        .photo_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap()
        .add(
            "Disabled identity".into(),
            AdjustmentLayer {
                mask: AdjustmentLayerCoverage::Linear {
                    start: SourcePoint([0., 0.]),
                    end: SourcePoint([900., 0.]),
                },
                grade: GradeSettings::default(),
                enabled: false,
                invert: false,
                strength: 1.,
            },
        )
        .unwrap();
    assert!(document.dirty());
    let before = document.project.clone();
    let saved = document.save(&path, Save::Replace).unwrap();
    assert!(!saved.dirty());
    assert_eq!(Document::open(&path).unwrap().project, before);
    let bytes = std::fs::read(&path).unwrap();
    let layers = document
        .project
        .photo_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    let edit = layers.edit(layers.records()[0].id, |layer| {
        layer.mask = AdjustmentLayerCoverage::Linear {
            start: SourcePoint([0., 0.]),
            end: SourcePoint([0., 0.]),
        };
    });
    assert!(edit.is_err());
    assert_eq!(document.project, before);
    document.save(&path, Save::Replace).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(Project::load(&path).unwrap(), before);
}

fn fixture(directory: &Path) -> Document {
    let mut document = Document::default();
    for name in ["one.ARW", "two.ARW"] {
        let path = directory.join(name);
        std::fs::write(&path, b"fixture source bytes").unwrap();
        document
            .register_fixture(
                Photo {
                    orientation: Some(Default::default()),
                    ..Photo::from_capture(path)
                },
                [0, 0, 900, 600],
            )
            .unwrap();
    }
    document
}

#[test]
fn a_working_project_captures_the_requested_photo_without_selection_or_a_viewer() {
    let directory = tempfile::tempdir().unwrap();
    let document = fixture(directory.path());
    let id = document.project.photos[1].id;
    let mut working = document.project.clone();
    working.input.film_baseline_mut().unwrap().exposure = 0.5;
    let layers = working
        .photo_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 1.25)
        .unwrap();
    working.photos.reverse();

    let recipe = document.image_recipe_in(&working, id).unwrap();
    drop(working);
    assert_eq!(recipe.baseline.exposure, 0.5);
    assert_eq!(recipe.grade.layers()[0].grade.exposure, 1.25);
    let accepted = document.image_recipe(id).unwrap();
    assert_eq!(recipe.neutral.source, accepted.neutral.source);
    assert_eq!(accepted.baseline.exposure, 0.);
    assert_eq!(accepted.grade.layers()[0].grade.exposure, 0.);
}

#[test]
fn one_capture_supports_unity_for_negative_and_as_shot_for_digital() {
    let original = std::fs::read(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("red-neutral.dng");
    std::fs::write(&path, super::super::tests::dng_with_red_as_shot(&original)).unwrap();
    let mut document = Document::default();
    document.import(std::slice::from_ref(&path)).unwrap();
    let id = document.project.photos[0].id;
    let key = document.capture_key(id).unwrap();
    let transforms = &key.info().transforms;
    let shot = transforms.as_shot.unwrap();
    assert_ne!(shot, transforms.unity);
    let negative = document.image_recipe(id).unwrap();
    assert_eq!(
        negative.neutral.processing_transform().unwrap().1,
        crate::processing::InputBasis::Capture {
            matrix: transforms.unity,
            acquisition: key.info().acquisition,
        }
    );

    document.project.input = crate::processing::InputSettings::Digital {};
    let scan = acquired_source(&document, id);
    assert_eq!(
        scan.raw().header().colour.capture_balance(),
        Some([2., 1., 1.])
    );
    assert_eq!(document.capture_key(id).unwrap(), key);
    let digital = document.image_recipe(id).unwrap();
    let gain = digital.neutral.starting_exposure().unwrap().ev().exp2();
    assert_eq!(
        digital.neutral.processing_transform().unwrap().1,
        crate::processing::InputBasis::from(shot * gain)
    );
}

#[test]
fn source_viewing_metadata_is_rebuilt_lazily_after_open_and_save_as() {
    use crate::raw::SourceWhiteBalance;
    let directory = tempfile::tempdir().unwrap();
    let raw_path = directory.path().join("red.dng");
    let original = std::fs::read(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    std::fs::write(
        &raw_path,
        super::super::tests::dng_with_red_as_shot(&original),
    )
    .unwrap();
    let mut document = Document::default();
    document
        .import_with_progress(&[raw_path], &Default::default(), |_, _| {})
        .unwrap();
    let document: crate::editor::document_scope::DocumentScope = document.into();
    let id = document.accepted().project.photos[0].id;
    assert!(document.accepted().known_info(id).is_err());
    let loader = crate::capture::CaptureLoader::new();
    let captures = loader.provider(Some(document.cache.clone()));
    document.accepted().inspect_fixture(id, captures.clone());
    let preview = document.source_preview(document.accepted().project.photo(id).unwrap());
    assert_ne!(
        preview.transform(SourceWhiteBalance::AsShot),
        preview.transform(SourceWhiteBalance::Daylight)
    );
    let project_directory = directory.path().join("projects");
    std::fs::create_dir(&project_directory).unwrap();
    let path = project_directory.join("first.antitone");
    let mut saved = document.capture().save(&path, Save::New).unwrap();
    // Exercise a loaded project's relative locator, not just imported absolute paths.
    saved.project.photo_mut(id).unwrap().source =
        crate::project::Source::capture(PathBuf::from("../red.dng"));
    saved.save(&path, Save::Replace).unwrap();
    let opened = Document::open(&path).unwrap();
    let other_directory = directory.path().join("elsewhere");
    std::fs::create_dir(&other_directory).unwrap();
    let other = opened
        .save(&other_directory.join("second.antitone"), Save::New)
        .unwrap();
    let reopened = Document::open(other.path.as_ref().unwrap()).unwrap();
    // Save As keeps the same registration. Inspecting either snapshot can
    // populate viewing metadata for both; reopening starts a new registration.
    let documents =
        [opened, other, reopened].map(crate::editor::document_scope::DocumentScope::from);
    for document in &documents {
        assert!(document.accepted().known_info(id).is_err());
        assert_eq!(
            document
                .source_preview(document.accepted().project.photo(id).unwrap())
                .transform(SourceWhiteBalance::AsShot),
            glam::DMat3::IDENTITY
        );
    }
    for document in documents {
        let accepted = document.accepted().project.clone();
        let loader = crate::capture::CaptureLoader::new();
        crate::editor::prepare_photo(
            &document.accepted(),
            id,
            &loader,
            Some(document.cache.clone()),
        );
        loader.close();
        let actual = document.source_preview(document.accepted().project.photo(id).unwrap());
        for white in [SourceWhiteBalance::Daylight, SourceWhiteBalance::AsShot] {
            assert_eq!(actual.transform(white), preview.transform(white));
        }
        assert_eq!(document.accepted().project, accepted);
        assert!(!document.dirty());
    }
}

#[test]
fn mixed_as_shot_wb_preserves_negative_and_a_common_unity_basis() {
    let original = std::fs::read(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.dng");
    let red = directory.path().join("red-neutral.dng");
    std::fs::write(&first, &original).unwrap();
    std::fs::write(&red, super::super::tests::dng_with_red_as_shot(&original)).unwrap();
    let mut document = Document::default();
    document.import(&[first, red]).unwrap();
    assert!(document.project.input.is_negative());
    assert_eq!(document.project.photos.len(), 2);
    let [a, b] = [0, 1].map(|index| acquired_source(&document, document.project.photos[index].id));
    assert_ne!(a.info().transforms.as_shot, b.info().transforms.as_shot);
    assert_eq!(a.info().transforms.unity, b.info().transforms.unity);
}

#[test]
fn switching_stage_keeps_ordered_photos_and_reimport_registers_new_records() {
    let original = std::fs::read(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.dng");
    let missing = directory.path().join("missing.dng");
    let removed = directory.path().join("removed.dng");
    std::fs::write(&first, &original).unwrap();
    std::fs::write(
        &missing,
        super::super::tests::dng_with_red_as_shot(&original),
    )
    .unwrap();
    std::fs::write(
        &removed,
        super::super::tests::dng_with_red_as_shot(&original),
    )
    .unwrap();
    let mut document = Document::default();
    document
        .import(&[first.clone(), missing.clone(), removed.clone()])
        .unwrap();
    let missing_id = document.find_photo(&missing).unwrap();
    let removed_id = document.find_photo(&removed).unwrap();
    document.project.remove_from_filmstrip(missing_id).unwrap();
    document.project.remove_from_filmstrip(removed_id).unwrap();
    std::fs::remove_file(&missing).unwrap();
    assert!(document.project.photo(missing_id).is_err());
    assert!(document.project.photo(removed_id).is_err());
    assert_eq!(document.project.photos.len(), 1);

    let mut editor = crate::editor::Editor::state();
    editor.document = document.into();
    let mut document = crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.request_input(crate::processing::InputSettings::Digital {}, cx)
        });
        app.read(|editor| editor.document.capture())
    });
    let active = document.project.photos[0].id;
    assert_eq!(
        acquired_source(&document, active).info(),
        LoadedCapture::open(&first).unwrap().info()
    );

    document.import(std::slice::from_ref(&removed)).unwrap();
    let readded = document.find_photo(&removed).unwrap();
    assert_ne!(readded, removed_id);
    assert!(document.project.contains_photo(readded));
    assert_eq!(
        document.fixture_area(readded),
        LoadedCapture::open(&removed).unwrap().info().area
    );
}

#[test]
fn input_switch_clears_correction_without_removing_independent_photos() {
    let original = std::fs::read(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let photo = directory.path().join("photo.dng");
    let reference = directory.path().join("reference.dng");
    std::fs::write(&photo, &original).unwrap();
    std::fs::write(
        &reference,
        super::super::tests::dng_with_red_as_shot(&original),
    )
    .unwrap();
    let mut document = Document::default();
    document.import(&[photo, reference.clone()]).unwrap();
    let ids = document.project.photo_ids().collect::<Vec<_>>();
    let record = document.project.photo(ids[1]).unwrap();
    let map = std::sync::Arc::new(
        crate::flat_field::FlatField::from_nodes(
            document.fixture_area(record.id),
            [2, 2],
            vec![glam::DVec3::ONE; 4],
        )
        .unwrap(),
    );
    let settings = crate::flat_field::FlatFieldSettings::new(reference, map);
    *document.project.input.flat_field_mut().unwrap() = Some(settings.clone());
    let photos = document.project.photos.clone();
    let mut editor = crate::editor::Editor::state();
    editor.document = document.into();
    crate::application::test_support::with_application(editor, |app| {
        for target in [
            crate::processing::InputSettings::Digital {},
            crate::processing::InputSettings::default(),
        ] {
            app.enter(|editor, cx| {
                editor.request_input(target.clone(), cx);
                if editor.dialogs.is_open() {
                    editor.dialogs.answer_for_test("Switch stage");
                }
            });
            app.run_until(std::time::Duration::from_secs(5), |editor| {
                editor.document.input_change.is_none()
            });
            app.read(|editor| {
                assert_eq!(editor.document.accepted().project.input, target);
                assert!(
                    editor
                        .document
                        .accepted()
                        .project
                        .input
                        .flat_field()
                        .is_none()
                );
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .photo_ids()
                        .collect::<Vec<_>>(),
                    ids
                );
                assert_eq!(editor.document.accepted().project.photos, photos);
            });
        }
    });
}

#[test]
fn cold_reopen_acquires_wb_for_the_saved_input() {
    let original = std::fs::read(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let raw_path = directory.path().join("red-neutral.dng");
    std::fs::write(
        &raw_path,
        super::super::tests::dng_with_red_as_shot(&original),
    )
    .unwrap();
    for (index, input) in [
        crate::processing::InputSettings::default(),
        crate::processing::InputSettings::Digital {},
    ]
    .into_iter()
    .enumerate()
    {
        let mut document = Document::default();
        document.project.input = input.clone();
        document.import(std::slice::from_ref(&raw_path)).unwrap();
        let path = directory.path().join(format!("{index}.antitone"));
        let saved = document.save(&path, Save::New).unwrap();
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(!json.contains("pre_applied_wb"));
        let payload: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(
            payload["photos"][0]["source"]
                .get("white_balance")
                .is_none()
        );
        let opened = Document::open(&path).unwrap();
        assert_eq!(opened.project, saved.project);
        assert_eq!(opened.project.input, input);
        let scan = acquired_source(&opened, opened.project.photos[0].id);
        let recipe = opened.image_recipe(opened.project.photos[0].id).unwrap();
        let transforms = &scan.info().transforms;
        let expected = if input.is_negative() {
            transforms.unity
        } else {
            transforms.as_shot.unwrap() * recipe.neutral.starting_exposure().unwrap().ev().exp2()
        };
        assert_eq!(
            recipe.neutral.processing_transform().unwrap().1.matrix(),
            expected
        );
    }
}

#[test]
fn import_progress_counts_locator_requests_including_missing_and_duplicate_paths() {
    let raw = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let directory = tempfile::tempdir().unwrap();
    let one = directory.path().join("one.dng");
    let two = directory.path().join("two.dng");
    std::fs::copy(&raw, &one).unwrap();
    std::fs::copy(&raw, &two).unwrap();
    let mut document = Document::default();
    let mut progress = Vec::new();
    document
        .import_with_progress(
            &[one.clone(), two.clone(), one.clone()],
            &crate::cancellation::Cancellation::default(),
            |done, total| progress.push((done, total)),
        )
        .unwrap();
    assert_eq!(progress, [(0, 3), (1, 3), (2, 3), (3, 3)]);
    assert_eq!(document.project.photos.len(), 2);
    let project = directory.path().join("project.json");
    let saved = document.save(&project, Save::New).unwrap();
    assert_eq!(Document::open(&project).unwrap().project, saved.project);
    std::fs::remove_file(&two).unwrap();
    assert_eq!(Document::open(&project).unwrap().project, saved.project);
    progress.clear();
    let mut missing = Document::default();
    missing
        .import_with_progress(&[one, two], &Default::default(), |done, total| {
            progress.push((done, total))
        })
        .unwrap();
    assert_eq!(progress, [(0, 2), (1, 2), (2, 2)]);
    assert_eq!(missing.project.photos.len(), 2);
    assert!(
        missing
            .project
            .photos
            .iter()
            .all(|source| source.orientation.is_none())
    );
}

#[test]
fn stable_identity_keeps_photo_edits_independent_of_order_and_locator() {
    let directory = tempfile::tempdir().unwrap();
    let mut document = fixture(directory.path());
    let [one, two] = document.project.photos.as_slice() else {
        panic!()
    };
    let (one, two) = (one.id, two.id);
    let photo = GradeSettings {
        exposure: 7.123456789012345,
        wb: Balance {
            warmth: 0.25,
            tint: -0.125,
        },
        ..GradeSettings::default()
    };
    let layers = document
        .project
        .photo_mut(one)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade = photo)
        .unwrap();
    document.project.photos.reverse();
    let moved = directory.path().join("renamed.ARW");
    std::fs::rename(directory.path().join("one.ARW"), &moved).unwrap();
    document.project.photo_mut(one).unwrap().source =
        crate::project::Source::capture(moved.clone());
    assert_eq!(document.find_photo(&moved), Some(one));
    assert_eq!(
        document
            .project
            .photo(one)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment
            .grade,
        photo
    );
    assert_eq!(
        document
            .project
            .photo(two)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment
            .grade,
        GradeSettings::default()
    );
    assert_eq!(document.project.photo_ids().collect::<Vec<_>>(), [two, one]);
}

#[test]
fn saved_snapshot_and_save_as_preserve_exact_settings_and_relative_locators() {
    let directory = tempfile::tempdir().unwrap();
    let mut document = fixture(directory.path());
    let one = document.project.photos[0].id;
    let layers = document
        .project
        .photo_mut(one)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| {
            layer.grade.exposure = 7.123456789012345
        })
        .unwrap();
    assert!(document.dirty());
    let first = directory.path().join("first.antitone");
    let mut saved = document.save(&first, Save::New).unwrap();
    assert!(!saved.dirty());
    saved.project.photo_mut(one).unwrap().source =
        crate::project::Source::capture("one.ARW".into());
    std::fs::create_dir(directory.path().join("other")).unwrap();
    let second = directory.path().join("other/second.antitone");
    let second_saved = saved.save(&second, Save::New).unwrap();
    assert_eq!(
        second_saved
            .capture_path(one)
            .unwrap()
            .canonicalize()
            .unwrap(),
        directory.path().join("one.ARW").canonicalize().unwrap()
    );
    assert_eq!(
        second_saved.project.photo(one).unwrap().source,
        crate::project::Source::capture("../one.ARW".into())
    );
    assert_eq!(Project::load(&second).unwrap(), second_saved.project);
    assert!(!second_saved.dirty());
    assert_eq!(
        second_saved
            .project
            .photo(one)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment
            .grade
            .exposure,
        7.123456789012345
    );
    let original = std::fs::read(&first).unwrap();
    let before = saved.project.clone();
    assert!(saved.save(&first, Save::New).is_err());
    assert_eq!(std::fs::read(&first).unwrap(), original);
    assert_eq!(saved.project, before);
    assert!(
        saved
            .save(&directory.path().join("one.ARW"), Save::Replace)
            .is_err()
    );
    assert_eq!(
        std::fs::read(directory.path().join("one.ARW")).unwrap(),
        b"fixture source bytes"
    );
}

#[test]
fn input_source_collision_guard_rejects_even_an_antitone_named_raw() {
    let directory = tempfile::tempdir().unwrap();
    let mut document = fixture(directory.path());
    let id = document.project.photos[0].id;
    let path = directory.path().join("source.antitone");
    std::fs::rename(directory.path().join("one.ARW"), &path).unwrap();
    document.project.photo_mut(id).unwrap().source = crate::project::Source::capture(path.clone());
    let before = std::fs::read(&path).unwrap();
    let error = document.save(&path, Save::Replace).err().unwrap();
    assert!(error.to_string().contains("input RAW"));
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn save_protects_the_registered_original_after_a_link_is_removed() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("source.antitone");
    let link = directory.path().join("frame.dng");
    std::fs::write(&original, b"source").unwrap();
    std::os::unix::fs::symlink(&original, &link).unwrap();
    let mut document = Document::default();
    document
        .register(Photo::from_capture(link.clone()))
        .unwrap();
    std::fs::remove_file(link).unwrap();
    let error = document.save(&original, Save::Replace).err().unwrap();
    assert!(error.to_string().contains("input RAW"));
    assert_eq!(std::fs::read(original).unwrap(), b"source");
}

#[cfg(unix)]
#[test]
fn relative_save_as_uses_physical_directory_bases_without_requiring_sources_to_exist() {
    let directory = tempfile::tempdir().unwrap();
    let mut document = fixture(directory.path());
    let id = document.project.photos[0].id;
    std::fs::create_dir(directory.path().join("other")).unwrap();
    std::os::unix::fs::symlink(
        directory.path().join("other"),
        directory.path().join("alias"),
    )
    .unwrap();
    document.path = Some(directory.path().join("original.antitone.json"));
    document.project.photo_mut(id).unwrap().source =
        crate::project::Source::capture("one.ARW".into());
    std::fs::remove_file(directory.path().join("one.ARW")).unwrap();
    let saved = document
        .save(
            &directory.path().join("alias/second.antitone.json"),
            Save::New,
        )
        .unwrap();
    assert_eq!(
        saved.project.photo(id).unwrap().source,
        crate::project::Source::capture("../one.ARW".into())
    );
    assert!(saved.capture_path(id).unwrap().ends_with("../one.ARW"));
}

#[test]
fn open_empty_document_with_unavailable_flat_field_reference_checks_runtime_and_keeps_correction() {
    let directory = tempfile::tempdir().unwrap();
    let mut document = fixture(directory.path());
    let reference = document.project.photos[1].clone();
    let map = std::sync::Arc::new(
        crate::flat_field::FlatField::from_nodes(
            document.fixture_area(reference.id),
            [2, 2],
            vec![glam::DVec3::ONE; 4],
        )
        .unwrap(),
    );
    *document.project.input.flat_field_mut().unwrap() = Some(
        crate::flat_field::FlatFieldSettings::new(reference.source.file_name().unwrap(), map),
    );
    let ordered = document.project.photos[0].id;
    document.project.remove_from_filmstrip(ordered).unwrap();
    document
        .project
        .remove_from_filmstrip(reference.id)
        .unwrap();
    assert!(document.project.photos.is_empty());
    assert!(document.project.photos.is_empty());
    assert_eq!(
        document.project.input.flat_field().unwrap().reference_name,
        "two.ARW"
    );
    let path = directory.path().join("references.antitone.json");
    let saved = document.save(&path, Save::New).unwrap();
    std::fs::remove_file(directory.path().join("one.ARW")).unwrap();
    std::fs::remove_file(directory.path().join("two.ARW")).unwrap();
    let opened = Document::open(&path).unwrap();
    assert_eq!(opened.project, saved.project);
    assert!(opened.project.input.flat_field().is_some());
    assert!(!opened.dirty());
}

#[test]
fn correction_provenance_can_be_imported_and_removed_as_an_independent_photo() {
    let directory = tempfile::tempdir().unwrap();
    let fixture = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let photo = directory.path().join("photo.dng");
    let reference = directory.path().join("reference.dng");
    std::fs::copy(&fixture, &photo).unwrap();
    let mut document = Document::default();
    document.import(std::slice::from_ref(&photo)).unwrap();
    let area = document.fixture_area(document.project.photos[0].id);
    let map = std::sync::Arc::new(
        crate::flat_field::FlatField::from_nodes(area, [2, 2], vec![glam::DVec3::ONE; 4]).unwrap(),
    );
    let settings = crate::flat_field::FlatFieldSettings::new(reference.clone(), map);
    *document.project.input.flat_field_mut().unwrap() = Some(settings.clone());
    let destination = directory.path().join("reference.antitone");
    document.save(&destination, Save::New).unwrap();
    let mut reopened = Document::open(&destination).unwrap();
    assert_eq!(reopened.project.photos.len(), 1);
    assert!(reopened.find_photo(&reference).is_none());
    std::fs::copy(&fixture, &reference).unwrap();
    reopened.import(std::slice::from_ref(&reference)).unwrap();
    let id = reopened.find_photo(&reference).unwrap();
    assert_eq!(reopened.project.photos.len(), 2);
    assert_eq!(
        reopened.file_key(&reference),
        crate::capture::FileKey::new(&reference)
    );
    assert!(
        reopened
            .spatial_inputs()
            .iter()
            .any(|input| input.photo == id)
    );
    assert_eq!(reopened.project.input.flat_field(), Some(&settings));
    reopened.project.remove_from_filmstrip(id).unwrap();
    assert!(reopened.project.photo(id).is_err());
    assert_eq!(reopened.project.input.flat_field(), Some(&settings));
    reopened.import(std::slice::from_ref(&reference)).unwrap();
    let reimported = reopened.find_photo(&reference).unwrap();
    assert_ne!(reimported, id);
    *reopened.project.input.flat_field_mut().unwrap() = None;
    assert!(reopened.project.photo(reimported).is_ok());
}

#[test]
fn oriented_imports_seed_the_photo_composition_setting() {
    use crate::geometry::{Orientation, QuarterTurns};
    use crate::sony_fixture::{self, Order};
    for (tag, seed) in [
        (
            6u16,
            Orientation {
                turns: QuarterTurns::One,
                ..Default::default()
            },
        ),
        (
            5,
            Orientation {
                turns: QuarterTurns::One,
                flip_horizontal: true,
                flip_vertical: false,
            },
        ),
    ] {
        let file = sony_fixture::source_oriented(Order::Little, vec![], false, false, tag);
        let mut document = Document::default();
        let path = file.path().to_path_buf();
        document.import(std::slice::from_ref(&path)).unwrap();
        let id = document.project.photos[0].id;
        assert_eq!(
            document
                .project
                .photo(id)
                .unwrap()
                .orientation
                .unwrap_or_default(),
            seed,
            "orientation tag {tag}"
        );
    }
}

#[test]
fn mixed_import_preserves_negative_and_unity_transforms_independently_of_batching() {
    let directory = tempfile::tempdir().unwrap();
    let original = std::fs::read(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let first = directory.path().join("first.dng");
    let second = directory.path().join("different-wb.dng");
    let other_camera = directory.path().join("other-camera.dng");
    std::fs::write(&first, &original).unwrap();
    std::fs::write(
        &second,
        super::super::tests::dng_with_red_as_shot(&original),
    )
    .unwrap();
    let mut different_camera = original.clone();
    let locations: Vec<_> = original
        .windows(b"Authored Bayer patches".len())
        .enumerate()
        .filter_map(|(i, bytes)| (bytes == b"Authored Bayer patches").then_some(i))
        .collect();
    assert_eq!(locations.len(), 2, "Model and UniqueCameraModel");
    for i in locations {
        different_camera[i..i + b"Modified Bayer patches".len()]
            .copy_from_slice(b"Modified Bayer patches");
    }
    std::fs::write(&other_camera, different_camera).unwrap();
    let original = LoadedCapture::open(&first).unwrap();
    let alternate = LoadedCapture::open(&second).unwrap();
    assert_ne!(
        original.info().transforms.as_shot,
        alternate.info().transforms.as_shot
    );
    assert_ne!(
        original.camera_model(),
        LoadedCapture::open(&other_camera).unwrap().camera_model()
    );

    for paths in [
        vec![first.clone(), second.clone(), other_camera.clone()],
        vec![first.clone(), other_camera.clone(), second.clone()],
    ] {
        let mut document = Document::default();
        document.import(&paths).unwrap();
        assert!(document.project.input.is_negative());
        assert_eq!(document.project.photos.len(), 3);
        let second_id = document.find_photo(&second).unwrap();
        assert_eq!(
            acquired_source(&document, second_id)
                .info()
                .transforms
                .unity,
            original.info().transforms.unity
        );
    }
    // Import in a separate batch preserves the original binding.
    let mut existing = Document::default();
    existing.import(std::slice::from_ref(&first)).unwrap();
    assert!(existing.project.input.is_negative());
    assert_eq!(
        acquired_source(&existing, existing.project.photos[0].id).info(),
        original.info()
    );
    existing
        .import(std::slice::from_ref(&other_camera))
        .unwrap();
    assert!(existing.project.input.is_negative());
    for photo in &existing.project.photos {
        let capture = photo.source.first_capture();
        assert_eq!(
            existing.fixture_area(photo.id),
            LoadedCapture::open(&capture.path).unwrap().info().area,
            "{}",
            capture.path.display()
        );
    }

    // Reimporting the same capture creates a new photo.
    let mut readded = Document::default();
    readded.import(std::slice::from_ref(&first)).unwrap();
    let first_id = readded.project.photos[0].id;
    readded.project.remove_from_filmstrip(first_id).unwrap();
    assert!(readded.project.photo(first_id).is_err());
    readded
        .import(&[first.clone(), other_camera.clone()])
        .unwrap();
    let readded_id = readded.find_photo(&first).unwrap();
    assert_ne!(readded_id, first_id);
    assert!(readded.project.input.is_negative());
    for photo in &readded.project.photos {
        let capture = photo.source.first_capture();
        assert_eq!(
            readded.fixture_area(photo.id),
            LoadedCapture::open(&capture.path).unwrap().info().area,
            "{}",
            capture.path.display()
        );
    }

    // The same sources imported in later batches retain the same input stage.
    let mut established = Document::default();
    established.import(&[first, second]).unwrap();
    assert!(established.project.input.is_negative());
    established.import(&[other_camera]).unwrap();
    assert!(established.project.input.is_negative());
}

#[test]
fn mixed_matrix_import_preserves_authored_settings_in_each_batch_order() {
    let a = crate::raw_fixture::bayer_dng();
    let b = crate::raw_fixture::bayer_dng_with_camera(
        [1800, 2200, 2800],
        [1., 0., 0., 0., 0.9, 0., 0., 0., 1.1],
    );
    for split in [false, true] {
        for case in 0..5 {
            let mut document = Document::default();
            let crate::processing::InputSettings::Film {
                interpretation:
                    crate::processing::FilmInterpretation::Negative {
                        dmin,
                        characteristic,
                        material:
                            crate::processing::Material::Colour {
                                gamma_balance: balance,
                            },
                    },
                ..
            } = &mut document.project.input
            else {
                unreachable!()
            };
            match case {
                0 => *dmin = Some(glam::DVec3::splat(0.8)),
                1 => characteristic.gamma = 0.9,
                2 => balance.warmth = 0.1,
                3 => characteristic.toe = 3.,
                4 => {
                    let map = std::sync::Arc::new(
                        crate::flat_field::FlatField::from_nodes(
                            [0, 0, 64, 64],
                            [2, 2],
                            vec![glam::DVec3::splat(1.1); 4],
                        )
                        .unwrap(),
                    );
                    *document.project.input.flat_field_mut().unwrap() =
                        Some(crate::flat_field::FlatFieldSettings::new("light.dng", map));
                }
                _ => unreachable!(),
            }
            let input = document.project.input.clone();
            let correction = document.project.input.flat_field().cloned();
            if split {
                document.import(&[b.path().into()]).unwrap();
                document.import(&[a.path().into()]).unwrap();
            } else {
                document
                    .import(&[a.path().into(), b.path().into()])
                    .unwrap();
            }
            assert_eq!(document.project.input, input);
            assert_eq!(document.project.input.flat_field().cloned(), correction);
            assert_ne!(
                document
                    .image_recipe(document.project.photos[0].id)
                    .unwrap()
                    .neutral
                    .source
                    .transforms()
                    .unity,
                document
                    .image_recipe(document.project.photos[1].id)
                    .unwrap()
                    .neutral
                    .source
                    .transforms()
                    .unity
            );
            for photo in &document.project.photos {
                let capture = photo.source.first_capture();
                assert_eq!(
                    document.fixture_area(photo.id),
                    LoadedCapture::open(&capture.path).unwrap().info().area
                );
            }
        }
    }
}

#[test]
fn save_as_keeps_the_reference_filename_and_adopts_the_written_baseline() {
    let directory = tempfile::tempdir().unwrap();
    let document = fixture(directory.path());
    let reference = document.project.photos[0].clone();
    let map = std::sync::Arc::new(
        crate::flat_field::FlatField::from_nodes(
            document.fixture_area(reference.id),
            [2, 2],
            vec![glam::DVec3::ONE; 4],
        )
        .unwrap(),
    );
    let mut document = document;
    *document.project.input.flat_field_mut().unwrap() = Some(
        crate::flat_field::FlatFieldSettings::new(reference.source.file_name().unwrap(), map),
    );
    let other = document.project.photos[1].id;
    document.project.remove_from_filmstrip(other).unwrap();
    document
        .project
        .remove_from_filmstrip(reference.id)
        .unwrap();
    assert!(document.project.photos.is_empty());
    assert!(document.project.photos.is_empty());
    let original = directory.path().join("project.antitone");
    let mut document = document.save(&original, Save::New).unwrap();
    for name in ["one.ARW", "two.ARW"] {
        std::fs::remove_file(directory.path().join(name)).unwrap();
    }

    let nested = directory.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    let saved = document
        .save(&nested.join("project.antitone"), Save::New)
        .unwrap();
    document.accept_written(saved);
    assert!(!document.dirty());
    assert_eq!(
        document.project.input.flat_field().unwrap().reference_name,
        "one.ARW"
    );
    assert_eq!(
        Document::open(document.path.as_deref().unwrap())
            .unwrap()
            .project,
        document.project
    );
}

#[test]
fn authored_repairs_are_deleted_with_their_photo_and_reimport_starts_clean() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("one.dng");
    let second = directory.path().join("two.dng");
    let fixture = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    for path in [&first, &second] {
        std::fs::copy(&fixture, path).unwrap();
    }

    let mut document = Document::default();
    document.import(&[first.clone(), second.clone()]).unwrap();
    let one = document.project.photos[0].id;
    let two = document.project.photos[1].id;
    let untouched = document.project.photo(two).unwrap().repairs.clone();

    let set = &mut document.project.photo_mut(one).unwrap().repairs;
    let id = set
        .insert(
            RepairMask::new([90, 30], [3, 3], vec![true; 9]).unwrap(),
            RepairOrigin::Manual,
            [64, 0],
        )
        .unwrap();
    let deleted = set
        .insert(
            RepairMask::new([30, 90], [2, 2], vec![true; 4]).unwrap(),
            RepairOrigin::Manual,
            [50, 0],
        )
        .unwrap();
    set.remove(deleted).unwrap();
    assert_eq!(set.repairs()[0].id, id);

    document.project.remove_from_filmstrip(one).unwrap();
    assert!(document.project.photo(one).is_err());
    assert_eq!(document.project.photo(two).unwrap().repairs, untouched);
    document.project.remove_from_filmstrip(two).unwrap();
    assert!(document.project.photo(two).is_err());

    let original = directory.path().join("empty.antitone");
    let document = document.save(&original, Save::New).unwrap();
    assert!(!document.dirty());
    let mut reopened = Document::open(&original).unwrap();
    assert!(reopened.project.photos.is_empty());
    assert!(reopened.project.photos.is_empty());

    reopened.import(&[second.clone(), first.clone()]).unwrap();
    assert_eq!(reopened.project.photos.len(), 2);
    let new_one = reopened.find_photo(&first).unwrap();
    let new_two = reopened.find_photo(&second).unwrap();
    assert_ne!(new_one, one);
    assert_ne!(new_two, two);
    assert!(
        reopened
            .project
            .photo(new_one)
            .unwrap()
            .repairs
            .repairs()
            .is_empty()
    );
    assert!(
        reopened
            .project
            .photo(new_two)
            .unwrap()
            .repairs
            .repairs()
            .is_empty()
    );
    let next = reopened
        .project
        .photo_mut(new_one)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([30, 90], [2, 2], vec![true; 4]).unwrap(),
            RepairOrigin::Manual,
            [50, 0],
        )
        .unwrap();
    assert_eq!(next, RepairId(1));
    assert_eq!(
        std::fs::read(first).unwrap(),
        std::fs::read(fixture).unwrap()
    );
}
