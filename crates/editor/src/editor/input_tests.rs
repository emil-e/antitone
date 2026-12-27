use super::*;

mod interpretation;
use crate::{
    application::test_support::with_application, flat_field::FlatFieldSettings, project::Save,
};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

fn fixture() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng")
}

#[test]
fn missing_photos_do_not_gate_input_intent_save_or_undo_without_services_or_gpu() {
    let directory = tempfile::tempdir().unwrap();
    let paths: Vec<_> = ["first.dng", "second.dng"]
        .map(|name| {
            let path = directory.path().join(name);
            std::fs::copy(fixture(), &path).unwrap();
            path
        })
        .into();
    let mut document = Document::default();
    document.import(&paths).unwrap();
    document.project.input.film_baseline_mut().unwrap().exposure = 0.375;
    document
        .project
        .input
        .scan_orientation_mut()
        .unwrap()
        .turn_clockwise();
    let selected = document.project.sources[1].id;
    let [x, y, width, height] = document.fixture_area(selected);
    let source = document.project.source_mut(selected).unwrap();
    source.crop = Some(crate::crop::Crop {
        center: [f64::from(x + width / 2), f64::from(y + height / 2)],
        size: [16, 16],
        angle: 0.,
    });
    document = document
        .save(&directory.path().join("before.antitone"), Save::New)
        .unwrap();
    let before = document.project.clone();
    for path in &paths {
        std::fs::remove_file(path).unwrap();
    }
    let mut editor = Editor::state();
    editor.document = document.into();
    editor.document.view().set_id(Some(selected));
    editor.document.view().viewport_mut().zoom = Some(2.25);
    editor.document.negative.hold_midtone_colour = false;
    let previous = editor.visit_lifetime();
    assert!(editor.source_backend.is_none());
    assert!(editor.document.view().preview().working.device().is_none());
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_input(InputSettings::Digital {}, cx));
        app.update(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(previous.is_live());
            assert!(editor.dialogs.is_open());
            editor.dialogs.answer_for_test("Switch stage");
        });
        app.run_until(Duration::from_secs(5), |editor| {
            editor.document.input_change.is_none()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input,
                InputSettings::Digital {}
            );
            assert!(!previous.is_live());
            assert!(!editor.document.negative.hold_midtone_colour);
            assert_eq!(editor.document.accepted().project.sources, before.sources);
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .is_default()
            );
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .scan_orientation()
                    .is_identity()
            );
            assert_eq!(editor.document.view().id(), Some(selected));
            assert!(editor.document.view().viewport().zoom.is_none());
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .flat_field()
                    .is_none()
            );
            assert!(!editor.editing());
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Input stage")
            );
            let saved = editor
                .document
                .capture()
                .save(&directory.path().join("intent.antitone"), Save::New)
                .unwrap();
            let opened = Document::open(saved.path.as_ref().unwrap()).unwrap();
            assert_eq!(opened.project, saved.project);
            assert!(!opened.dirty());
            assert!(opened.image_recipe(selected).is_err());
        });
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.view().loading()
        });
        app.enter(|editor, cx| {
            editor.document.view().viewport_mut().zoom = Some(3.);
            editor.restore_history(history::Direction::Undo, cx);
        });
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(!editor.document.negative.hold_midtone_colour);
            assert_eq!(editor.document.view().id(), Some(selected));
            assert!(editor.document.view().viewport().zoom.is_none());
            assert!(!editor.document.dirty());
            assert!(editor.history_label(history::Direction::Undo).is_none());
        });
        app.enter(|editor, cx| {
            editor.document.view().viewport_mut().zoom = Some(3.);
            editor.restore_history(history::Direction::Redo, cx);
        });
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input,
                InputSettings::Digital {}
            );
            assert_eq!(editor.document.accepted().project.sources, before.sources);
            assert_eq!(editor.document.view().id(), Some(selected));
            assert!(editor.document.view().viewport().zoom.is_none());
        });
    });
}

fn map_only_editor() -> Editor {
    let mut editor = Editor::state();
    assert!(
        !editor
            .document
            .accepted()
            .project
            .input
            .has_stage_settings()
    );
    *editor
        .document
        .fixture()
        .project
        .input
        .flat_field_mut()
        .unwrap() = Some(FlatFieldSettings::new(
        "reference.dng",
        Arc::new(
            crate::flat_field::FlatField::from_nodes(
                [0, 0, 16, 16],
                [2, 2],
                vec![DVec3::splat(1.1); 4],
            )
            .unwrap(),
        ),
    ));
    assert!(
        editor
            .document
            .accepted()
            .project
            .input
            .has_stage_settings()
    );
    editor
}

#[test]
fn map_only_switch_owns_one_edit_across_confirmation_and_cancel_is_lossless() {
    with_application(map_only_editor(), |app| {
        let before = app.read(|editor| editor.document.accepted().project.clone());
        app.enter(|editor, cx| editor.request_input(InputSettings::Digital {}, cx));
        app.read(|editor| {
            assert!(editor.dialogs.is_open());
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.workspace_input.is_blocked());
            assert!(editor.document.editing.project_preview().active());
            assert!(!editor.editing());
            assert!(editor.history_label(history::Direction::Undo).is_none());
        });
        app.update(|editor| {
            editor.dialogs.answer_for_test("Cancel");
        });
        app.run_until(Duration::from_secs(5), |editor| {
            editor.document.input_change.is_none()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(!editor.editing());
            assert!(editor.history_label(history::Direction::Undo).is_none());
        });
        app.enter(|editor, cx| editor.request_input(InputSettings::Digital {}, cx));
        app.update(|editor| editor.dialogs.answer_for_test("Switch stage"));
        app.run_until(Duration::from_secs(5), |editor| {
            editor.document.input_change.is_none()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input,
                InputSettings::Digital {}
            );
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
                editor.history_label(history::Direction::Undo),
                Some("Input stage")
            );
        });
    });
}

#[test]
fn replacing_the_document_retires_the_input_continuation_but_not_its_unanswered_dialog() {
    with_application(map_only_editor(), |app| {
        app.enter(|editor, cx| editor.request_input(InputSettings::Digital {}, cx));
        app.update(|editor| editor.new_project());
        let replacement = app.read(|editor| editor.document.accepted().project.clone());
        app.update(|editor| editor.dialogs.answer_for_test("Switch stage"));
        app.pump();
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, replacement);
            assert!(editor.document.accepted().project.input.is_negative());
            assert!(!editor.editing());
            assert!(editor.history_label(history::Direction::Undo).is_none());
        });
    });
}

fn camera_thumbnail_proxy(
    document: &Document,
    id: SourceId,
    acquisition: &crate::acquisition::Acquisition,
) -> Arc<crate::source::SourceProxy> {
    let key = crate::thumbnails::ThumbnailSourceKey::for_document(
        document.project.source(id).unwrap(),
        document,
    );
    pollster::block_on(crate::thumbnails::prepare_proxy(
        &key,
        &document.source_path(id).unwrap(),
        acquisition,
        source_loading::Priority::Visible,
        None,
    ))
    .unwrap()
}

#[test]
fn acquisition_shares_lazy_wb_in_session_and_resolves_again_after_reopen() {
    let raw = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let changed = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [4, 1, 2]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("photo.dng");
    std::fs::copy(raw.path(), &path).unwrap();
    let mut document = Document::default();
    document.import(std::slice::from_ref(&path)).unwrap();
    document.project.input = InputSettings::Digital {};
    document = document
        .save(&directory.path().join("intent.antitone"), Save::New)
        .unwrap();
    let scope: DocumentScope = document.into();
    let before = scope.accepted().project.clone();
    let id = before.sources[0].id;
    let second = scope.capture();
    assert!(scope.accepted().known_development(id).is_err());
    assert!(second.known_development(id).is_err());
    let starts = Arc::new(AtomicUsize::new(0));
    let observed = starts.clone();
    let loader = source_loading::SourceLoader::new();
    let backend =
        source::provider_fixture::ProviderFixture::observing(loader.provider(None), move |_, _| {
            observed.fetch_add(1, Ordering::SeqCst);
        });
    let acquisition = crate::acquisition::Acquisition::new(backend, scope.cache.clone(), None);
    let load = source::acquire(&scope.accepted(), id, acquisition.photos.sources.clone()).unwrap();
    let photo = pollster::block_on(load).unwrap();
    let scan = photo.developed;
    assert_eq!(scan.white_balance(), [2., 1., 3., 1.]);
    assert_eq!(
        second.known_development(id).unwrap().white_balance,
        scan.white_balance()
    );
    let proxy = camera_thumbnail_proxy(&scope.accepted(), id, &acquisition);
    assert!(proxy.dimensions().into_iter().all(|side| side > 0));
    assert_eq!(
        starts.load(Ordering::SeqCst),
        1,
        "the live source lease must satisfy proxy demand"
    );
    let point = [
        scan.area().x + scan.area().width / 2,
        scan.area().y + scan.area().height / 2,
    ];
    let pixel = scan.pixel(point[0], point[1]).unwrap();
    assert!(pixel.min_element() > 0.);
    assert_eq!(scope.accepted().project, before);
    assert!(
        !scope.dirty(),
        "recording initialization is not a user edit"
    );
    std::fs::remove_file(&path).unwrap();
    let saved = scope
        .capture()
        .save(&directory.path().join("resolved.antitone"), Save::New)
        .unwrap();
    let reopened = Document::open(saved.path.as_ref().unwrap()).unwrap();
    assert!(!reopened.dirty());
    assert!(reopened.image_recipe(id).is_err());
    std::fs::copy(changed.path(), &path).unwrap();
    let changed_default = DevelopedSource::open(&path, None).unwrap();
    assert_ne!(
        changed_default.pixel(point[0], point[1]).unwrap(),
        pixel,
        "the replacement fixture must expose as-shot WB drift"
    );
    let reopened: DocumentScope = reopened.into();
    let cold = source_loading::SourceLoader::new();
    let acquired = prepare_source(&reopened.accepted(), id, &cold, None);
    assert_eq!(acquired.developed.white_balance(), [4., 1., 2., 1.]);
    assert_eq!(
        acquired.developed.pixel(point[0], point[1]).unwrap(),
        changed_default.pixel(point[0], point[1]).unwrap(),
    );
    cold.close();
    loader.close();
}

fn editor_with_loader(loader: source_loading::SourceLoader, document: Document) -> Editor {
    let mut editor = super::tests::authored_fixture(&[]);
    editor.set_source_backend(Some(loader.provider(None)), None);
    editor.source_loader = Some(loader);
    editor.document = editor.replacement(document);
    assert!(editor.document.view().preview().working.device().is_some());
    editor
}

#[test]
fn input_accepts_while_old_acquisition_delivery_is_held_and_only_the_new_wb_can_present() {
    use source::provider_fixture::ProviderFixture;
    let raw = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let mut document = Document::default();
    document.import(&[raw.path().into()]).unwrap();
    let loader = source_loading::SourceLoader::new();
    let mut editor = editor_with_loader(loader.clone(), document);
    let (provider, held) = ProviderFixture::holding_after_acquisition(
        editor.source_backend.clone().unwrap(),
        |_, priority| priority == source_loading::Priority::Foreground,
    );
    editor.set_source_backend(Some(provider), None);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.browse_photo(editor.document.accepted().project.sources[0].id, cx)
        });
        let old = held.wait_in(app, Duration::from_secs(15));
        let old_view = app.read(|editor| editor.visit_lifetime());
        app.enter(|editor, cx| editor.request_input(InputSettings::Digital {}, cx));
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input,
                InputSettings::Digital {}
            );
            assert!(!old_view.is_live());
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Input stage")
            );
        });
        let new = held.wait_in(app, Duration::from_secs(15));
        assert_ne!(
            old.key, new.key,
            "the selected WB requires different development"
        );
        assert!(old.is_retired());
        assert!(
            !old.resume(),
            "old acquisition cannot deliver into the new visit"
        );
        assert!(new.resume());
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            let ready = editor.document.view().loaded().expect("new interpretation");
            assert_eq!(ready.developed.white_balance(), [2., 1., 3., 1.]);
            assert_eq!(
                ready.key.development().mode,
                crate::source::DevelopmentWhiteBalance::AsShot
            );
            assert_eq!(
                editor.document.accepted().project.input,
                InputSettings::Digital {}
            );
        });
    });
    loader.close();
}

#[test]
fn missing_and_corrupt_photos_fail_locally_while_mixed_camera_photos_load_after_switch() {
    let good = crate::raw_fixture::bayer_dng();
    let different = crate::raw_fixture::bayer_dng_with_camera(
        [1800, 2200, 2800],
        [1., 0., 0., 0., 0.9, 0., 0., 0., 1.1],
    );
    let directory = tempfile::tempdir().unwrap();
    let paths: Vec<_> = ["good.dng", "missing.dng", "corrupt.dng", "other-camera.dng"]
        .map(|name| directory.path().join(name))
        .into();
    for path in &paths[..3] {
        std::fs::copy(good.path(), path).unwrap();
    }
    std::fs::copy(different.path(), &paths[3]).unwrap();
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document.import(&paths).unwrap();
    let accepted_sources = document.project.sources.clone();
    let ids: Vec<_> = document.project.source_ids().collect();
    std::fs::remove_file(&paths[1]).unwrap();
    std::fs::write(&paths[2], b"not a RAW file").unwrap();
    let loader = source_loading::SourceLoader::new();
    with_application(editor_with_loader(loader.clone(), document), |app| {
        app.enter(|editor, cx| editor.request_input(InputSettings::default(), cx));
        app.read(|editor| {
            assert!(editor.document.accepted().project.input.is_negative());
            assert_eq!(editor.document.accepted().project.sources, accepted_sources);
        });
        app.enter(|editor, cx| editor.browse_photo(ids[0], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        let pixels = app.read(|editor| editor.document.view().loaded().unwrap().developed.clone());
        for (&id, path) in ids[1..3].iter().zip(&paths[1..3]) {
            app.enter(|editor, cx| editor.browse_photo(id, cx));
            app.run_until(Duration::from_secs(15), |editor| {
                !editor.document.view().loading()
            });
            app.read(|editor| {
                assert!(
                    editor.document.view().loaded().is_none(),
                    "{}",
                    path.display()
                );
                assert!(
                    editor
                        .status
                        .get()
                        .contains(path.file_name().unwrap().to_str().unwrap()),
                    "{}",
                    editor.status
                );
                assert!(editor.document.accepted().project.input.is_negative());
                assert_eq!(editor.document.accepted().project.sources, accepted_sources);
                assert_eq!(editor.document.view().id(), Some(id));
            });
        }
        app.enter(|editor, cx| editor.browse_photo(ids[3], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            let ready = editor.document.view().loaded().unwrap();
            assert_eq!(ready.developed.white_balance(), crate::source::UNITY_WB);
            assert!(editor.document.accepted().project.input.is_negative());
        });
        app.enter(|editor, cx| editor.browse_photo(ids[0], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            let ready = editor.document.view().loaded().unwrap();
            assert!(
                Arc::ptr_eq(&pixels, &ready.developed),
                "compatible live cache inputs remain reusable after other photos fail"
            );
            assert_eq!(ready.developed.white_balance(), crate::source::UNITY_WB);
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Input stage")
            );
        });
    });
    loader.close();
}
