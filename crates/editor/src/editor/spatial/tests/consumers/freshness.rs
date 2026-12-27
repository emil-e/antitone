use super::*;
use crate::editor::analysis;

#[test]
fn a_completed_reply_cannot_publish_after_a_peer_changes_or_the_roll_grows() {
    for add_peer in [false, true] {
        let (scheduler, _) = observed();
        let mut editor = fixture(scheduler.clone());
        let accepted = editor.document.accepted().project.clone();
        let peer = accepted.sources[1].id;
        let metadata = supplied(&mut editor);
        *editor.document.photos.spatial.store() = crate::spatial_metadata::Store::default();
        let reply = programmed(&mut editor);
        editor.document.roll_selection = Default::default();
        editor
            .document
            .roll_selection
            .reconcile(&accepted, editor.document.selected_id());

        with_application(editor, |app| {
            app.enter(|editor, cx| {
                auto_crop::start_review(
                    editor,
                    editor
                        .document
                        .accepted()
                        .project
                        .source_ids()
                        .filter(|id| editor.document.roll_selection.contains(*id))
                        .collect(),
                    cx,
                );
                assert!(
                    editor.document.photos.spatial.preparing(),
                    "positive control must start the producer, not use the ready shortcut"
                );
                assert!(
                    !editor.document.photos.spatial.has_reply(),
                    "producer must capture the programmed reply"
                );
                if add_peer {
                    let mut new_peer = editor
                        .document
                        .accepted()
                        .project
                        .source(peer)
                        .unwrap()
                        .clone();
                    new_peer.path = new_peer.path.with_file_name("patches.dng");
                    editor
                        .document
                        .fixture()
                        .project
                        .add_source(new_peer)
                        .unwrap();
                    // Only the two original developments are known. Their bindings still match.
                    assert_eq!(editor.document.accepted().spatial_inputs().len(), 2);
                } else {
                    editor
                        .document
                        .fixture()
                        .project
                        .source_mut(peer)
                        .unwrap()
                        .path = "unavailable.dng".into();
                }
            });
            reply.send(Ok(Some(metadata))).unwrap();
            app.run_until(LIMIT, |editor| !editor.document.auto_crop.active());
            app.read(|editor| {
                assert!(editor.document.photos.spatial.ready().roll.is_none());
                assert!(
                    !editor.document.auto_crop.reviewing(),
                    "stale peer dimensions reached a consumer"
                );
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .source(accepted.sources[0].id)
                        .unwrap()
                        .crop,
                    accepted.sources[0].crop
                );
                assert!(
                    editor
                        .document
                        .capture()
                        .ready_spatial_metadata()
                        .roll
                        .is_none()
                );
            });
        });
        scheduler.close();
    }
}

#[test]
fn a_ready_waiter_cannot_resume_against_a_replacement_publication() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let original = supplied(&mut editor);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            let photos = editor.document.accepted().project.source_ids().collect();
            auto_crop::start_review(editor, photos, cx);
            assert!(editor.document.auto_crop.active());
            assert!(!editor.document.photos.spatial.preparing());
            assert_eq!(supplied(editor), original);
        });
        app.run_until(LIMIT, |editor| !editor.document.auto_crop.active());
        app.read(|editor| {
            assert_eq!(*editor.document.photos.spatial.ready(), original);
            assert!(!editor.document.auto_crop.reviewing());
        });
    });
    scheduler.close();
}

#[test]
fn analysis_verification_checks_offscreen_supporting_geometry_before_review() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let peer = editor.document.accepted().project.sources[1].id;
    supplied(&mut editor);
    let mut request = analysis::testing::reviewed(editor.analysis_request().unwrap(), |_| {
        crate::scan_regions::Areas::default()
    });
    assert_ne!(editor.document.view().id(), Some(peer));
    assert!(analysis::verify(&request).is_ok());
    request.document.project.source_mut(peer).unwrap().path = "unavailable.dng".into();
    assert!(matches!(
        analysis::verify(&request),
        Err(crate::Error::UnusableSample(
            "supporting spatial inputs changed since analysis preparation"
        ))
    ));
    assert!(
        editor
            .document
            .accepted()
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
    {
        let mut document = editor.document.fixture();
        document.path = Some(root.join("origin.antitone"));
        for source in &mut document.project.sources {
            source.path = source.path.file_name().unwrap().into();
        }
        document.capture_source_files().unwrap();
    }

    let metadata = supplied(&mut editor);
    *editor.document.photos.spatial.store() = crate::spatial_metadata::Store::default();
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
                editor.document.accepted().project.source_ids().collect(),
                cx,
            );
            let written = editor.document.capture().save(&path, Save::New).unwrap();
            editor.document.accept_save(written);
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .sources
                    .iter()
                    .all(|source| source.path.is_relative())
            );
        });
        reply.send(Ok(Some(metadata.clone()))).unwrap();
        app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
        app.read(|editor| {
            assert_eq!(*editor.document.photos.spatial.ready(), metadata);
            assert!(editor.document.auto_crop.reviewing(), "{}", editor.status);
            assert!(!editor.document.dirty());
        });
    });
    scheduler.close();
}
