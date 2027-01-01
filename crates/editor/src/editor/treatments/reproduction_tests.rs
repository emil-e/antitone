use super::*;
use crate::{
    application::test_support::with_application,
    colour_treatments::{
        colour_film::Negative,
        frontier::{self, Variant},
        reproduction::Selection,
    },
    editor::{history::Direction, tests::fixture},
};

#[test]
fn selection_snapshot_undo_and_redo_need_no_renderer_or_worker_turn() {
    let mut editor = fixture();
    editor.document.fixture().project.rendering.lut = Some(tests::asset(0.5));
    let before = editor.document.accepted().project.clone();
    let negative = Some(Negative::from_id("kodak_portra_400").unwrap());
    let a = Selection::Frontier(frontier::Selection {
        negative,
        variant: Variant::Standard,
    });
    let b = Selection::Frontier(frontier::Selection {
        negative,
        variant: Variant::Soft,
    });
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.select_reproduction(Some(a));
            let captured = editor.document.capture();
            editor.select_reproduction(Some(b));
            assert_eq!(captured.project.rendering.reproduction, Some(a.record()));
            assert_eq!(
                editor.document.accepted().project.rendering.reproduction,
                Some(b.record())
            );
            assert_eq!(editor.history_label(Direction::Undo), Some("Reproduction"));
            assert!(editor.activities.view().is_none());

            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.document.accepted().project, captured.project);
            editor.restore_history(Direction::Undo, cx);
            assert_eq!(editor.document.accepted().project, before);
            editor.restore_history(Direction::Redo, cx);
            assert_eq!(editor.document.accepted().project, captured.project);
            assert!(!editor.dialogs.is_open());
        });
    });
}

#[test]
fn a_deferred_device_failure_warns_and_previews_the_import_without_rewriting_history() {
    use crate::editor::export::{Draft, Kind, Scope};

    // The proxy and imported cube fit; the catalogue's 65³ float4 nodes do not.
    let (mut editor, scheduler) = tests::editor_with_limits(wgpu::Limits {
        max_storage_buffer_binding_size: 4 * 1024 * 1024,
        ..Default::default()
    });
    crate::editor::tests::with_registered_photo(&mut editor);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    let imported = tests::asset(0.35);
    editor.document.fixture().project.rendering.lut = Some(imported.clone());
    let print = Selection::BlackAndWhitePrint(
        crate::colour_treatments::monochrome::Paper::default().into(),
    );
    editor.select_reproduction(Some(print));
    let accepted = editor.document.accepted().project.clone();
    assert_eq!(accepted.rendering.reproduction, Some(print.record()));
    assert!(editor.project_treatment_issue().is_none());

    let id = accepted.photo_ids().next().unwrap();
    let recipe = Arc::new(editor.document.accepted().image_recipe(id).unwrap());
    let proxy = crate::scan::CaptureProxy::from_cached(
        [12, 8],
        vec![[0.3, 0.2, 0.1, 0.]; 12 * 8],
        glam::DMat3::IDENTITY,
    )
    .unwrap();
    let display = editor.display.renderer.clone().unwrap();
    let key = editor.document.accepted().capture_key(id).unwrap();
    let camera = crate::editor::tests::fixture_proxy(&display, Arc::new(proxy), &key);
    let mut raster = crate::frame_raster::FrameRaster::full(recipe.composition).unwrap();
    raster.output = camera.size();
    let frame = pollster::block_on(display.request_frame(
        &camera,
        raster,
        crate::rendering::preview::PhotographRequest::Recipe(recipe),
        OutputTarget::Srgb,
    ))
    .unwrap();
    assert!(display.finish_frame(&frame, &|| false).unwrap());
    let applied = frame.look_resources();
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0].id(), imported.id());
    let issue = display.preview_issue(&frame).expect("degraded preview");
    assert_eq!(
        editor.project_treatment_issue().unwrap().cause(),
        issue.cause()
    );
    assert!(issue.cause().to_string().contains("limits"));
    assert_eq!(editor.document.accepted().project, accepted);
    assert_eq!(editor.history_label(Direction::Undo), Some("Reproduction"));

    let directory = tempfile::tempdir().unwrap();
    let mut draft = Draft::new(OutputTarget::Srgb, directory.path().to_owned());
    draft.scope = Scope::All;
    draft.kind = Kind::Exr;
    let error = editor.capture_export(&draft).err().unwrap().to_string();
    assert!(error.contains(&issue.cause().to_string()), "{error}");

    editor.select_reproduction(None);
    assert!(editor.project_treatment_issue().is_none());
    assert_eq!(editor.capture_export(&draft).unwrap().photos.len(), 1);
    assert_eq!(
        display.preview_issue(&frame).unwrap().cause(),
        issue.cause()
    );
    scheduler.close();
}

#[test]
fn a_reproduction_edit_supersedes_a_preview_without_accepting_it() {
    let editor = fixture();
    let before = editor.document.accepted().project.clone();
    let edit = editor.preview_exposure();
    let selection = Selection::BlackAndWhitePrint(
        crate::colour_treatments::monochrome::Paper::default().into(),
    );
    editor.select_reproduction(Some(selection));
    assert!(editor.commit_project(edit).is_err());
    let mut expected = before;
    expected.rendering.reproduction = Some(selection.record());
    assert_eq!(editor.document.accepted().project, expected);
    assert!(!editor.dialogs.is_open());
    assert_eq!(editor.history_label(Direction::Undo), Some("Reproduction"));
}
