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
    let selected = document.project.photos[1].id;
    let [x, y, width, height] = document.fixture_area(selected);
    let source = document.project.photo_mut(selected).unwrap();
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
    editor.document.viewer.reset(Some(selected));
    editor.document.view().viewport_mut().zoom = Some(2.25);
    editor.document.negative.hold_midtone_colour = false;
    let previous = editor.visit_lifetime();
    assert!(editor.capture_backend.is_none());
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
            assert_eq!(editor.document.accepted().project.photos, before.photos);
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
            assert_eq!(editor.document.accepted().project.photos, before.photos);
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
    id: PhotoId,
    acquisition: &crate::acquisition::Acquisition,
) -> crate::photo_acquisition::ProxySamples {
    let facts = document.photo_facts(document.project.photo(id).unwrap());
    pollster::block_on(async {
        let request = acquisition
            .photos
            .proxy(facts, capture_loading::Priority::Visible)
            .await
            .unwrap();
        request
            .acquire(
                acquisition.proxies.samples(),
                None,
                crate::editor::tests::fixture_evaluation(),
                &crate::editor::tests::fixture_gpu().1,
            )
            .await
            .unwrap()
            .0
    })
}

#[test]
fn acquisition_shares_inspection_in_session_and_resolves_again_after_reopen() {
    let raw = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let changed = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [4, 1, 2]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("photo.dng");
    std::fs::copy(raw.path(), &path).unwrap();
    let mut document = Document::default();
    document
        .import_with_progress(std::slice::from_ref(&path), &Default::default(), |_, _| {})
        .unwrap();
    document.project.input = InputSettings::Digital {};
    document = document
        .save(&directory.path().join("intent.antitone"), Save::New)
        .unwrap();
    let scope: DocumentScope = document.into();
    let before = scope.accepted().project.clone();
    let id = before.photos[0].id;
    let second = scope.capture();
    assert!(scope.accepted().known_info(id).is_err());
    assert!(second.known_info(id).is_err());
    let starts = Arc::new(AtomicUsize::new(0));
    let observed = starts.clone();
    let loader = capture_loading::CaptureLoader::new();
    let backend =
        source::provider_fixture::ProviderFixture::observing(loader.provider(None), move |_, _| {
            observed.fetch_add(1, Ordering::SeqCst);
        });
    let acquisition = crate::acquisition::Acquisition::new(backend, scope.cache.clone(), None);
    let load = source::acquire(&scope.accepted(), id, acquisition.photos.captures.clone()).unwrap();
    let scan = pollster::block_on(load).unwrap();
    assert_eq!(
        scan.inputs()
            .first()
            .raw()
            .header()
            .colour
            .capture_balance(),
        Some([2., 1., 3.])
    );
    assert_eq!(
        &second.known_info(id).unwrap(),
        scan.key().capture_info().unwrap()
    );
    let first_matrix = scan.transforms().as_shot.unwrap();
    let proxy = camera_thumbnail_proxy(&scope.accepted(), id, &acquisition);
    assert!(proxy.dimensions().into_iter().all(|side| side > 0));
    assert_eq!(
        starts.load(Ordering::SeqCst),
        1,
        "the live source lease must satisfy proxy demand"
    );
    let sample = |source: &Arc<crate::source_recipe::LoadedSource>| {
        let area = source.area();
        crate::sampling::camera::reference(
            source,
            None,
            crate::raw::Rect {
                x: area.x + area.width / 2,
                y: area.y + area.height / 2,
                width: 1,
                height: 1,
            },
            crate::editor::tests::fixture_evaluation(),
            &crate::editor::tests::fixture_gpu().1,
        )
        .unwrap()
    };
    let pixel = sample(&scan);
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
    let reopened: DocumentScope = reopened.into();
    let cold = capture_loading::CaptureLoader::new();
    let acquired = prepare_photo(&reopened.accepted(), id, &cold, None);
    assert_eq!(
        acquired
            .inputs()
            .first()
            .raw()
            .header()
            .colour
            .capture_balance(),
        Some([4., 1., 2.])
    );
    assert_ne!(acquired.transforms().as_shot.unwrap(), first_matrix);
    assert_eq!(
        sample(&acquired),
        pixel,
        "as-shot balance belongs to interpretation"
    );
    cold.close();
    loader.close();
}

fn editor_with_loader(loader: capture_loading::CaptureLoader, document: Document) -> Editor {
    let mut editor = super::tests::authored_fixture(&[]);
    editor.set_capture_backend(Some(loader.provider(None)), None);
    editor.capture_loader = Some(loader);
    editor.document = editor.replacement(document);
    assert!(editor.document.view().preview().working.device().is_some());
    editor
}

#[test]
fn switching_to_digital_shares_the_inflight_capture_and_acquires_the_missing_reference() {
    use source::provider_fixture::ProviderFixture;
    let raw = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let mut document = Document::default();
    document.import(&[raw.path().into()]).unwrap();
    let loader = capture_loading::CaptureLoader::new();
    let mut editor = editor_with_loader(loader.clone(), document);
    let (provider, held) = ProviderFixture::holding_after_acquisition(
        editor.capture_backend.clone().unwrap(),
        |_, priority| priority == capture_loading::Priority::Foreground,
    );
    editor.set_capture_backend(Some(provider), None);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.browse_photo(editor.document.accepted().project.photos[0].id, cx)
        });
        let old = held.wait_in(app, Duration::from_secs(15));
        let original = old.acquired.as_ref().unwrap();
        held.allow_future();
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
        let key = crate::source_recipe::SourceKey::from(old.key.clone());
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            let ready = editor.document.view().loaded().expect("new interpretation");
            assert!(old.is_retired());
            assert!(
                original.ptr_eq(&Arc::downgrade(ready.inputs().first())),
                "no second decode"
            );
            assert_eq!(ready.key(), &key);
            let id = editor.document.view().id().unwrap();
            let document = editor.document.accepted();
            let reference = document.exposure_slot(id).get().unwrap();
            assert_eq!(
                editor
                    .document
                    .photograph()
                    .unwrap()
                    .neutral
                    .starting_exposure(),
                Some(reference)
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
fn stage_changes_and_history_reuse_the_lease_without_optional_retention() {
    #[cfg(target_os = "macos")]
    let raw = crate::exposure_fixture::neutral_dng(1.3);
    #[cfg(not(target_os = "macos"))]
    let raw = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let mut document = Document::default();
    document.import(&[raw.path().into()]).unwrap();
    let id = document.project.photos[0].id;
    let loader = capture_loading::CaptureLoader::new();
    let mut editor = editor_with_loader(loader.clone(), document);
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let backend =
        source::provider_fixture::ProviderFixture::observing(loader.provider(None), move |_, _| {
            observed.fetch_add(1, Ordering::SeqCst);
        });
    editor.set_capture_backend(Some(backend), None);
    editor.document.cache.set_budget(0);
    with_application(editor, |app| {
        let settled = |editor: &Editor| {
            !editor.document.view().loading() && !editor.document.view().preview().preparing_proxy()
        };
        app.enter(|editor, cx| editor.browse_photo(id, cx));
        app.run_until(Duration::from_secs(15), settled);
        let film = app.read(|editor| {
            let film = editor.document.view().loaded().unwrap();
            assert!(editor.document.accepted().exposure_slot(id).get().is_none());
            assert!(
                editor.document.view().preview().developed_proxy().is_none(),
                "a cold visit should not generate a provisional image"
            );
            Arc::downgrade(film.inputs().first())
        });
        app.enter(|editor, cx| editor.request_input(InputSettings::Digital {}, cx));
        app.run_until(Duration::from_secs(15), settled);
        let reference = app.read(|editor| {
            let digital = editor.document.view().loaded().unwrap();
            assert!(film.ptr_eq(&Arc::downgrade(digital.inputs().first())));
            let reference = editor
                .document
                .accepted()
                .exposure_slot(id)
                .get()
                .expect("Digital metered the retained capture")
                .clone();
            #[cfg(target_os = "macos")]
            {
                assert!(matches!(
                    reference,
                    crate::exposure_reference::ReferenceExposure::Matched(_)
                ));
                assert!((reference.ev() - 1.3).abs() < 0.03, "{reference:?}");
            }
            reference
        });
        for direction in [history::Direction::Undo, history::Direction::Redo] {
            app.enter(|editor, cx| editor.restore_history(direction, cx));
            app.run_until(Duration::from_secs(15), settled);
            app.read(|editor| {
                let ready = editor.document.view().loaded().unwrap();
                assert!(film.ptr_eq(&Arc::downgrade(ready.inputs().first())));
                let recipe = editor.document.photograph().unwrap();
                assert_eq!(
                    recipe.neutral.starting_exposure(),
                    (direction == history::Direction::Redo).then_some(&reference)
                );
                assert_eq!(editor.document.cache.charges().retained, 0);
            });
        }
        assert_eq!(requests.load(Ordering::SeqCst), 1);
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
    let accepted_sources = document.project.photos.clone();
    let ids: Vec<_> = document.project.photo_ids().collect();
    std::fs::remove_file(&paths[1]).unwrap();
    std::fs::write(&paths[2], b"not a RAW file").unwrap();
    let loader = capture_loading::CaptureLoader::new();
    with_application(editor_with_loader(loader.clone(), document), |app| {
        app.enter(|editor, cx| editor.request_input(InputSettings::default(), cx));
        app.read(|editor| {
            assert!(editor.document.accepted().project.input.is_negative());
            assert_eq!(editor.document.accepted().project.photos, accepted_sources);
        });
        app.enter(|editor, cx| editor.browse_photo(ids[0], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        let pixels = app.read(|editor| editor.document.view().loaded().unwrap());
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
                assert_eq!(editor.document.accepted().project.photos, accepted_sources);
                assert_eq!(editor.document.view().id(), Some(id));
            });
        }
        app.enter(|editor, cx| editor.browse_photo(ids[3], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            let ready = editor.document.view().loaded().unwrap();
            assert_ne!(ready.transforms().unity, pixels.transforms().unity);
            assert!(editor.document.accepted().project.input.is_negative());
        });
        app.enter(|editor, cx| editor.browse_photo(ids[0], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            let ready = editor.document.view().loaded().unwrap();
            assert!(
                Arc::ptr_eq(pixels.inputs().first(), ready.inputs().first()),
                "compatible live cache inputs remain reusable after other photos fail"
            );
            assert_eq!(
                editor
                    .document
                    .photograph()
                    .unwrap()
                    .neutral
                    .processing_transform()
                    .unwrap()
                    .1
                    .matrix(),
                ready.transforms().unity
            );
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Input stage")
            );
        });
    });
    loader.close();
}
