use super::*;
use crate::editor::{
    export::{Draft, Scope},
    history::Direction,
};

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
    let mut editor = crate::editor::tests::fixture();
    editor.document.import(&paths).unwrap();
    (editor, directory)
}

#[test]
fn property_sorts_are_stable_and_keep_undated_photos_last_in_both_directions() {
    let (mut editor, _directory) =
        fixture(&["frame10.dng", "Frame2.dng", "frame3.dng", "frame1.dng"]);
    let [a, b, c, d] = editor.document.project.source_ids().collect::<Vec<_>>()[..] else {
        panic!("four photos")
    };
    for (id, timestamp) in [(b, 20250102090000), (d, 20250101090000)] {
        editor.document.project.source_mut(id).unwrap().capture_time =
            Some(timestamp.try_into().unwrap());
    }
    let project = &editor.document.project;
    assert_eq!(Sort::NameAscending.ids(project).as_ref(), [d, b, c, a]);
    assert_eq!(Sort::NameDescending.ids(project).as_ref(), [a, c, b, d]);
    assert_eq!(Sort::CaptureOldest.ids(project).as_ref(), [d, b, a, c]);
    assert_eq!(Sort::CaptureNewest.ids(project).as_ref(), [b, d, a, c]);
    assert_eq!(project.source_ids().collect::<Vec<_>>(), [a, b, c, d]);
}

#[test]
fn capture_sort_uses_dates_from_completed_headers_without_requesting_other_headers() {
    let raw = crate::raw_fixture::bayer_dng_with_exif_date(36867, b"2025:01:02 09:00:00\0");
    let other = crate::raw_fixture::bayer_dng_with_exif_date(36867, b"2025:01:01 09:00:00\0");
    let mut document = Document::default();
    document
        .import_with_progress(
            &[other.path().into(), raw.path().into()],
            &Default::default(),
            |_, _| {},
        )
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let before = directory.path().join("before.antitone");
    document.save(&before, crate::project::Save::New).unwrap();
    let mut scope =
        super::super::document_scope::DocumentScope::from(Document::open(&before).unwrap());
    let [first, second] = scope.project.source_ids().collect::<Vec<_>>()[..] else {
        panic!("two photos")
    };
    let waiting = scope.source_input(first).unwrap();
    let dated = scope.source_input(second).unwrap();
    scope.roll_order.sort = Sort::CaptureOldest;
    assert_eq!(scope.displayed_order(), [first, second]);
    pollster::block_on(dated.development().unwrap().acquire()).unwrap();
    assert_eq!(scope.displayed_order(), [second, first]);
    assert!(waiting.cached_key().is_none());
    assert!(!scope.dirty());

    let path = directory.path().join("roll.antitone");
    scope
        .capture()
        .save(&path, crate::project::Save::New)
        .unwrap();
    let opened = Document::open(&path).unwrap();
    assert_eq!(opened.project.source(first).unwrap().capture_time, None);
    assert_eq!(
        opened.project.source(second).unwrap().capture_time,
        Some(20250102090000.try_into().unwrap())
    );
    assert_eq!(
        opened.project.source_ids().collect::<Vec<_>>(),
        [first, second]
    );
}

#[test]
fn dropping_a_selected_block_uses_display_order_and_history_restores_the_saved_sequence() {
    let (mut editor, directory) =
        fixture(&["frame10.dng", "frame2.dng", "frame3.dng", "frame1.dng"]);
    let [a, b, c, d] = editor.document.project.source_ids().collect::<Vec<_>>()[..] else {
        panic!("four photos")
    };
    editor.document.visit.current_source = Some(a);
    editor.document.roll_order.sort = Sort::NameAscending;
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.select_roll_photo(0, egui::Modifiers::COMMAND, cx);
            let visit = editor.visit_lifetime();
            assert_eq!(editor.export_ids(Scope::All), [d, b, c, a]);
            assert_eq!(editor.export_ids(Scope::Selected), [d, a]);
            let mut draft = Draft::new(OutputTarget::Srgb, directory.path().to_owned());
            draft.scope = Scope::All;
            let export = editor.capture_export(&draft).unwrap();
            editor.document.roll_order.drag = Some(Drag::new(
                editor.document.displayed_order(),
                d,
                &editor.document.roll_selection,
                String::new(),
                None,
            ));
            editor.drop_photo_order(2);
            assert_eq!(editor.document.roll_order.sort, Sort::Custom);
            assert_eq!(
                editor.document.project.source_ids().collect::<Vec<_>>(),
                [b, d, a, c]
            );
            assert_eq!(editor.export_ids(Scope::Selected), [d, a]);
            assert_eq!(editor.document.visit.current_source, Some(a));
            assert!(visit.upgrade().is_some());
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

            editor.document.roll_order.sort = Sort::NameDescending;
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(
                editor.document.project.source_ids().collect::<Vec<_>>(),
                [a, b, c, d]
            );
            assert_eq!(editor.document.roll_order.sort, Sort::Custom);
            assert_eq!(editor.document.visit.current_source, Some(a));
            assert_eq!(editor.export_ids(Scope::Selected), [a, d]);

            editor.restore_history(Direction::Redo, cx);
            assert_eq!(
                editor.document.project.source_ids().collect::<Vec<_>>(),
                [b, d, a, c]
            );
            assert_eq!(editor.document.roll_order.sort, Sort::Custom);
        });
    });
}

#[test]
fn dropping_at_the_same_position_does_not_replace_custom_or_switch_view() {
    let (mut editor, _directory) = fixture(&["frame10.dng", "frame2.dng"]);
    let [a, b] = editor.document.project.source_ids().collect::<Vec<_>>()[..] else {
        panic!("two photos")
    };
    editor.document.roll_order.sort = Sort::NameAscending;
    editor.document.roll_order.drag = Some(Drag::new(
        vec![b, a],
        b,
        &editor.document.roll_selection,
        String::new(),
        None,
    ));
    editor.drop_photo_order(0);
    assert_eq!(
        editor.document.project.source_ids().collect::<Vec<_>>(),
        [a, b]
    );
    assert_eq!(editor.document.roll_order.sort, Sort::NameAscending);
    assert_eq!(editor.history_label(Direction::Undo), None);
}
