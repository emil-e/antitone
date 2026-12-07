use super::*;
use crate::{
    exposure_metadata::{Entry, Metadata},
    exposure_reference::{ReferenceExposure, StartingExposure, UnavailableReference},
    processing::InputSettings,
};

fn digital(paths: &[PathBuf]) -> Document {
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document.import(paths).unwrap();
    document
}

fn reference(ev: f64) -> ReferenceExposure {
    ReferenceExposure::Matched(StartingExposure {
        ev,
        samples: 1024,
        spread: 0.,
    })
}

fn range_stack(document: &mut Document, id: crate::project::SourceId) {
    document.project.roll.exposure = 16.;
    let mut layers = crate::project::AdjustmentLayers::default();
    for exposure in [16., 16., 16., 16., 16., 16., 4.] {
        layers
            .add(
                "Range control".into(),
                crate::adjustment_layers::AdjustmentLayer::global(
                    crate::adjustment_layers::AdjustmentLayerSettings {
                        exposure,
                        ..Default::default()
                    },
                ),
            )
            .unwrap();
    }
    let area = document.fixture_area(id);
    let source = document.project.source_mut(id).unwrap();
    source.adjustment_layers = Some(layers);
    // Isolate packed conversion admission from the bounded shader's exposure arithmetic.
    let development = crate::source::Development::synthetic(
        crate::source::DevelopmentWhiteBalance::AsShot,
        [1.; 4],
        area,
        (glam::DMat3::IDENTITY * 1e38).to_cols_array_2d(),
    );
    document.record_development(id, development);
    assert!((1e38_f64 as f32).is_finite());
    assert!(!((1e38_f64 * 3_f64.exp2()) as f32).is_finite());
}

#[test]
fn opening_without_saved_exposure_is_independent_of_the_previous_documents_reference() {
    let raw = crate::exposure_fixture::neutral_dng(1.3);
    let directory = tempfile::tempdir().unwrap();
    let plain = directory.path().join("plain.antitone");
    let forced = directory.path().join("forced.antitone");
    let mut document = digital(&[raw.path().to_owned()]);
    document.save(&plain, crate::project::Save::New).unwrap();
    let source = &document.project.sources[0];
    let unavailable = ReferenceExposure::Unavailable(UnavailableReference::NoUsablePreview);
    document.exposure_metadata = Arc::new(Metadata {
        entries: vec![Entry {
            source: source.id,
            reference: unavailable.clone(),
        }],
    });
    document.save(&forced, crate::project::Save::New).unwrap();

    let open = |paths: &[PathBuf]| {
        let loader = source_loading::SourceLoader::new();
        let mut values = Vec::new();
        let mut leases = Vec::new();
        with_application(editor(loader.clone()), |app| {
            for path in paths {
                app.enter(|e, cx| e.open_project(path.clone(), cx));
                app.run_until(Duration::from_secs(15), |e| {
                    !e.interaction_blocked() && !e.document.visit.source.pending()
                });
                app.read(|e| {
                    let ready = e
                        .document
                        .visit
                        .canvas
                        .ready
                        .as_ref()
                        .expect("opened source");
                    values.push(ready.reference.as_ref().unwrap().clone());
                    leases.push(ready.developed.clone());
                });
            }
        });
        loader.close();
        values
    };
    let cold = open(std::slice::from_ref(&plain));
    assert!(matches!(&cold[0], ReferenceExposure::Matched(_)));
    assert!((cold[0].ev() - 1.3).abs() < 0.03);
    let warm = open(&[forced, plain]);
    assert_eq!(warm[0], ReferenceExposure::Recorded(0.));
    assert_eq!(warm[1], cold[0]);
}

#[test]
fn reopening_and_saving_again_keep_the_source_baseline() {
    let raw = crate::exposure_fixture::neutral_dng(1.3);
    let directory = tempfile::tempdir().unwrap();
    let project = directory.path().join("recorded.antitone");
    let saved_again = directory.path().join("saved-again.antitone");
    let mut document = digital(&[raw.path().to_owned()]);
    let id = document.project.sources[0].id;
    let baseline = reference(2.75);
    document.exposure_metadata = Arc::new(Metadata {
        entries: vec![Entry {
            source: id,
            reference: baseline.clone(),
        }],
    });
    document.save(&project, crate::project::Save::New).unwrap();

    let loader = source_loading::SourceLoader::new();
    with_application(editor(loader.clone()), |app| {
        app.enter(|e, cx| e.open_project(project, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert_eq!(
                e.document
                    .visit
                    .canvas
                    .ready
                    .as_ref()
                    .expect("opened photo")
                    .reference
                    .as_ref(),
                Some(&ReferenceExposure::Recorded(baseline.ev()))
            );
            assert_eq!(e.document.state.project.roll.exposure, 0.);
            e.document
                .capture()
                .save(&saved_again, crate::project::Save::New)
                .unwrap();
        });
    });
    let restored = crate::project::Project::load(&saved_again).unwrap();
    assert_eq!(
        restored.source(id).unwrap().starting_ev,
        Some(baseline.ev())
    );
    loader.close();
}

fn assert_zero_baseline_admits(document: &Document, id: crate::project::SourceId) {
    let mut control = document.clone();
    control.project.source_mut(id).unwrap().starting_ev = Some(0.);
    crate::editor::tests::photograph(&control, id, &Default::default()).unwrap();
}

#[test]
fn relative_save_as_preserves_recorded_normalization_without_render_admission() {
    let raw = crate::exposure_fixture::neutral_dng(1.3);
    let destination = tempfile::tempdir().unwrap();
    let old = raw.path().parent().unwrap().join("original.antitone");
    let new = destination.path().join("relocated.antitone");
    let mut document = digital(&[raw.path().to_owned()]);
    let id = document.project.sources[0].id;
    document.path = Some(old.clone());
    document.project.source_mut(id).unwrap().path = raw.path().file_name().unwrap().into();
    document.capture_source_files().unwrap();
    range_stack(&mut document, id);
    assert_zero_baseline_admits(&document, id);
    let scope: crate::editor::document_scope::DocumentScope = document.into();

    scope
        .exposure_slot(&scope.initialization, id)
        .set(reference(3.))
        .unwrap();
    let snapshot = scope.capture();
    assert!(
        crate::editor::tests::photograph(&snapshot, id, &Default::default()).is_err(),
        "known amplification makes this otherwise admitted stack unsafe"
    );
    for path in [&old, &new] {
        let saved = snapshot.save(path, crate::project::Save::New).unwrap();
        let mut reopened = Document::open(path).unwrap();
        assert_eq!(reopened.project, saved.project);
        range_stack(&mut reopened, id);
        assert_eq!(
            reopened.reference_exposure(reopened.project.source(id).unwrap()),
            Some(&ReferenceExposure::Recorded(3.))
        );
        assert!(crate::editor::tests::photograph(&reopened, id, &Default::default()).is_err());
    }
}

#[test]
fn history_and_persistence_preserve_settings_while_known_normalization_guards_rendering() {
    let first = crate::exposure_fixture::neutral_dng(0.3);
    let second = crate::exposure_fixture::neutral_dng(1.3);
    let loader = source_loading::SourceLoader::new();
    let mut editor = editor(loader.clone());
    let mut document = digital(&[first.path().to_owned(), second.path().to_owned()]);
    let destination = tempfile::tempdir().unwrap();
    let output = destination.path().join("unsafe.antitone");
    let selected = document.project.sources[0].id;
    let offscreen = document.project.sources[1].id;
    range_stack(&mut document, offscreen);
    assert_zero_baseline_admits(&document, offscreen);
    editor.document.install(document);
    let historical = editor.document.state.project.clone();

    editor
        .document
        .exposure_slot(&editor.document.initialization, offscreen)
        .set(reference(3.))
        .unwrap();
    editor
        .document
        .project
        .remove_from_filmstrip(offscreen)
        .unwrap();
    let mut target = editor.document.capture();
    assert!(target.exposure_metadata.entries.is_empty());
    target.project = historical;
    assert!(
        target
            .reference_exposure(target.project.source(offscreen).unwrap())
            .is_none(),
        "the retained version must not snapshot a viewing-resolved baseline"
    );
    let removed = editor.document.state.project.clone();

    editor.document.project.input = InputSettings::Digital {};
    editor.document.project.roll = removed.roll;
    editor.document.visit.current_source = Some(selected);
    editor.document.history = Default::default();
    editor.record_edit(target.project.clone(), "Remove photo", None);
    with_application(editor, |app| {
        app.enter(|e, cx| {
            e.restore_history(crate::editor::history::Direction::Undo, cx);
            assert_eq!(e.document.state.project, target.project);
            assert!(
                e.history_label(crate::editor::history::Direction::Undo)
                    .is_none()
            );
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Redo),
                Some("Remove photo")
            );
            assert!(!e.interaction_blocked() && !e.document.write.pending());
            let snapshot = e.document.capture();
            assert!(
                crate::editor::tests::photograph(
                    &snapshot,
                    offscreen,
                    &e.source_services.as_ref().unwrap().device.limits(),
                )
                .is_err()
            );
            let saved = snapshot.save(&output, crate::project::Save::New).unwrap();
            let reopened = Document::open(&output).unwrap();
            assert_eq!(reopened.project, saved.project);
            assert!(
                crate::editor::tests::photograph(
                    &reopened,
                    offscreen,
                    &e.source_services.as_ref().unwrap().device.limits(),
                )
                .is_err()
            );
            assert_eq!(e.document.state.project, target.project);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| assert_eq!(e.document.state.project, target.project));
    });
    loader.close();
}

#[test]
fn undoing_an_import_then_adding_another_photo_does_not_reuse_the_removed_baseline() {
    let first = crate::exposure_fixture::neutral_dng(0.3);
    let removed = crate::exposure_fixture::neutral_dng(1.3);
    let replacement = crate::exposure_fixture::neutral_dng(2.3);
    let loader = source_loading::SourceLoader::new();
    let mut editor = editor(loader.clone());
    editor.document.project.input = InputSettings::Digital {};
    editor.document.state.project.input = InputSettings::Digital {};
    with_application(editor, |app| {
        for path in [first.path(), removed.path()] {
            app.enter(|e, cx| e.add_raws(vec![path.to_owned()], cx));
            app.run_until(Duration::from_secs(15), |e| {
                !e.interaction_blocked() && !e.document.visit.source.pending()
            });
        }
        let removed_id = app.read(|e| e.document.state.project.sources[1].id);
        app.enter(|e, cx| e.browse_photo(removed_id, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert!(
                (e.document
                    .visit
                    .canvas
                    .ready
                    .as_ref()
                    .unwrap()
                    .reference
                    .as_ref()
                    .unwrap()
                    .ev()
                    - 1.3)
                    .abs()
                    < 0.03
            )
        });
        app.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.visit.source.pending()
        });
        app.read(|e| assert_eq!(e.document.state.project.sources.len(), 1));
        app.enter(|e, cx| e.add_raws(vec![replacement.path().to_owned()], cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert!(e.document.state.project.sources[1].id.0 > removed_id.0);
        });
        app.enter(|e, cx| e.browse_photo(e.document.project.sources[1].id, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert!(
                (e.document
                    .visit
                    .canvas
                    .ready
                    .as_ref()
                    .unwrap()
                    .reference
                    .as_ref()
                    .unwrap()
                    .ev()
                    - 2.3)
                    .abs()
                    < 0.03
            );
            assert!(
                e.history_label(crate::editor::history::Direction::Redo)
                    .is_none()
            );
        });
    });
    loader.close();
}
