use super::*;

fn acquire(
    scope: &DocumentScope,
    id: SourceId,
    loader: &source_loading::SourceLoader,
) -> Result<crate::photo_acquisition::Acquired, Error> {
    let input = scope.source_input(id)?;
    pollster::block_on(input.source(
        loader.provider(Some(scope.cache.clone())).as_ref(),
        source_loading::Priority::Foreground,
    ))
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
            !editor.document.visit.source.pending()
        });
        let before = app.update(|editor| {
            editor.document.visit.canvas.viewport.zoom = Some(1.75);
            editor.document.visit.adjustment_layers.show_coverage = true;
            editor.document.capture()
        });
        app.enter(|editor, cx| editor.add_raws(vec![b.path().into()], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.importing.is_none() && !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert!(editor.document.project.input.is_negative());
            assert_eq!(editor.document.project.sources.len(), 2);
            assert_eq!(editor.document.visit.current_source, Some(selected));
            assert_eq!(editor.document.visit.canvas.viewport.zoom, Some(1.75));
            assert!(editor.document.visit.adjustment_layers.show_coverage);
            assert_eq!(
                editor
                    .document
                    .visit
                    .canvas
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed
                    .white_balance(),
                crate::source::UNITY_WB
            );
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Import photos")
            );
        });
        app.enter(|editor, cx| editor.restore_history(history::Direction::Undo, cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert_eq!(editor.document.project, before.project);
            assert_eq!(editor.document.visit.current_source, Some(selected));
            assert!(editor.document.visit.adjustment_layers.show_coverage);
            assert_eq!(
                editor
                    .document
                    .visit
                    .canvas
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed
                    .white_balance(),
                crate::source::UNITY_WB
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
            .development()
            .camera_to_ap1,
        document
            .image_recipe(second.id)
            .unwrap()
            .neutral
            .binding
            .development()
            .camera_to_ap1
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
            digital_b.developed().camera_to_ap1(),
            negative_a.developed().camera_to_ap1()
        );
        app.update(|editor| {
            let mut edit = editor.edit_project("Calibration fixture").unwrap();
            edit.update(|project| {
                project.set_dmin(Some([0.8; 3]));
                project.set_dmax(Some([0.02; 3]));
                if let InputSettings::Film {
                    interpretation:
                        crate::processing::FilmInterpretation::Negative {
                            gamma,
                            response,
                            gamma_balance: balance,
                            ..
                        },
                    ..
                } = &mut project.input
                {
                    *gamma = 0.9;
                    *response = crate::processing::Response {
                        toe: 3.,
                        shoulder: 0.01,
                    };
                    balance.warmth = 0.1;
                }
            });
            editor.commit_project(edit).unwrap();
        });
        let calibrated = app.read(|editor| editor.document.project.clone());
        app.enter(|editor, cx| editor.request_input(InputSettings::Digital {}, cx));
        app.update(|editor| editor.dialogs.answer_for_test("Switch stage"));
        app.run_until(Duration::from_secs(5), |editor| {
            editor.document.input_change.is_none()
        });
        app.update(|editor| editor.document.visit.current_source = Some(ids[1]));
        app.enter(|editor, cx| editor.restore_history(history::Direction::Undo, cx));
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert_eq!(editor.document.project, calibrated);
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
            assert_eq!(reopened.project.input, calibrated.input);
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
        app.enter(|editor, cx| editor.browse_photo(editor.document.project.sources[0].id, cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        app.enter(|editor, cx| editor.request_input(InputSettings::default(), cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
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
                .is_some_and(|edit| edit.view.ready.is_some())
        });
        app.enter(|editor, cx| editor.apply_flat_edit(cx));
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.flat_correction.is_none()
        });
        app.read(|editor| {
            let input = &editor.document.project.input;
            assert!(input.flat_field().is_some(), "{}", editor.status);
            assert_eq!(
                input.interpretation(),
                before.project.input.interpretation()
            );
            assert_eq!(
                input.noise_reduction(),
                before.project.input.noise_reduction()
            );
            assert_eq!(editor.document.project.sources, before.project.sources);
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
                .is_some_and(|edit| edit.view.ready.is_some())
        });
        app.enter(|editor, cx| editor.apply_flat_edit(cx));
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.flat_correction.is_none()
        });
        app.read(|editor| {
            assert!(
                editor.document.project.input.flat_field().is_some(),
                "a second reference must still apply: {}",
                editor.status
            );
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Correction")
            );
        });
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
        let physical = app.read(|editor| editor.document.source_input(id).unwrap());
        pollster::block_on(
            physical.proxy(
                loader
                    .provider(Some(app.read(|editor| editor.document.cache.clone())))
                    .as_ref(),
                source_loading::Priority::Visible,
            ),
        )
        .unwrap();
        let (record, header) = crate::photo_acquisition::open_source(
            raw.path(),
            crate::source::DevelopmentRequest::new(crate::source::DevelopmentWhiteBalance::Unity),
        )
        .unwrap();
        let expected = header
            .metadata()
            .source_preview(record.development.white_balance)
            .transform(crate::raw::SourceWhiteBalance::AsShot);
        assert_ne!(
            expected,
            glam::DMat3::IDENTITY,
            "the fixture must distinguish missing viewing metadata"
        );
        app.read(|editor| {
            assert!(editor.document.visit.current_source.is_none());
            assert!(editor.document.visit.canvas.ready.is_none());
            let record = editor.document.project.source(id).unwrap();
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
            assert!(
                cold.source_input(id)
                    .unwrap()
                    .development()
                    .unwrap()
                    .resolved()
                    .is_err()
            );
            pollster::block_on(cold.source_input(id).unwrap().proxy(
                loader.provider(Some(cold.cache.clone())).as_ref(),
                source_loading::Priority::Visible,
            ))
            .unwrap();
            assert_eq!(
                cold.source_preview(cold.project.source(id).unwrap())
                    .transform(crate::raw::SourceWhiteBalance::AsShot),
                expected
            );
        });
    });
    loader.close();
}
