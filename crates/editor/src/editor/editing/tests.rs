use super::*;

#[test]
fn project_and_photo_edits_share_admission_and_publish_one_version_per_commit() {
    use history::Direction::Undo;

    let editor = editor();
    let photo = editor.document.visit.current_source.unwrap();
    let mut project = editor.edit_project("Project exposure").unwrap();
    project
        .update(|project| project.grade.exposure = 0.5)
        .unwrap();
    assert!(editor.edit_photo("Conflicting change").is_err());
    editor.commit_project(project).unwrap();
    let before_rotation = editor.history_snapshot();
    assert_eq!(before_rotation.grade.exposure, 0.5);

    let mut edit = editor.edit_photo("Rotate").unwrap();
    for _ in 0..2 {
        edit.update(|project| {
            let source = project.source_mut(photo).unwrap();
            source.orientation.get_or_insert_default().turn_clockwise();
        })
        .unwrap();
        assert_eq!(editor.history_snapshot(), before_rotation);
        assert_eq!(editor.history_label(Undo), Some("Project exposure"));
    }
    editor.commit_project(edit).unwrap();
    assert_eq!(
        editor.photo_orientation().turns,
        crate::geometry::QuarterTurns::Two
    );
    let restored = editor.document.editing.restore(Undo).unwrap().unwrap();
    assert_eq!(restored.photo, Some(photo));
    assert_eq!(restored.label, "Rotate");
    assert_eq!(editor.history_snapshot(), before_rotation);
    assert_eq!(editor.history_label(Undo), Some("Project exposure"));
}

#[test]
fn document_edits_share_admission_and_publish_registered_source_metadata_with_history() {
    let mut editor = editor();
    let before = editor.document.accepted().project.clone();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("reference.raw");
    std::fs::write(&path, b"file identity fixture").unwrap();
    let expected = crate::source::FileKey::new(&path);
    let mut edit = editor.edit_document("Document edit").unwrap();
    assert!(editor.edit_document("Another document").is_err());
    assert!(editor.edit_project("Project edit").is_err());
    assert!(editor.edit_photo("Photo edit").is_err());
    let reference = edit.update_fixture(|document| {
        let mut record = document
            .project
            .source(document.project.sources[0].id)
            .unwrap()
            .clone();
        record.path = path.clone();
        let area = document.fixture_area(record.id);
        let reference = document
            .register_with_development(record, area, [1.; 4])
            .unwrap();
        let record = document.project.source(reference).unwrap();
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes(area, [2, 2], vec![DVec3::ONE; 4]).unwrap(),
        );
        let field = crate::flat_field::FlatFieldSettings::new(record.path.clone(), map);
        *document.project.input.flat_field_mut().unwrap() = Some(field);
        reference
    });
    assert_eq!(editor.document.accepted().project, before);
    let draft = editor.document.photograph_for(reference).unwrap();
    assert!(draft.neutral.correction.is_some());
    assert!(editor.document.accepted().image_recipe(reference).is_err());
    std::fs::remove_file(&path).unwrap();
    editor.commit_document(edit).unwrap();
    assert!(
        editor
            .document
            .accepted()
            .project
            .contains_source(reference)
    );
    assert_eq!(
        editor.document.accepted().file_key(&path),
        expected,
        "commit preserves captured metadata rather than recapturing a missing file"
    );
    assert_eq!(
        editor.history_label(history::Direction::Undo),
        Some("Document edit")
    );
    assert!(!editor.editing());
    assert!(editor.edit_project("Next project edit").is_ok());
}

#[test]
fn document_readers_do_not_retain_mutation_rights_and_other_edits_deny_document_acquisition() {
    let mut editor = editor();
    let project = editor.edit_project("Project edit").unwrap();
    assert!(editor.edit_document("Document edit").is_err());
    drop(project);
    let photo = editor.edit_photo("Photo edit").unwrap();
    assert!(editor.edit_document("Document edit").is_err());
    drop(photo);
    let mut document = editor.edit_document("Abandoned").unwrap();
    document.update_fixture(|candidate| {
        candidate
            .project
            .input
            .film_baseline_mut()
            .unwrap()
            .exposure = 1.
    });
    let reader = document.preview().snapshot().unwrap();
    drop(document);
    assert_eq!(reader.project.input.film_baseline().exposure, 1.);
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .input
            .film_baseline()
            .exposure,
        0.
    );
    assert!(!editor.editing());
    assert!(editor.history_label(history::Direction::Undo).is_none());
    assert!(editor.edit_document("Available again").is_ok());
}

#[test]
fn retiring_document_edits_rejects_old_publication_without_retiring_the_new_owner() {
    let mut editor = editor();
    let before = editor.document.accepted().project.clone();
    let mut old = editor.edit_document("Old document edit").unwrap();
    old.update_fixture(|candidate| {
        candidate
            .project
            .input
            .film_baseline_mut()
            .unwrap()
            .exposure = 1.
    });
    editor.document.retire_edits();
    let next = editor.edit_project("Next edit").unwrap();
    assert!(editor.commit_document(old).is_err());
    assert!(next.preview().active());
    assert_eq!(editor.document.accepted().project, before);
    assert!(editor.history_label(history::Direction::Undo).is_none());
    editor.commit_project(next).unwrap();
}

#[test]
fn readers_do_not_retain_an_abandoned_edit() {
    let mut edit = Edit::from_snapshot(Arc::new(vec![1, 2]), "Edit", None);
    let preview = edit.preview();
    let snapshot = preview.snapshot().unwrap();
    edit.update_fixture(|values| values.push(3));
    assert_eq!(*preview.snapshot().unwrap(), vec![1, 2, 3]);
    assert_eq!(*snapshot, vec![1, 2]);
    drop(edit);
    assert!(!preview.active());
    assert!(preview.snapshot().is_none());
    assert_eq!(*snapshot, vec![1, 2]);
}

#[test]
fn consuming_the_owner_retires_its_preview_without_invalidating_readers() {
    let edit = Edit::from_snapshot(Arc::new(7), "Edit", None);
    let preview = edit.preview();
    let reader = preview.snapshot().unwrap();
    let accepted = edit.into_snapshot();
    assert!(!preview.active());
    assert_eq!(*reader, 7);
    assert_eq!(*accepted, 7);
}

#[test]
fn an_existing_owner_rejects_another_acquisition_until_commit_or_drop() {
    let editor = crate::editor::tests::fixture();
    let original = editor.document.accepted().project.clone();
    let mut first = editor.edit_project("Exposure").unwrap();
    first
        .update(|project| project.input.film_baseline_mut().unwrap().exposure = 1.25)
        .unwrap();
    assert_eq!(editor.document.accepted().project, original);
    assert_eq!(
        editor
            .document
            .project_snapshot()
            .input
            .film_baseline()
            .exposure,
        1.25
    );
    assert!(editor.edit_project("Target").is_err());
    assert!(editor.edit_photo("Photo").is_err());
    assert!(first.preview().active());
    let reader = first.preview();
    editor.commit_project(first).unwrap();
    assert!(!reader.active());
    let mut second = editor.edit_project("Target").unwrap();
    second
        .update(|project| project.rendering.display_target = OutputTarget::Srgb)
        .unwrap();
    editor.commit_project(second).unwrap();
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .input
            .film_baseline()
            .exposure,
        1.25
    );
    assert_eq!(
        editor.document.accepted().project.rendering.display_target,
        OutputTarget::Srgb
    );
    assert_eq!(
        editor.history_label(history::Direction::Undo),
        Some("Target")
    );
    let abandoned = editor.edit_project("Abandoned").unwrap();
    drop(abandoned);
    assert!(editor.edit_project("Available again").is_ok());
}

#[test]
fn unchanged_and_abandoned_edits_preserve_accepted_state_and_history() {
    let editor = crate::editor::tests::fixture();
    let original = editor.document.accepted().project.clone();
    let unchanged = editor.edit_project("Unchanged").unwrap();
    editor.commit_project(unchanged).unwrap();
    let mut abandoned = editor.edit_project("Abandoned").unwrap();
    abandoned
        .update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.75)
        .unwrap();
    let reader = abandoned.preview().snapshot().unwrap();
    drop(abandoned);
    assert_eq!(reader.input.film_baseline().exposure, 0.75);
    assert_eq!(editor.document.project_snapshot(), original);
    assert_eq!(editor.history_label(history::Direction::Undo), None);
    assert!(!editor.editing());
}

#[test]
fn a_retired_photo_owner_cannot_publish_into_a_new_scope() {
    let mut editor = crate::editor::tests::fixture();
    crate::editor::tests::add_ready_fixture(&mut editor);
    let original = editor.document.accepted().project.clone();
    let mut old = editor.edit_photo("Old photo").unwrap();
    editor.replace_photo_scope(editor.document.visit.current_source);
    old.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.75)
        .unwrap();
    let current = editor.edit_photo("Current photo").unwrap();
    assert!(editor.commit_project(old).is_err());
    assert!(current.preview().active());
    assert_eq!(editor.document.accepted().project, original);
    assert_eq!(editor.document.project_snapshot(), original);
    assert_eq!(editor.history_label(history::Direction::Undo), None);
    editor.commit_project(current).unwrap();
}

#[test]
fn editing_a_version_preserves_history_and_reader_versions() {
    let mut current = ProjectVersion::default();
    let history = current.clone();
    let reader = current.snapshot();
    current.input.film_baseline_mut().unwrap().exposure = 1.25;
    assert_eq!(history.input.film_baseline().exposure, 0.);
    assert_eq!(reader.input.film_baseline().exposure, 0.);
    assert_eq!(current.input.film_baseline().exposure, 1.25);
}

fn editor() -> Editor {
    let mut editor = crate::editor::tests::fixture();
    crate::editor::tests::with_registered_photo(&mut editor);
    editor.document.visit.current_source = editor
        .document
        .accepted()
        .project
        .sources
        .first()
        .map(|source| source.id);
    assert!(
        editor.document.visit.current_source.is_some(),
        "fixture has an ordered source"
    );
    editor.document.source = false;
    editor
}

#[test]
fn project_draft_drives_recipes_without_changing_accepted_or_saved_values() {
    let editor = editor();
    let accepted = editor.document.accepted().project.clone();
    let mut edit = editor.edit_project("Preview").unwrap();
    edit.update(|project| {
        project.input.film_baseline_mut().unwrap().exposure = 1.;
        project.rendering.grain.amount = 0.12;
    })
    .unwrap();
    let recipe = editor.document.photograph().unwrap();
    assert_eq!(recipe.baseline.exposure, 1.);
    assert_eq!(recipe.grain.amount, 0.12);
    assert_eq!(editor.document.accepted().project, accepted);
    assert_eq!(editor.document.capture().project, accepted);
    let observer = edit.preview();
    drop(edit);
    assert!(!observer.active());
    assert!(!editor.editing());
    let recipe = editor.document.photograph().unwrap();
    assert_eq!(recipe.baseline, accepted.input.film_baseline());
    assert_eq!(recipe.grain, accepted.rendering.grain);
}

#[test]
fn photo_project_draft_contains_layer_strength_and_grade_and_retires_with_the_visit() {
    let mut editor = editor();
    let accepted = editor.document.accepted().project.clone();
    let source = editor.document.visit.current_source.unwrap();
    let mut edit = editor.edit_photo("Photo draft").unwrap();
    edit.update(|project| {
        let layers = project
            .source_mut(source)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap();
        layers
            .edit(layers.records()[0].id, |layer| {
                layer.grade.exposure = 0.75;
                layer.strength = 0.4;
            })
            .unwrap();
    })
    .unwrap();
    let effective = editor.document.project_snapshot();
    let record = &effective
        .source(source)
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
        .records()[0];
    assert_eq!(record.adjustment.grade.exposure, 0.75);
    assert_eq!(record.adjustment.strength, 0.4);
    let recipe = editor.document.photograph().unwrap();
    assert_eq!(recipe.grade.layers()[0], record.adjustment);
    assert_eq!(editor.photo_settings().exposure, 0.75);
    assert_eq!(editor.document.accepted().project, accepted);
    assert!(!editor.document_command_available());
    editor.replace_photo_scope(editor.document.visit.current_source);
    assert!(!editor.editing());
    assert!(editor.commit_project(edit).is_err());
    assert_eq!(editor.photo_settings().exposure, 0.);
    assert_eq!(editor.document.project_snapshot(), accepted);
    assert_eq!(editor.history_label(history::Direction::Undo), None);
}

#[test]
fn late_commit_after_install_leaves_accepted_state_unchanged() {
    let mut editor = editor();
    let mut retired = editor.edit_project("Retired").unwrap();
    retired
        .update(|project| project.input.film_baseline_mut().unwrap().exposure = 1.)
        .unwrap();
    let mut replacement = editor.document.capture();
    replacement
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = -0.5;
    editor.document.install(replacement);
    assert!(!editor.editing());
    assert!(editor.commit_project(retired).is_err());
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .input
            .film_baseline()
            .exposure,
        -0.5
    );
    assert_eq!(editor.history_label(history::Direction::Undo), None);
}

#[test]
fn save_and_export_are_unavailable_until_the_edit_is_committed_or_dropped() {
    let editor = editor();
    use crate::platform::menu::Action;
    assert!(editor.document_command_available());
    let edit = editor.edit_project("Unfinished").unwrap();
    for action in [Action::Save, Action::SaveAs, Action::Export] {
        assert!(!editor.application_menu_state().enabled(action));
    }
    let directory = tempfile::tempdir().unwrap();
    let draft = export::Draft::new(OutputTarget::DisplayP3, directory.path().to_owned());
    assert!(
        editor
            .capture_export(&draft)
            .err()
            .expect("draft blocks export capture")
            .to_string()
            .contains("current edit")
    );
    assert!(
        std::fs::read_dir(directory.path())
            .unwrap()
            .next()
            .is_none()
    );
    drop(edit);
    assert!(editor.document_command_available());
    for action in [Action::Save, Action::SaveAs, Action::Export] {
        assert!(editor.application_menu_state().enabled(action));
    }
}
