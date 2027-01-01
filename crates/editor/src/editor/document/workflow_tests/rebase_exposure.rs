use super::*;
use crate::{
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

fn range_stack(document: &mut Document, id: crate::project::PhotoId) {
    let mut layers = crate::project::AdjustmentLayers::default();
    for exposure in [16., 16., 16., 16., 16., 16., 16., 4.] {
        layers
            .add(
                "Range control".into(),
                crate::adjustment_layers::AdjustmentLayer::global(crate::grade::GradeSettings {
                    exposure,
                    ..Default::default()
                }),
            )
            .unwrap();
    }
    let area = document.fixture_area(id);
    document.project.photo_mut(id).unwrap().adjustment_layers = Some(layers);
    // Isolate packed conversion admission from the bounded shader's exposure arithmetic.
    let info = crate::capture::CaptureInfo::synthetic(
        area,
        (glam::DMat3::IDENTITY * 1e38).to_cols_array_2d(),
    );
    document.record_info(id, info);
    assert!((1e38_f64 as f32).is_finite());
    assert!(!((1e38_f64 * 3_f64.exp2()) as f32).is_finite());
}

#[test]
fn opening_without_saved_exposure_is_independent_of_the_previous_documents_reference() {
    let raw = crate::exposure_fixture::neutral_dng(1.3);
    let directory = tempfile::tempdir().unwrap();
    let plain = directory.path().join("plain.antitone");
    let forced = directory.path().join("forced.antitone");
    let document = digital(&[raw.path().to_owned()]);
    document.save(&plain, crate::project::Save::New).unwrap();
    let source = &document.project.photos[0];
    let unavailable = ReferenceExposure::Unavailable(UnavailableReference::NoUsablePreview);
    document
        .exposure_slot(source.id)
        .set(unavailable.clone())
        .unwrap();
    document.save(&forced, crate::project::Save::New).unwrap();

    let open = |paths: &[PathBuf]| {
        let loader = capture_loading::CaptureLoader::new();
        let mut values = Vec::new();
        let mut leases = Vec::new();
        with_application(editor(loader.clone()), |app| {
            for path in paths {
                app.enter(|e, cx| e.open_project(path.clone(), cx));
                app.run_until(Duration::from_secs(15), |e| {
                    !e.interaction_blocked() && !e.document.view().loading()
                });
                app.read(|e| {
                    let ready = e.document.view().loaded().expect("opened source");
                    let id = e.document.view().id().unwrap();
                    let document = e.document.accepted();
                    values.push(document.exposure_slot(id).get().unwrap().clone());
                    leases.push(ready);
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
    let document = digital(&[raw.path().to_owned()]);
    let id = document.project.photos[0].id;
    let baseline = reference(2.75);
    document.exposure_slot(id).set(baseline.clone()).unwrap();
    document.save(&project, crate::project::Save::New).unwrap();

    let loader = capture_loading::CaptureLoader::new();
    with_application(editor(loader.clone()), |app| {
        app.enter(|e, cx| e.open_project(project, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        app.read(|e| {
            e.document.view().loaded().expect("opened photo");
            assert_eq!(e.document.view().id(), Some(id));
            assert_eq!(
                e.document.accepted().exposure_slot(id).get(),
                Some(&ReferenceExposure::Recorded(baseline.ev()))
            );
            assert_eq!(
                e.document.accepted().project.input.film_baseline().exposure,
                0.
            );
            e.document
                .capture()
                .save(&saved_again, crate::project::Save::New)
                .unwrap();
        });
    });
    let restored = crate::project::Project::load(&saved_again).unwrap();
    assert_eq!(
        restored.photo(id).unwrap().source.starting_ev(),
        Some(baseline.ev())
    );
    loader.close();
}

fn assert_zero_baseline_admits(document: &Document, id: crate::project::PhotoId) {
    let mut control = document.clone();
    control.freeze_for_save();
    control
        .exposure_slot(id)
        .set(ReferenceExposure::Recorded(0.))
        .unwrap();
    crate::editor::tests::photograph(&control, id, &Default::default()).unwrap();
}

#[test]
fn rgb_save_as_rebases_every_input_without_changing_leaf_exposures_or_overwriting_a_raw() {
    use crate::project::{Capture, Photo, Project, Save, Source};
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.antitone");
    let nested = dir.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    let destination = nested.join("copy.antitone");
    let inputs = [
        ("red.dng", Some(1.)),
        ("green.dng", None),
        ("blue.antitone", Some(-2.)),
    ];
    let mut project = Project::default();
    let source = Source::Rgb {
        inputs: Box::new(inputs.map(|(path, starting_ev)| {
            Source::Capture(Capture {
                path: path.into(),
                starting_ev,
            })
        })),
    };
    let id = project.add_photo(Photo::new(source)).unwrap();
    project.save(&original, Save::New).unwrap();
    let document = Document::open(&original).unwrap();
    let third = dir.path().join("blue.antitone");
    std::fs::write(&third, b"raw").unwrap();
    assert!(document.save(&third, Save::Replace).is_err());
    assert_eq!(std::fs::read(&third).unwrap(), b"raw");
    let saved = document.save(&destination, Save::New).unwrap();
    let reopened = Document::open(&destination).unwrap();
    for doc in [&saved, &reopened] {
        let photo = doc.project.photo(id).unwrap();
        assert!(matches!(photo.source, Source::Rgb { .. }));
        assert_eq!(
            photo
                .source
                .captures()
                .map(|c| (c.path.clone(), c.starting_ev))
                .collect::<Vec<_>>(),
            inputs.map(|(name, ev)| (PathBuf::from("..").join(name), ev))
        );
        assert_eq!(doc.exposure_slot(id).get().unwrap().ev(), 0.);
        assert_eq!(doc.find_photo(&third), Some(id));
        assert!(!doc.dirty());
    }
}

#[test]
fn shared_raw_references_keep_independent_exposures_across_save_as() {
    use crate::project::{Capture, Photo, Project, Save, Source};

    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.antitone");
    let nested = dir.path().join("nested");
    std::fs::create_dir(&nested).unwrap();
    let destination = nested.join("copy.antitone");
    let mut project = Project::default();
    for starting_ev in [Some(0.), None] {
        project
            .add_photo(Photo::new(Source::Capture(Capture {
                path: "frame.dng".into(),
                starting_ev,
            })))
            .unwrap();
    }
    project.save(&original, Save::New).unwrap();
    let document = Document::open(&original).unwrap();
    let first = document.project.photos[0].id;
    let second = document.project.photos[1].id;
    assert_eq!(
        document.exposure_slot(first).get(),
        Some(&ReferenceExposure::Recorded(0.))
    );
    assert!(document.exposure_slot(second).get().is_none());
    document.exposure_slot(second).set(reference(1.5)).unwrap();
    assert!(!document.dirty());

    document.save(&destination, Save::New).unwrap();
    let saved = Project::load(&destination).unwrap();
    assert_eq!(
        saved
            .captures()
            .map(|capture| capture.starting_ev)
            .collect::<Vec<_>>(),
        [Some(0.), Some(1.5)]
    );
    for capture in saved.captures() {
        assert_eq!(capture.path, std::path::Path::new("../frame.dng"));
    }
    let reopened = Document::open(&destination).unwrap();
    assert_eq!(
        reopened.exposure_slot(first).get(),
        Some(&ReferenceExposure::Recorded(0.))
    );
    assert_eq!(
        reopened.exposure_slot(second).get(),
        Some(&ReferenceExposure::Recorded(1.5))
    );
}

#[test]
fn relative_save_as_preserves_recorded_normalization_without_render_admission() {
    let raw = crate::exposure_fixture::neutral_dng(1.3);
    let destination = tempfile::tempdir().unwrap();
    let old = raw.path().parent().unwrap().join("original.antitone");
    let new = destination.path().join("relocated.antitone");
    let mut document = digital(&[raw.path().to_owned()]);
    let id = document.project.photos[0].id;
    document.path = Some(old.clone());
    document.project.photo_mut(id).unwrap().source =
        crate::project::Source::capture(raw.path().file_name().unwrap().into());
    document.register_photos();
    range_stack(&mut document, id);
    assert_zero_baseline_admits(&document, id);
    let scope: crate::editor::document_scope::DocumentScope = document.into();

    scope
        .accepted()
        .exposure_slot(id)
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
            reopened.exposure_slot(id).get(),
            Some(&ReferenceExposure::Recorded(3.))
        );
        assert!(crate::editor::tests::photograph(&reopened, id, &Default::default()).is_err());
    }
}

#[test]
fn history_and_persistence_preserve_settings_while_known_normalization_guards_rendering() {
    let first = crate::exposure_fixture::neutral_dng(0.3);
    let second = crate::exposure_fixture::neutral_dng(1.3);
    let loader = capture_loading::CaptureLoader::new();
    let mut editor = editor(loader.clone());
    let mut document = digital(&[first.path().to_owned(), second.path().to_owned()]);
    let destination = tempfile::tempdir().unwrap();
    let output = destination.path().join("unsafe.antitone");
    let selected = document.project.photos[0].id;
    let offscreen = document.project.photos[1].id;
    range_stack(&mut document, offscreen);
    assert_zero_baseline_admits(&document, offscreen);
    editor.document.install(document);
    let historical = editor.document.accepted().project.clone();

    editor
        .document
        .accepted()
        .exposure_slot(offscreen)
        .set(reference(3.))
        .unwrap();
    editor
        .document
        .fixture()
        .project
        .remove_from_filmstrip(offscreen)
        .unwrap();
    let mut target = editor.document.capture();
    assert!(!target.project.contains_photo(offscreen));
    target.project = historical;
    assert_eq!(
        target
            .project
            .photo(offscreen)
            .unwrap()
            .source
            .starting_ev(),
        None
    );
    assert_eq!(target.exposure_slot(offscreen).get(), Some(&reference(3.)));
    editor.document.viewer.reset(Some(selected));
    *editor.document.editing.history_mut() = Default::default();
    editor.record_edit(target.project.clone(), "Remove photo", None);
    with_application(editor, |app| {
        app.enter(|e, cx| {
            e.restore_history(crate::editor::history::Direction::Undo, cx);
            assert_eq!(e.document.accepted().project, target.project);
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
            let limits = e
                .display
                .renderer
                .as_ref()
                .unwrap()
                .evaluation()
                .device()
                .limits();
            assert!(crate::editor::tests::photograph(&snapshot, offscreen, &limits).is_err());
            let saved = snapshot.save(&output, crate::project::Save::New).unwrap();
            let reopened = Document::open(&output).unwrap();
            assert_eq!(reopened.project, saved.project);
            assert!(crate::editor::tests::photograph(&reopened, offscreen, &limits).is_err());
            assert_eq!(e.document.accepted().project, target.project);
        });
        app.run_until(Duration::from_secs(15), |e| !e.document.view().loading());
        app.read(|e| assert_eq!(e.document.accepted().project, target.project));
    });
    loader.close();
}

#[test]
fn undoing_an_import_then_adding_another_photo_does_not_reuse_the_removed_baseline() {
    let first = crate::exposure_fixture::neutral_dng(0.3);
    let removed = crate::exposure_fixture::neutral_dng(1.3);
    let replacement = crate::exposure_fixture::neutral_dng(2.3);
    let loader = capture_loading::CaptureLoader::new();
    let mut editor = editor(loader.clone());
    editor.document.fixture().project.input = InputSettings::Digital {};
    with_application(editor, |app| {
        for path in [first.path(), removed.path()] {
            app.enter(|e, cx| e.add_raws(vec![path.to_owned()], cx));
            app.run_until(Duration::from_secs(15), |e| {
                !e.interaction_blocked() && !e.document.view().loading()
            });
        }
        let removed_id = app.read(|e| e.document.accepted().project.photos[1].id);
        app.enter(|e, cx| e.browse_photo(removed_id, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        app.read(|e| {
            let document = e.document.accepted();
            let id = e.document.view().id().unwrap();
            assert_eq!(id, removed_id);
            assert!(e.document.view().loaded().is_some());
            let reference = document.exposure_slot(id).get().unwrap();
            assert!((reference.ev() - 1.3).abs() < 0.03)
        });
        app.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        app.read(|e| assert_eq!(e.document.accepted().project.photos.len(), 1));
        app.enter(|e, cx| e.add_raws(vec![replacement.path().to_owned()], cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        app.read(|e| {
            assert!(e.document.accepted().project.photos[1].id.0 > removed_id.0);
        });
        app.enter(|e, cx| e.browse_photo(e.document.accepted().project.photos[1].id, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        app.read(|e| {
            let document = e.document.accepted();
            let id = e.document.view().id().unwrap();
            assert_eq!(id, document.project.photos[1].id);
            assert!(e.document.view().loaded().is_some());
            let reference = document.exposure_slot(id).get().unwrap();
            assert!((reference.ev() - 2.3).abs() < 0.03);
            assert!(
                e.history_label(crate::editor::history::Direction::Redo)
                    .is_none()
            );
        });
    });
    loader.close();
}
