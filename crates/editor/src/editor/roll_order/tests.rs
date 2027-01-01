use super::*;
use crate::editor::{
    Editor, OutputTarget,
    export::{Draft, Scope},
    history::Direction,
};

fn editor_with_source_provider() -> Editor {
    let mut editor = crate::editor::tests::fixture();
    editor.set_capture_backend(
        Some(crate::capture::CaptureLoader::new().provider(None)),
        None,
    );
    editor
}

fn fixture(names: &[&str]) -> (Editor, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let raw = crate::raw_fixture::bayer_dng();
    let paths: Vec<_> = names
        .iter()
        .map(|name| {
            let path = directory.path().join(name);
            std::fs::copy(raw.path(), &path).unwrap();
            path
        })
        .collect();
    let mut editor = editor_with_source_provider();
    editor.document.fixture().import(&paths).unwrap();
    (editor, directory)
}

#[test]
fn property_sorts_are_stable_and_keep_undated_photos_last_in_both_directions() {
    let (editor, _directory) = fixture(&["frame10.dng", "Frame2.dng", "frame3.dng", "frame1.dng"]);
    let project = &editor.document.accepted().project;
    let [a, b, c, d] = project.photo_ids().collect::<Vec<_>>()[..] else {
        panic!("four photos")
    };

    assert_eq!(by_name(project, false), [d, b, c, a]);
    assert_eq!(by_name(project, true), [a, c, b, d]);
    let dates = || {
        [
            (a, None),
            (b, Some(20250102090000_u64)),
            (c, None),
            (d, Some(20250101090000_u64)),
        ]
        .into_iter()
        .map(|(id, date)| PhotoDate {
            id,
            date: date.map(|date| date.try_into().unwrap()),
        })
        .collect()
    };
    assert_eq!(by_date(dates(), false), [d, b, a, c]);
    assert_eq!(by_date(dates(), true), [b, d, a, c]);
    assert_eq!(project.photo_ids().collect::<Vec<_>>(), [a, b, c, d]);
}

#[test]
fn capture_sort_includes_a_cold_date_without_an_as_shot_white_for_digital() {
    let directory = tempfile::tempdir().unwrap();
    let older = crate::raw_fixture::bayer_dng_with_exif_date(36867, b"2025:01:01 09:00:00\0");
    let newer = crate::dng_fixture::Fixture {
        date_time_original: Some(*b"2025:01:02 09:00:00\0"),
        omit_neutral: true,
        ..Default::default()
    }
    .write();
    let header = crate::raw::capture::inspect(newer.path()).unwrap();
    let info = crate::capture::CaptureInfo::from(&header);
    assert!(info.transforms.as_shot.is_none());

    let undated = crate::raw_fixture::bayer_dng();
    let mut document = Document::default();
    document.project.input = crate::processing::InputSettings::Digital {};
    let paths = [
        Some(older.path()),
        None,
        Some(newer.path()),
        Some(undated.path()),
    ]
    .into_iter()
    .enumerate()
    .map(|(index, original)| {
        let path = directory.path().join(format!("frame-{index}.dng"));
        if let Some(original) = original {
            std::fs::copy(original, &path).unwrap();
        }
        path
    })
    .collect::<Vec<_>>();
    document
        .import_with_progress(&paths, &Default::default(), |_, _| {})
        .unwrap();
    let [old, missing, new, undated] = document.project.photo_ids().collect::<Vec<_>>()[..] else {
        panic!("four photos");
    };
    document.project.photo_mut(new).unwrap().orientation = Some(Default::default());
    let before = directory.path().join("before.antitone");
    document.save(&before, crate::project::Save::New).unwrap();
    let mut editor = editor_with_source_provider();
    editor.document.install(Document::open(&before).unwrap());
    editor.document.viewer.reset(Some(old));
    crate::editor::source::testing::capture_selected_demand(&mut editor);
    let saved = directory.path().join("sorted.antitone");
    crate::application::test_support::with_application(editor, |app| {
        let visit = app.enter(|e, cx| {
            e.select_roll_photo(1, egui::Modifiers::COMMAND, cx);
            let visit = e.visit_lifetime();
            assert!(e.document.accepted().capture_key(new).is_err());
            e.document
                .roll_order
                .sort(Sort::CaptureNewest, &e.context(cx));
            assert!(e.document.roll_order.sorting());
            assert!(!e.interaction_blocked());
            assert_eq!(e.export_ids(Scope::All), [old, missing, new, undated]);
            assert_eq!(e.history_label(Direction::Undo), None);
            visit
        });
        app.run_until(std::time::Duration::from_secs(15), |e| {
            !e.document.roll_order.sorting()
        });

        app.read(|e| {
            assert_eq!(e.export_ids(Scope::All), [new, old, missing, undated]);
            let document = e.document.accepted();
            assert!(
                document
                    .photo_facts(document.project.photo(old).unwrap())
                    .initial_orientation()
                    .is_none()
            );
            assert!(document.known_info(old).is_err());
            assert!(document.known_info(new).is_err());
            assert_eq!(e.export_ids(Scope::Selected), [old, missing]);
            assert_eq!(e.document.view().id(), Some(old));
            assert_eq!(
                e.history_label(Direction::Undo),
                Some("Sort by capture time")
            );
            assert!(e.document.dirty());
            e.document
                .capture()
                .save(&saved, crate::project::Save::New)
                .unwrap();
        });
        assert!(visit.is_live());

        app.enter(|e, cx| e.restore_history(Direction::Undo, cx));
        app.read(|e| {
            assert_eq!(e.export_ids(Scope::All), [old, missing, new, undated]);
            assert_eq!(e.history_label(Direction::Undo), None);
            assert!(!e.document.dirty());
            assert!(visit.is_live());
            assert!(!e.document.view().loading());
        });
        app.enter(|e, cx| e.restore_history(Direction::Redo, cx));
        app.read(|e| {
            assert_eq!(e.export_ids(Scope::All), [new, old, missing, undated]);
            assert!(visit.is_live());
            assert!(!e.document.view().loading());
        });
    });

    for path in [&paths[0], &paths[2], &paths[3]] {
        std::fs::remove_file(path).unwrap();
    }
    let reopened = Document::open(&saved).unwrap();
    assert_eq!(
        reopened.project.photo_ids().collect::<Vec<_>>(),
        [new, old, missing, undated]
    );
    let mut editor = editor_with_source_provider();
    editor.document.install(reopened);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.document
                .roll_order
                .sort(Sort::CaptureOldest, &e.context(cx))
        });
        app.run_until(std::time::Duration::from_secs(15), |e| {
            !e.document.roll_order.sorting()
        });
        app.read(|e| {
            assert_eq!(e.export_ids(Scope::All), [new, old, missing, undated]);
            assert_eq!(e.history_label(Direction::Undo), None);
            assert!(!e.document.dirty());
            assert_eq!(e.status.get(), "No capture times found; order unchanged");
        });
    });
}

#[test]
fn file_dates_from_inspection_are_reused_across_input_modes_without_orientation() {
    use crate::capture::InspectionRequest;
    let directory = tempfile::tempdir().unwrap();
    let older = crate::raw_fixture::bayer_dng_with_exif_date(36867, b"2025:01:01 09:00:00\0");
    let newer = crate::raw_fixture::bayer_dng_with_exif_date(36867, b"2025:01:02 09:00:00\0");
    let mut editor = editor_with_source_provider();
    let mut register = |name, raw: &crate::raw_fixture::FixturePath| {
        let path = directory.path().join(name);
        std::fs::copy(raw.path(), &path).unwrap();
        let id = editor
            .document
            .fixture()
            .register(crate::project::Photo::from_capture(path.clone()))
            .unwrap();
        let document = editor.document.accepted();
        let source = document.project.photo(id).unwrap();
        let file = document.file_key(&path);
        let request = InspectionRequest::new(path.clone(), file);
        let provider = editor.capture_provider().unwrap();
        pollster::block_on(provider.inspect(request)).unwrap();
        assert!(document.photo_facts(source).initial_orientation().is_none());
        std::fs::remove_file(path).unwrap();
        id
    };
    let newer = register("newer.dng", &newer);
    let older = register("older.dng", &older);
    editor.document.fixture().project.input = crate::processing::InputSettings::Digital {};
    crate::application::test_support::with_application(editor, |app| {
        let mut sort = || {
            app.enter(|e, cx| {
                e.document
                    .roll_order
                    .sort(Sort::CaptureOldest, &e.context(cx))
            });
            app.run_until(std::time::Duration::from_secs(15), |e| {
                !e.document.roll_order.sorting()
            });
            app.read(|e| assert_eq!(e.export_ids(Scope::All), [older, newer]));
        };
        sort();
        sort();
        app.enter(|e, cx| e.restore_history(Direction::Undo, cx));
        app.read(|e| {
            assert_eq!(e.export_ids(Scope::All), [newer, older]);
            assert_eq!(e.history_label(Direction::Undo), None);
        });
    });
}

#[test]
fn header_completion_does_not_change_order_without_a_sort_command() {
    let (mut editor, directory) = fixture(&["frame10.dng", "frame2.dng"]);
    let first = editor.document.accepted().project.photos[0].id;
    let other = crate::raw_fixture::bayer_dng_with_exif_date(36867, b"2025:01:01 09:00:00\0");
    let path = directory.path().join("uninspected.dng");
    std::fs::copy(other.path(), &path).unwrap();
    let last = editor
        .document
        .fixture()
        .register(crate::project::Photo::from_capture(path.clone()))
        .unwrap();
    let cache = editor.document.cache.clone();
    let captured = editor.document.capture();
    let file = captured.file_key(&path);
    let sorted = by_name(&captured.project, false);
    let captures = editor.capture_provider().unwrap();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            e.document
                .roll_order
                .sort(Sort::NameAscending, &e.context(cx))
        });
        captured.inspect_fixture(last, captures.clone());
        std::fs::remove_file(path).unwrap();
        assert_eq!(
            pollster::block_on(cache.capture_time(file)).unwrap(),
            Some(20250101090000.try_into().unwrap()),
        );
        app.read(|e| {
            assert_eq!(e.export_ids(Scope::All), sorted);
            assert_eq!(e.export_ids(Scope::All)[1..], [first, last]);
            assert_eq!(e.history_label(Direction::Undo), Some("Sort by file name"));
        });
    });
}

fn unsorted_roll() -> (Editor, [crate::raw_fixture::FixturePath; 2]) {
    let files = [
        crate::raw_fixture::bayer_dng(),
        crate::raw_fixture::bayer_dng_with_exif_date(36867, b"2025:01:02 09:00:00\0"),
    ];
    let mut editor = editor_with_source_provider();
    editor
        .document
        .fixture()
        .import(&files.each_ref().map(|file| file.path().to_owned()))
        .unwrap();
    (editor, files)
}

#[test]
fn entering_fullscreen_does_not_cancel_a_pending_capture_sort() {
    let (editor, _files) = unsorted_roll();
    let context = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        let before = app.enter(|editor, cx| {
            let before = editor.export_ids(Scope::All);
            editor
                .document
                .roll_order
                .sort(Sort::CaptureNewest, &editor.context(cx));
            assert!(editor.document.roll_order.sorting());

            editor.toggle_fullscreen(&context);
            assert!(editor.fullscreen_requested());
            let mut output = context.run_ui(Default::default(), |ui| editor.filmstrip(ui, cx));
            output.textures_delta.clear();
            before
        });
        app.run_until(std::time::Duration::from_secs(15), |e| {
            !e.document.roll_order.sorting()
        });
        app.read(|e| {
            assert!(e.fullscreen_requested());
            assert_eq!(e.export_ids(Scope::All), [before[1], before[0]]);
            assert_eq!(
                e.history_label(Direction::Undo),
                Some("Sort by capture time")
            );
        });
    });
}

#[test]
fn cancelling_or_changing_the_roll_while_reading_dates_cannot_publish_a_sort() {
    for cancel in [true, false] {
        let (editor, _files) = unsorted_roll();
        crate::application::test_support::with_application(editor, |app| {
            let expected = app.enter(|e, cx| {
                e.document
                    .roll_order
                    .sort(Sort::CaptureNewest, &e.context(cx));
                assert!(e.document.roll_order.sorting());
                if cancel {
                    e.activities.view().unwrap().request_cancel();
                } else {
                    let removed = e.export_ids(Scope::All)[0];
                    let mut edit = e.edit_project("Remove photo").unwrap();
                    edit.try_update(|project| project.remove_from_filmstrip(removed))
                        .unwrap();
                    e.commit_project(edit).unwrap();
                }
                e.export_ids(Scope::All)
            });
            app.run_until(std::time::Duration::from_secs(15), |e| {
                !e.document.roll_order.sorting()
            });
            app.read(|e| {
                assert_eq!(e.export_ids(Scope::All), expected);
                assert_eq!(
                    e.history_label(Direction::Undo),
                    (!cancel).then_some("Remove photo")
                );
                assert!(e.status.get().starts_with(if cancel {
                    "Sort cancelled"
                } else {
                    "Sort superseded"
                }));
            });
        });
    }
}

#[test]
fn starting_an_unrelated_edit_before_the_first_poll_supersedes_capture_sort() {
    let (editor, _files) = unsorted_roll();
    crate::application::test_support::with_application(editor, |app| {
        let before = app.read(|e| e.export_ids(Scope::All));
        for supersede in [true, false] {
            app.enter(|e, cx| {
                e.document
                    .roll_order
                    .sort(Sort::CaptureNewest, &e.context(cx));
                assert!(e.document.roll_order.sorting());
                assert!(!e.editing());
                if supersede {
                    drop(e.edit_project("Exposure").unwrap());
                }
            });
            app.run_until(std::time::Duration::from_secs(15), |e| {
                !e.document.roll_order.sorting()
            });
            app.read(|e| {
                if supersede {
                    assert_eq!(e.export_ids(Scope::All), before);
                    assert_eq!(e.history_label(Direction::Undo), None);
                } else {
                    assert_eq!(e.export_ids(Scope::All), [before[1], before[0]]);
                    assert_eq!(
                        e.history_label(Direction::Undo),
                        Some("Sort by capture time")
                    );
                }
            });
        }
    });
}

#[test]
fn dropping_a_selected_block_and_sort_each_make_one_history_entry() {
    let (mut editor, directory) =
        fixture(&["frame10.dng", "frame2.dng", "frame3.dng", "frame1.dng"]);
    let [a, b, c, d] = editor
        .document
        .accepted()
        .project
        .photo_ids()
        .collect::<Vec<_>>()[..]
    else {
        panic!("four photos")
    };
    editor.document.viewer.reset(Some(a));
    crate::editor::source::testing::capture_selected_demand(&mut editor);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor
                .document
                .roll_order
                .sort(Sort::NameAscending, &editor.context(cx));
            editor.select_roll_photo(0, egui::Modifiers::COMMAND, cx);
            let visit = editor.visit_lifetime();
            assert_eq!(editor.export_ids(Scope::All), [d, b, c, a]);
            assert_eq!(editor.export_ids(Scope::Selected), [d, a]);
            let mut draft = Draft::new(OutputTarget::Srgb, directory.path().to_owned());
            draft.scope = Scope::All;
            let export = editor.capture_export(&draft).unwrap();
            editor.document.roll_order.move_photos(
                &[d, b, c, a],
                &HashSet::from([d, a]),
                2,
                &editor.context(cx),
            );
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .photo_ids()
                    .collect::<Vec<_>>(),
                [b, d, a, c]
            );
            assert_eq!(editor.export_ids(Scope::Selected), [d, a]);
            assert_eq!(editor.document.view().id(), Some(a));
            assert!(visit.is_live());
            let names: Vec<_> = export
                .photos
                .iter()
                .map(|photo| photo.path.file_stem().unwrap().to_str().unwrap())
                .collect();
            assert_eq!(names, ["frame1", "frame2", "frame3", "frame10"]);
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Reorder photos")
            );

            editor.restore_history(Direction::Undo, cx);
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .photo_ids()
                    .collect::<Vec<_>>(),
                [d, b, c, a]
            );
            assert_eq!(editor.document.view().id(), Some(a));
            assert_eq!(editor.export_ids(Scope::Selected), [d, a]);
            assert!(visit.is_live());
            assert!(!editor.document.view().loading());

            editor.restore_history(Direction::Redo, cx);
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .photo_ids()
                    .collect::<Vec<_>>(),
                [b, d, a, c]
            );
        });
    });
}

#[test]
fn unchanged_and_stale_moves_are_not_edits() {
    let (editor, _directory) = fixture(&["a.dng", "b.dng", "c.dng"]);
    let [a, b, c] = editor
        .document
        .accepted()
        .project
        .photo_ids()
        .collect::<Vec<_>>()[..]
    else {
        panic!("three photos")
    };
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            let order = &editor.document.roll_order;
            let context = editor.context(cx);
            order.move_photos(&[a, b, c], &HashSet::from([a]), 0, &context);
            assert_eq!(editor.history_label(Direction::Undo), None);

            // A drop computed against a different roll must not overwrite this one.
            order.move_photos(&[b, a, c], &HashSet::from([a]), 3, &context);
            assert_eq!(editor.export_ids(Scope::All), [a, b, c]);
            assert_eq!(editor.history_label(Direction::Undo), None);

            order.move_photos(&[a, b, c], &HashSet::from([a]), 3, &context);
            assert_eq!(editor.export_ids(Scope::All), [b, c, a]);
        });
    });
}
