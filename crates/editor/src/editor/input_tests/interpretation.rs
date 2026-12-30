use super::*;

fn acquire(
    scope: &DocumentScope,
    id: SourceId,
    loader: &source_loading::SourceLoader,
) -> Result<crate::photo_acquisition::NativePhoto, Error> {
    let load = crate::editor::source::acquire(
        &scope.accepted(),
        id,
        loader.provider(Some(scope.cache.clone())),
    )?;
    pollster::block_on(load)
}

#[test]
fn mixed_import_preserves_negative_and_the_active_workspace() {
    let a = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let b = crate::raw_fixture::bayer_dng_with_camera(
        [1800, 2200, 2800],
        [1., 0., 0., 0., 0.9, 0., 0., 0., 1.1],
    );
    let mut document = Document::default();
    document.import(&[a.path().into()]).unwrap();
    let selected = document.project.sources[0].id;
    let loader = source_loading::SourceLoader::new();
    with_application(editor_with_loader(loader.clone(), document), |app| {
        app.enter(|editor, cx| editor.browse_photo(selected, cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        let capture = app.read(|editor| editor.document.view().loaded().unwrap().capture);
        let before = app.update(|editor| {
            editor.document.view().viewport_mut().zoom = Some(1.75);
            editor
                .document
                .viewer
                .visit
                .panel
                .layers
                .set_show_coverage(true);
            editor.document.capture()
        });
        app.enter(|editor, cx| editor.add_raws(vec![b.path().into()], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.importing.is_none() && !editor.document.view().loading()
        });
        app.read(|editor| {
            assert!(editor.document.accepted().project.input.is_negative());
            assert_eq!(editor.document.accepted().project.sources.len(), 2);
            assert_eq!(editor.document.view().id(), Some(selected));
            assert_eq!(editor.document.view().viewport().zoom, Some(1.75));
            assert!(editor.document.viewer.visit.panel.layers.show_coverage());
            assert!(Arc::ptr_eq(
                &capture,
                &editor.document.view().loaded().unwrap().capture
            ));
            assert_eq!(
                editor
                    .document
                    .photograph()
                    .unwrap()
                    .neutral
                    .processing_transform()
                    .unwrap()
                    .1,
                capture.info().transforms.unity
            );
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Import photos")
            );
        });
        app.enter(|editor, cx| editor.restore_history(history::Direction::Undo, cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before.project);
            assert_eq!(editor.document.view().id(), Some(selected));
            assert!(editor.document.viewer.visit.panel.layers.show_coverage());
            assert!(Arc::ptr_eq(
                &capture,
                &editor.document.view().loaded().unwrap().capture
            ));
            assert_eq!(
                editor
                    .document
                    .photograph()
                    .unwrap()
                    .neutral
                    .processing_transform()
                    .unwrap()
                    .1,
                capture.info().transforms.unity
            );
        });
    });
    loader.close();
}

#[test]
fn undo_and_reopen_restore_calibration_while_every_camera_can_acquire() {
    let a = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let b = crate::raw_fixture::bayer_dng_with_camera(
        [1800, 2200, 2800],
        [1., 0., 0., 0., 0.9, 0., 0., 0., 1.1],
    );
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document
        .import(&[a.path().into(), b.path().into()])
        .unwrap();
    let ids = document.project.source_ids().collect::<Vec<_>>();
    let first = document.project.source(ids[0]).unwrap();
    let second = document.project.source(ids[1]).unwrap();
    assert_ne!(
        document
            .image_recipe(first.id)
            .unwrap()
            .neutral
            .binding
            .info()
            .transforms
            .as_shot,
        document
            .image_recipe(second.id)
            .unwrap()
            .neutral
            .binding
            .info()
            .transforms
            .as_shot
    );
    let loader = source_loading::SourceLoader::new();
    let mut editor = Editor::state();
    editor.document = document.into();
    with_application(editor, |app| {
        let digital_b = app
            .read(|editor| acquire(&editor.document, ids[1], &loader))
            .unwrap();
        app.enter(|editor, cx| editor.request_input(InputSettings::default(), cx));
        let negative_a = app
            .read(|editor| acquire(&editor.document, ids[0], &loader))
            .unwrap();
        assert_ne!(
            digital_b.capture.info().transforms.unity,
            negative_a.capture.info().transforms.unity
        );
        app.update(|editor| {
            let mut edit = editor.edit_project("Calibration fixture").unwrap();
            edit.update(|project| {
                project.set_dmin(Some([0.8; 3]));
                if let InputSettings::Film {
                    interpretation:
                        crate::processing::FilmInterpretation::Negative {
                            characteristic,
                            material:
                                crate::processing::Material::Colour {
                                    gamma_balance: balance,
                                },
                            ..
                        },
                    ..
                } = &mut project.input
                {
                    *characteristic = crate::processing::Characteristic {
                        gamma: 0.9,
                        toe: 3.,
                        shoulder: 0.01,
                    };
                    balance.warmth = 0.1;
                }
            })
            .unwrap();
            editor.commit_project(edit).unwrap();
        });
        let calibrated = app.read(|editor| editor.document.accepted().project.clone());
        app.enter(|editor, cx| editor.request_input(InputSettings::Digital {}, cx));
        app.update(|editor| editor.dialogs.answer_for_test("Switch stage"));
        app.run_until(Duration::from_secs(5), |editor| {
            editor.document.input_change.is_none()
        });
        app.update(|editor| editor.document.viewer.reset(Some(ids[1])));
        app.enter(|editor, cx| editor.restore_history(history::Direction::Undo, cx));
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.view().loading()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, calibrated);
            assert!(acquire(&editor.document, ids[1], &loader).is_ok());
            assert!(acquire(&editor.document, ids[0], &loader).is_ok());
            let directory = tempfile::tempdir().unwrap();
            let saved = editor
                .document
                .capture()
                .save(&directory.path().join("calibrated.antitone"), Save::New)
                .unwrap();
            let reopened: DocumentScope =
                Document::open(saved.path.as_ref().unwrap()).unwrap().into();
            assert_eq!(reopened.accepted().project.input, calibrated.input);
            assert!(acquire(&reopened, ids[1], &loader).is_ok());
            assert!(acquire(&reopened, ids[0], &loader).is_ok());
        });
    });
    loader.close();
}

#[test]
fn correction_reference_is_independent_of_imported_camera() {
    let raw = crate::raw_fixture::bayer_dng();
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document.import(&[raw.path().into()]).unwrap();
    let loader = source_loading::SourceLoader::new();
    with_application(editor_with_loader(loader.clone(), document), |app| {
        app.enter(|editor, cx| {
            editor.browse_photo(editor.document.accepted().project.sources[0].id, cx)
        });
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        app.enter(|editor, cx| editor.request_input(InputSettings::default(), cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.view().loading()
        });
        let before = app.read(|editor| editor.document.capture());
        assert!(before.project.input.flat_field().is_none());
        let reference = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/bare-light.dng");
        app.enter(|editor, cx| editor.begin_flat_edit(reference, None, cx));
        app.run_until(Duration::from_secs(15), |editor| {
            editor
                .document
                .flat_edit()
                .is_some_and(|edit| edit.borrow().view.ready.is_some())
        });
        app.enter(|editor, cx| editor.apply_flat_edit(cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.flat.applying()
        });
        let first = app.read(|editor| {
            let document = editor.document.accepted();
            let input = &document.project.input;
            assert_eq!(input.flat_field().unwrap().reference_name, "bare-light.dng");
            assert_eq!(
                input.interpretation(),
                before.project.input.interpretation()
            );
            assert_eq!(
                input.noise_reduction(),
                before.project.input.noise_reduction()
            );
            assert_eq!(document.project.sources, before.project.sources);
            document.project.clone()
        });
        app.enter(|editor, cx| {
            editor.begin_flat_edit(
                raw.path().into(),
                Some(crate::raw::Rect {
                    x: 0,
                    y: 0,
                    width: 64,
                    height: 64,
                }),
                cx,
            )
        });
        app.run_until(Duration::from_secs(15), |editor| {
            editor
                .document
                .flat_edit()
                .is_some_and(|edit| edit.borrow().view.ready.is_some())
        });
        app.enter(|editor, cx| editor.apply_flat_edit(cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.flat.applying()
        });
        app.read(|editor| {
            let document = editor.document.accepted();
            let replacement = document.project.input.flat_field().unwrap();
            assert_eq!(
                replacement.reference_name,
                raw.path().file_name().unwrap().to_string_lossy(),
                "a second reference must still apply: {}",
                editor.status
            );
            assert_eq!(replacement.map.area(), [0, 0, 64, 64]);
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Correction")
            );
        });
        app.enter(|editor, cx| editor.restore_history(history::Direction::Undo, cx));
        app.read(|editor| assert_eq!(editor.document.accepted().project, first));
    });
    loader.close();
}

#[test]
fn proxy_only_reinterpretation_retains_source_view_transforms_without_a_photo_visit() {
    let raw = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document.import(&[raw.path().into()]).unwrap();
    let id = document.project.sources[0].id;
    let mut editor = Editor::state();
    editor.document = document.into();
    let loader = source_loading::SourceLoader::new();
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_input(InputSettings::default(), cx));
        app.read(|editor| {
            let document = &editor.document;
            let acquisition = crate::acquisition::Acquisition::new(
                loader.provider(None),
                document.cache.clone(),
                None,
            );
            camera_thumbnail_proxy(&document.accepted(), id, &acquisition);
        });
        let scan = CapturedSource::open(raw.path()).unwrap();
        let transforms = &scan.info().transforms;
        let expected = transforms.as_shot.unwrap() * transforms.unity.inverse();
        assert_ne!(
            expected,
            glam::DMat3::IDENTITY,
            "the fixture must distinguish missing viewing metadata"
        );
        app.read(|editor| {
            assert!(editor.document.view().id().is_none());
            assert!(editor.document.view().loaded().is_none());
            let document = editor.document.accepted();
            let record = document.project.source(id).unwrap();
            assert_eq!(
                editor
                    .document
                    .source_preview(record)
                    .transform(crate::raw::SourceWhiteBalance::AsShot),
                expected
            );
            let directory = tempfile::tempdir().unwrap();
            let saved = editor
                .document
                .capture()
                .save(&directory.path().join("known.antitone"), Save::New)
                .unwrap();
            let cold: DocumentScope = Document::open(saved.path.as_ref().unwrap()).unwrap().into();
            assert!(cold.accepted().known_info(id).is_err());
            let acquisition = crate::acquisition::Acquisition::new(
                loader.provider(None),
                cold.cache.clone(),
                None,
            );
            camera_thumbnail_proxy(&cold.accepted(), id, &acquisition);
            assert_eq!(
                cold.source_preview(cold.accepted().project.source(id).unwrap())
                    .transform(crate::raw::SourceWhiteBalance::AsShot),
                expected
            );
        });
    });
    loader.close();
}
