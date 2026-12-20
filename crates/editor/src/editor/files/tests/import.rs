use super::*;
use crate::{
    application::test_support::{TestApplication, with_application},
    crop::Crop,
    editor::{
        source_loading,
        tests::{PickerCase, authored_fixture},
    },
    platform::menu::Action,
};
use std::{path::Path, time::Duration};

fn copy_photo(directory: &Path, name: &str) -> PathBuf {
    let path = directory.join(name);
    std::fs::copy(
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
        &path,
    )
    .unwrap();
    path
}

fn wait(app: &mut TestApplication<'_, Editor>) {
    app.run_until(Duration::from_secs(15), |e| e.document.importing.is_none());
}

#[test]
fn metadata_import_needs_no_services_and_display_failure_stays_with_the_accepted_photo() {
    let directory = tempfile::tempdir().unwrap();
    let photo = copy_photo(directory.path(), "photo.dng");
    with_application(Editor::state(), |app| {
        app.enter(|e, cx| e.add_raws(vec![photo.clone()], cx));
        wait(app);
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| {
            let id = e.document.accepted().project.sources[0].id;
            assert_eq!(e.document.accepted().project.sources.len(), 1);
            assert_eq!(e.document.accepted().source_path(id).unwrap(), photo);
            assert_eq!(e.document.visit.current_source, Some(id));
            assert!(e.document.visit.source.ready.is_none());
            assert!(e.document.dirty());
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Import photos")
            );
            assert!(!e.editing() && !e.interaction_blocked());
            let saved = e
                .document
                .capture()
                .save(
                    &directory.path().join("grade.antitone"),
                    crate::project::Save::New,
                )
                .unwrap();
            assert_eq!(
                Document::open(saved.path.as_deref().unwrap())
                    .unwrap()
                    .project,
                saved.project
            );
        });
    });
}

#[test]
fn failed_batch_import_reports_that_no_photos_were_added() {
    use crate::project::{Project, Save, Source, SourceId};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let mut project = Project::default();
    project
        .add_source_with_id(
            SourceId(u64::MAX - 1),
            Source::new(directory.path().join("existing.dng")),
        )
        .unwrap();
    project.save(&path, Save::New).unwrap();
    let mut editor = Editor::state();
    editor.document = Document::open(&path).unwrap().into();

    with_application(editor, |app| {
        let before = app.read(|e| e.document.accepted().project.clone());
        // One locator fits; the second runs out of IDs before the batch can publish.
        app.enter(|e, cx| {
            e.add_raws(
                vec![
                    directory.path().join("first.dng"),
                    directory.path().join("second.dng"),
                ],
                cx,
            );
        });
        wait(app);
        app.update(|e| {
            assert_eq!(e.document.accepted().project, before);
            let notice = e
                .dialogs
                .message()
                .expect("failed import needs acknowledgement");
            assert!(
                notice
                    .explanation
                    .contains("None of the selected photos were added")
            );
            assert!(notice.details.contains("document ID space exhausted"));
            e.dialogs.answer_for_test("OK");
        });
        app.read(|e| {
            assert!(e.document_command_available() && !e.document.dirty());
            assert_eq!(e.document.accepted().project, before);
            assert!(e.history_label(history::Direction::Undo).is_none());
        });
    });
}

#[test]
fn duplicate_paths_are_no_ops_even_when_the_original_file_is_now_missing() {
    let directory = tempfile::tempdir().unwrap();
    let photo = copy_photo(directory.path(), "photo.dng");
    let e = authored_fixture(&[photo.to_str().unwrap()]);
    let before = e.document.accepted().project.clone();
    let key = e.document.accepted().file_key(&photo);
    let view = e.visit_lifetime();
    let pixels = e
        .document
        .visit
        .source
        .ready
        .as_ref()
        .unwrap()
        .developed
        .clone();
    std::fs::remove_file(&photo).unwrap();
    with_application(e, |app| {
        app.enter(|e, cx| {
            e.status.set("Existing status");
            e.add_raws(vec![photo.clone(), photo.clone()], cx);
        });
        wait(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert_eq!(e.document.accepted().file_key(&photo), key);
            assert!(view.upgrade().is_some());
            assert!(Arc::ptr_eq(
                &e.document.visit.source.ready.as_ref().unwrap().developed,
                &pixels
            ));
            assert_eq!(e.status.get(), "Existing status");
            assert!(e.dialogs.message().is_none());
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert!(
                e.document.accepted().project.sources.is_empty(),
                "duplicate import added an undo entry"
            )
        });
    });
}

#[test]
fn mixed_addition_keeps_unreadable_rows_and_initializes_photos_on_demand() {
    let directory = tempfile::tempdir().unwrap();
    let first = copy_photo(directory.path(), "first.dng");
    let second = crate::sony_fixture::source_oriented(
        crate::sony_fixture::Order::Little,
        vec![],
        false,
        false,
        6,
    );
    let bad = directory.path().join("bad.dng");
    std::fs::write(&bad, b"not a RAW file").unwrap();
    let mut editor = authored_fixture(&[first.to_str().unwrap()]);
    editor.document.visit.viewport.zoom = Some(1.375);
    let view = editor.visit_lifetime();
    let viewport = editor.document.visit.viewport;
    let selected = editor.document.visit.current_source;
    with_application(editor, |app| {
        app.enter(|e, cx| {
            e.add_raws(
                vec![second.path().into(), bad.clone(), second.path().into()],
                cx,
            )
        });
        wait(app);
        let id = app.read(|e| {
            let document = e.document.accepted();
            assert_eq!(document.project.sources.len(), 3);
            assert!(view.upgrade().is_some());
            assert_eq!(e.document.visit.current_source, selected);
            assert_eq!(e.document.visit.viewport, viewport);
            let id = document.project.sources[1].id;
            let source = document.project.source(id).unwrap();
            assert!(source.orientation.is_none());
            assert!(document.source_key(id).is_err());
            let path = directory.path().join("before.antitone");
            e.document
                .capture()
                .save(&path, crate::project::Save::New)
                .unwrap();
            let opened = Document::open(&path).unwrap();
            assert_eq!(
                opened.project.source_ids().collect::<Vec<_>>(),
                document.project.source_ids().collect::<Vec<_>>()
            );
            assert_eq!(opened.project.source(id).unwrap(), source);
            id
        });
        app.enter(|e, cx| e.browse_photo(id, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.visit.source.pending()
        });
        let initial = app.read(|e| {
            assert!(e.document.visit.source.ready.is_some(), "{}", e.status);
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Import photos")
            );
            let initial = e.photo_orientation();
            assert_eq!(initial.turns, crate::geometry::QuarterTurns::One);
            initial
        });

        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        app.read(|e| assert_eq!(e.document.accepted().project.sources.len(), 1));
        app.enter(|e, cx| e.restore_history(history::Direction::Redo, cx));
        app.read(|e| {
            let document = e.document.accepted();
            assert_eq!(document.project.sources.len(), 3);
            assert_eq!(
                document.photo_orientation_for(document.project.source(id).unwrap()),
                initial
            );
            assert!(document.source_key(id).is_ok());
        });

        app.enter(|e, cx| e.browse_photo(id, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.visit.source.pending()
        });
        app.update(|e| {
            e.edit_photo_geometry("Photo orientation", |orientation, _| {
                *orientation = Default::default();
                Ok(())
            })
            .unwrap();
            let path = directory.path().join("after.antitone");
            e.document
                .capture()
                .save(&path, crate::project::Save::New)
                .unwrap();
            let opened = Document::open(&path).unwrap();
            let saved = opened.project.source(id).unwrap();
            assert_eq!(saved.orientation, Some(Default::default()));
            assert!(opened.project.sources[2].orientation.is_none());
        });

        app.enter(|e, cx| e.browse_photo(e.document.accepted().project.sources[2].id, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert!(e.document.visit.source.ready.is_none());
            assert!(e.status.get().contains("bad.dng"), "{}", e.status);
            assert_eq!(e.document.accepted().project.sources.len(), 3);
        });
    });
}

#[test]
fn an_unavailable_existing_photo_does_not_veto_a_valid_addition() {
    let directory = tempfile::tempdir().unwrap();
    let first = copy_photo(directory.path(), "first.dng");
    let second = copy_photo(directory.path(), "second.dng");
    let mut document = Document::default();
    document.import(std::slice::from_ref(&first)).unwrap();
    let id = document.project.sources[0].id;
    std::fs::remove_file(first).unwrap();
    let mut e = Editor::state();
    e.document = document.into();
    e.document.visit.current_source = Some(id);
    let view = e.visit_lifetime();
    with_application(e, |app| {
        app.enter(|e, cx| e.add_raws(vec![second], cx));
        wait(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project.sources.len(), 2);
            assert_eq!(e.document.visit.current_source, Some(id));
            assert!(view.upgrade().is_some());
            assert!(!e.document.visit.source.pending());
        });
    });
}

#[test]
fn adding_photos_does_not_retire_a_selected_source_request() {
    use crate::editor::source::provider_fixture::ProviderFixture;
    let directory = tempfile::tempdir().unwrap();
    let first = copy_photo(directory.path(), "first.dng");
    let second = copy_photo(directory.path(), "second.dng");
    let mut e = authored_fixture(&[]);
    let target = first.clone();
    let (provider, held) =
        ProviderFixture::holding(e.source_backend.clone().unwrap(), move |key, priority| {
            key.path() == target && priority == source_loading::Priority::Foreground
        });
    e.source_backend = Some(provider);
    e.document
        .fixture()
        .import(std::slice::from_ref(&first))
        .unwrap();
    let id = e.document.accepted().project.sources[0].id;
    with_application(e, |app| {
        app.enter(|e, cx| e.browse_photo(id, cx));
        let request = held.wait_in(app, Duration::from_secs(10));
        held.allow_future();
        let (view, selected) = app.read(|e| (e.visit_lifetime(), e.document.visit.current_source));
        app.enter(|e, cx| e.add_raws(vec![second], cx));
        wait(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project.sources.len(), 2);
            assert!(view.upgrade().is_some());
            assert_eq!(e.document.visit.current_source, selected);
            assert!(e.document.visit.source.pending());
            assert!(e.document.visit.source.ready.is_none());
            assert!(!e.interaction_blocked());
        });
        assert!(
            request.resume(),
            "import must keep the original demand live"
        );
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert!(e.document.visit.source.ready.is_some(), "{}", e.status);
            assert!(view.upgrade().is_some());
            assert_eq!(e.document.visit.current_source, selected);
        });
    });
}

#[test]
fn document_retirement_and_closed_execution_drop_the_import_owner() {
    for poll_first in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let photo = copy_photo(directory.path(), "queued.dng");
        let hold = crate::background::testing::pause();
        with_application(Editor::state(), |app| {
            app.enter(|e, cx| e.add_raws(vec![photo], cx));
            app.read(|e| {
                assert!(e.editing() && e.interaction_blocked());
                assert!(e.document.accepted().project.sources.is_empty());
            });
            if poll_first {
                app.pump();
            }
            app.enter(|e, _| e.new_project());
            app.pump();
            app.read(|e| {
                assert!(!e.editing() && !e.interaction_blocked());
                assert!(e.activities.view().is_none());
            });
            drop(hold);
            app.pump();
            app.read(|e| assert!(e.document.accepted().project.sources.is_empty()));
        });
    }
    let directory = tempfile::tempdir().unwrap();
    let photo = copy_photo(directory.path(), "closed.dng");
    with_application(Editor::state(), |app| {
        app.close_execution();
        app.enter(|e, cx| e.add_raws(vec![photo], cx));
        app.read(|e| {
            assert!(e.document.importing.is_none());
            assert!(!e.editing() && e.activities.view().is_none());
            assert!(e.document.accepted().project.sources.is_empty());
            assert!(e.dialogs.message().is_none());
        });
    });
}

#[test]
fn loading_completion_before_import_publication_keeps_matching_viewing_metadata() {
    let directory = tempfile::tempdir().unwrap();
    let first = copy_photo(directory.path(), "first.dng");
    let raw = std::fs::read(&first).unwrap();
    std::fs::write(&first, crate::editor::tests::dng_with_red_as_shot(&raw)).unwrap();
    let added = copy_photo(directory.path(), "added.dng");
    let mut e = authored_fixture(&[first.to_str().unwrap()]);
    let ready = e.document.visit.source.ready.take().unwrap();
    let id = e.document.visit.current_source.unwrap();
    let white = crate::raw::SourceWhiteBalance::AsShot;
    let expected = ready
        .developed
        .metadata()
        .source_preview(ready.developed.white_balance())
        .transform(white);
    assert_ne!(
        expected,
        glam::DMat3::IDENTITY,
        "fixture must distinguish lost viewing metadata"
    );
    let saved = e
        .document
        .capture()
        .save(
            &directory.path().join("opened.antitone"),
            crate::project::Save::New,
        )
        .unwrap();
    // Metadata Open has no runtime viewing transforms until source completion.
    e.document = e
        .document
        .replacement(Document::open(saved.path.as_deref().unwrap()).unwrap());
    e.document.visit.current_source = Some(id);
    e.source_white_balance = white;
    assert_eq!(
        e.document
            .source_preview(e.document.accepted().project.source(id).unwrap())
            .transform(white),
        glam::DMat3::IDENTITY
    );
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        app.enter(|e, cx| e.add_raws(vec![added], cx));
        app.pump();
        // Acquire against the reopened registration after Import captured its edit.
        app.enter(|e, cx| e.start_source_acquisition(id, cx));
        app.run_until(Duration::from_secs(10), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert_eq!(
                e.document
                    .source_preview(e.document.accepted().project.source(id).unwrap())
                    .transform(white),
                expected
            );
            assert!(e.document.importing.is_some());
        });
        drop(hold);
        wait(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project.sources.len(), 2);
            assert_eq!(
                e.document
                    .source_preview(e.document.accepted().project.source(id).unwrap())
                    .transform(white),
                expected
            );
            let canvas = e.source_parameters(0.).unwrap();
            let card = e
                .source_parameters_for(e.document.accepted().project.source(id).unwrap(), 0.)
                .unwrap();
            assert_eq!(bytemuck::bytes_of(&canvas), bytemuck::bytes_of(&card));
        });
        app.enter(|e, _| {
            let original = e.document.capture();
            let mut changed = original.clone();
            changed.project.input = crate::processing::InputSettings::Digital {};
            e.document.install(changed);
            assert_eq!(
                e.document
                    .source_preview(e.document.accepted().project.source(id).unwrap())
                    .transform(white),
                glam::DMat3::IDENTITY,
                "a changed development must not reuse viewing facts from another basis"
            );
            e.document.install(original);
            assert_eq!(
                e.document
                    .source_preview(e.document.accepted().project.source(id).unwrap())
                    .transform(white),
                expected,
                "runtime viewing facts survive metadata publications independently of snapshots"
            );
            e.document = e
                .document
                .replacement(Document::open(saved.path.as_deref().unwrap()).unwrap());
            assert_eq!(
                e.document
                    .source_preview(e.document.accepted().project.source(id).unwrap())
                    .transform(white),
                glam::DMat3::IDENTITY,
                "a new document owns its own runtime viewing facts"
            );
        });
    });
}

#[test]
fn import_acquisition_does_not_displace_another_edit_and_holds_authority_until_publication() {
    let directory = tempfile::tempdir().unwrap();
    let photo = copy_photo(directory.path(), "photo.dng");
    let e = authored_fixture(&[]);
    let edit = e.edit_project("Other edit").unwrap();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        app.enter(|e, cx| e.add_raws(vec![photo.clone()], cx));
        app.read(|e| {
            assert!(e.document.importing.is_none());
            assert!(e.document.accepted().project.sources.is_empty());
        });
        drop(edit);
        app.enter(|e, cx| {
            e.add_raws(vec![photo], cx);
            assert!(e.edit_project("Competing edit").is_err());
            assert!(e.edit_document("Competing document").is_err());
        });
        app.pump();
        app.read(|e| assert!(e.document.accepted().project.sources.is_empty()));
        drop(hold);
        wait(app);
        app.read(|e| assert_eq!(e.document.accepted().project.sources.len(), 1));
    });
}

#[test]
fn import_and_duplicates_preserve_the_active_visit_and_private_tool_or_mask() {
    for kind in 0..3 {
        let directory = tempfile::tempdir().unwrap();
        let first = copy_photo(directory.path(), "first.dng");
        let second = copy_photo(directory.path(), "second.dng");
        let bad = directory.path().join("broken.dng");
        std::fs::write(&bad, b"not a RAW").unwrap();
        let editor = authored_fixture(&[first.to_str().unwrap()]);
        let editor = if kind == 2 {
            crate::editor::tests::accepted_input(
                editor,
                crate::processing::InputSettings::Digital {},
            )
        } else {
            editor
        };
        with_application(editor, |app| {
            let (view, source, accepted, crop, region) = app.enter(|editor, cx| {
                let area = editor.selected_area().unwrap();
                let crop = Crop::from_region(crate::raw::Rect {
                    x: area.x + 2,
                    y: area.y + 2,
                    width: area.width - 4,
                    height: area.height - 4,
                });
                let region = Coverage::rectangle(crate::raw::Rect {
                    x: area.x + 4,
                    y: area.y + 4,
                    width: 8,
                    height: 8,
                });
                match kind {
                    0 => {
                        editor.begin_crop();
                        editor.document.crop_state().unwrap().borrow_mut().draft = crop;
                    }
                    1 => editor.begin_test_picker(PickerCase::Dmin, cx),
                    _ => {
                        editor.begin_radial_mask(None);
                        assert!(editor.creating_mask());
                    }
                }
                (
                    editor.visit_lifetime(),
                    editor.document.visit.current_source.unwrap(),
                    editor.document.accepted().project.clone(),
                    crop,
                    region,
                )
            });
            if kind == 1 {
                app.run_until(Duration::from_secs(5), |editor| {
                    editor.test_pick().is_some()
                });
                app.update(|editor| editor.set_test_pick_region(Some(region)));
            }
            for (paths, count) in [
                (vec![second.clone(), bad.clone()], 3),
                (vec![second.clone()], 3),
                (vec![second.clone()], 3),
            ] {
                let history = app
                    .read(|editor| editor.history_label(crate::editor::history::Direction::Undo));
                let previous_count =
                    app.read(|editor| editor.document.accepted().project.sources.len());
                app.enter(|editor, cx| {
                    assert!(editor.application_menu_state().enabled(Action::AddScans));
                    editor.add_raws(paths, cx);
                });
                wait(app);
                app.read(|editor| {
                    assert_eq!(editor.document.accepted().project.sources.len(), count);
                    assert!(view.upgrade().is_some());
                    assert_eq!(editor.document.visit.current_source, Some(source));
                    assert_eq!(
                        editor.document.accepted().project.source(source).unwrap(),
                        accepted.source(source).unwrap()
                    );
                    assert!(!editor.editing());
                    match kind {
                        0 => assert_eq!(editor.document.crop_edit().unwrap().draft, crop),
                        1 => assert_eq!(editor.test_pick_region(), Some(region)),
                        _ => assert!(editor.creating_mask()),
                    }
                    if previous_count == count {
                        assert_eq!(
                            editor.history_label(crate::editor::history::Direction::Undo),
                            history
                        );
                    }
                });
            }
        });
    }
}

#[test]
fn mixed_camera_import_preserves_the_input_stage_visit_and_crop_draft() {
    let directory = tempfile::tempdir().unwrap();
    let first = copy_photo(directory.path(), "first.dng");
    let second = directory.path().join("other-camera.dng");
    let mut bytes = std::fs::read(&first).unwrap();
    let locations: Vec<_> = bytes
        .windows(b"Authored Bayer patches".len())
        .enumerate()
        .filter_map(|(i, bytes)| (bytes == b"Authored Bayer patches").then_some(i))
        .collect();
    assert_eq!(locations.len(), 2, "authored Model and UniqueCameraModel");
    for i in locations {
        bytes[i..i + b"Modified Bayer patches".len()].copy_from_slice(b"Modified Bayer patches");
    }
    std::fs::write(&second, bytes).unwrap();
    let mut editor = authored_fixture(&[first.to_str().unwrap()]);
    let selected = editor.document.visit.current_source;
    let view = editor.visit_lifetime();
    let input = editor.document.accepted().project.input.clone();
    assert!(input.is_negative());
    editor.begin_crop();
    let area = editor.selected_area().unwrap();
    let crop = Crop::from_region(crate::raw::Rect {
        x: area.x + 2,
        y: area.y + 2,
        width: area.width - 4,
        height: area.height - 4,
    });
    editor.document.crop_state().unwrap().borrow_mut().draft = crop;
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.add_raws(vec![second], cx));
        wait(app);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project.sources.len(), 2);
            assert_eq!(editor.document.accepted().project.input, input);
            assert_eq!(editor.document.visit.current_source, selected);
            assert!(view.upgrade().is_some());
            assert!(editor.cropping());
            assert_eq!(editor.document.crop_edit().unwrap().draft, crop);
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                Some("Import photos")
            );
        });
    });
}
