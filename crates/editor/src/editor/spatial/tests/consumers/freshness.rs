use super::*;
use crate::editor::analysis;

#[test]
fn a_completed_reply_cannot_publish_after_supporting_geometry_changes() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let peer = editor.document.state.project.order[1];
    let metadata = supplied(&mut editor);
    editor.document.spatial = crate::spatial_metadata::Store::default();
    let reply = programmed(&mut editor);
    editor.document.roll_selection = Default::default();
    editor.document.roll_selection.reconcile(
        &editor.document.state.project.order,
        editor.document.visit.current_source,
    );
    let accepted = editor.document.state.project.clone();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor
                    .document
                    .project
                    .order
                    .iter()
                    .copied()
                    .filter(|id| editor.document.roll_selection.contains(*id))
                    .collect(),
                "Entry selection",
                cx,
            );
            assert!(
                editor.document.spatial_preparing.is_some(),
                "positive control must start the producer, not use the ready shortcut"
            );
            assert!(
                editor.document.spatial_reply.is_none(),
                "producer must capture the programmed reply"
            );
            editor
                .document
                .project
                .source_mut(peer)
                .unwrap()
                .development
                .active_area[2] -= 1;
        });
        reply.send(Ok(Some(metadata))).unwrap();
        app.run_until(LIMIT, |editor| !editor.document.auto_crop.active());
        app.read(|editor| {
            assert!(
                !editor.document.auto_crop.reviewing(),
                "stale peer dimensions reached a consumer"
            );
            assert_eq!(
                editor
                    .document
                    .project
                    .source(accepted.order[0])
                    .unwrap()
                    .crop,
                accepted.sources[0].crop
            );
            assert!(
                editor
                    .document
                    .capture()
                    .ready_spatial_metadata()
                    .groups
                    .is_empty()
            );
        });
    });
    scheduler.close();
}

#[test]
fn analysis_verification_checks_hidden_dimension_supporters_not_only_visible_sampling_files() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let peer = editor.document.state.project.order[1];
    supplied(&mut editor);
    editor.document.state.project.order.truncate(1);
    let mut request = editor.analysis_request().unwrap();
    assert!(analysis::verify(&request).is_ok());
    request
        .document
        .project
        .source_mut(peer)
        .unwrap()
        .development
        .active_area[2] -= 1;
    assert!(
        analysis::verify(&request).is_err(),
        "a hidden supporting observation is still a real dependency"
    );
    assert!(
        editor
            .document
            .project
            .sources
            .iter()
            .all(|source| source.crop.is_none())
    );
    scheduler.close();
}

#[test]
fn save_as_rebased_relative_locators_do_not_retire_a_completed_shared_result() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw");
    // Only the locator base is hypothetical; all actual source files remain committed/read-only.
    editor.document.path = Some(root.join("origin.antitone"));
    for source in &mut editor.document.state.project.sources {
        source.path = source.path.file_name().unwrap().into();
    }
    editor.document.capture_source_files().unwrap();
    let metadata = supplied(&mut editor);
    editor.document.spatial = crate::spatial_metadata::Store::default();
    // Keep the saved project on the sources' volume: a relative locator cannot span volumes,
    // and the system temporary directory may live on another drive than the checkout.
    let temporary =
        std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join(".cache");
    std::fs::create_dir_all(&temporary).unwrap();
    let dir = tempfile::Builder::new()
        .prefix("antitone-moved-")
        .tempdir_in(temporary)
        .unwrap();
    let path = dir.path().join("moved.antitone");
    let reply = programmed(&mut editor);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.project.order.clone(),
                "Whole roll",
                cx,
            );
            let written = editor.document.capture().save(&path, Save::New).unwrap();
            editor.document.accept_save(written);
            assert!(
                editor
                    .document
                    .project
                    .sources
                    .iter()
                    .all(|source| source.path.is_relative())
            );
        });
        reply.send(Ok(Some(metadata.clone()))).unwrap();
        app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
        app.read(|editor| {
            assert_eq!(*editor.document.spatial.ready(), metadata);
            assert!(editor.document.auto_crop.reviewing(), "{}", editor.status);
            assert!(!editor.document.dirty());
        });
    });
    scheduler.close();
}
