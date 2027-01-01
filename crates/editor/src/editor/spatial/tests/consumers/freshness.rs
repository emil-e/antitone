use super::*;
use crate::editor::analysis;

#[test]
fn a_completed_reply_cannot_publish_after_a_peer_changes_or_the_roll_grows() {
    for add_peer in [false, true] {
        let (scheduler, _) = observed();
        let mut editor = fixture(scheduler.clone());
        let accepted = editor.document.accepted().project.clone();
        let peer = accepted.photos[1].id;
        let metadata = supplied(&mut editor);
        *editor.document.spatial.store() = crate::spatial_metadata::Store::default();
        let reply = programmed(&mut editor);
        editor.select_active_photo_only();

        with_application(editor, |app| {
            app.enter(|editor, cx| {
                auto_crop::start_review(
                    editor,
                    editor
                        .document
                        .accepted()
                        .project
                        .photo_ids()
                        .filter(|id| editor.document.selection().contains(*id))
                        .collect(),
                    cx,
                );
                assert!(
                    editor.document.spatial.preparing(),
                    "positive control must start the producer, not use the ready shortcut"
                );
                assert!(
                    !editor.document.spatial.has_reply(),
                    "producer must capture the programmed reply"
                );
                if add_peer {
                    let mut new_peer = editor
                        .document
                        .accepted()
                        .project
                        .photo(peer)
                        .unwrap()
                        .clone();
                    let crate::project::Source::Capture(capture) = &mut new_peer.source else {
                        unreachable!()
                    };
                    capture.path = capture.path.with_file_name("patches.dng");
                    editor
                        .document
                        .fixture()
                        .project
                        .add_photo(new_peer)
                        .unwrap();
                    // Only the two original developments are known. Their bindings still match.
                    assert_eq!(editor.document.accepted().spatial_inputs().len(), 2);
                } else {
                    editor
                        .document
                        .fixture()
                        .project
                        .photo_mut(peer)
                        .unwrap()
                        .source = crate::project::Source::capture("unavailable.dng".into());
                }
            });
            reply.send(Ok(Some(metadata))).unwrap();
            app.run_until(LIMIT, |editor| !editor.document.auto_crop.active());
            app.read(|editor| {
                assert!(editor.document.spatial.ready().roll.is_none());
                assert!(
                    !editor.document.auto_crop.reviewing(),
                    "stale peer dimensions reached a consumer"
                );
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .photo(accepted.photos[0].id)
                        .unwrap()
                        .crop,
                    accepted.photos[0].crop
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
            let photos = editor.document.accepted().project.photo_ids().collect();
            auto_crop::start_review(editor, photos, cx);
            assert!(editor.document.auto_crop.active());
            assert!(!editor.document.spatial.preparing());
            assert_eq!(supplied(editor), original);
        });
        app.run_until(LIMIT, |editor| !editor.document.auto_crop.active());
        app.read(|editor| {
            assert_eq!(*editor.document.spatial.ready(), original);
            assert!(!editor.document.auto_crop.reviewing());
        });
    });
    scheduler.close();
}

#[test]
fn analysis_verification_checks_offscreen_supporting_geometry_before_review() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let peer = editor.document.accepted().project.photos[1].id;
    supplied(&mut editor);
    let mut request = analysis::testing::reviewed(editor.analysis_request().unwrap(), |_| {
        crate::scan_regions::Areas::default()
    });
    assert_ne!(editor.document.view().id(), Some(peer));
    assert!(analysis::verify(&request).is_ok());
    request.document.project.photo_mut(peer).unwrap().source =
        crate::project::Source::capture("unavailable.dng".into());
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
            .photos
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
        for capture in document.project.captures_mut() {
            capture.path = capture.path.file_name().unwrap().into();
        }
        document.register_photos();
    }

    let metadata = supplied(&mut editor);
    *editor.document.spatial.store() = crate::spatial_metadata::Store::default();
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
                editor.document.accepted().project.photo_ids().collect(),
                cx,
            );
            let written = editor.document.capture().save(&path, Save::New).unwrap();
            editor.document.accept_save(written);
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .captures()
                    .all(|capture| capture.path.is_relative())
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
