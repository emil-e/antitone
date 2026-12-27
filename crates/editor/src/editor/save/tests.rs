use super::*;
use crate::{
    application::test_support::with_application,
    editor::{FailureCase, tests::fixture},
};
use std::{path::PathBuf, sync::Arc, time::Duration};

fn editor() -> (Editor, crate::source::SourceLoader) {
    let mut editor = fixture();
    let path = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let mut document = Document::default();
    document.import(&[path]).unwrap();
    editor.document.install(document);
    editor
        .document
        .view()
        .set_id(editor.document.accepted().project.source_ids().next());
    let scheduler = crate::source::SourceLoader::new();
    editor.set_source_backend(Some(scheduler.provider(None)), None);
    (editor, scheduler)
}

#[test]
fn live_save_without_backend_or_paint_preserves_later_edits_history_visit_and_source_locators() {
    let (editor, scheduler) = editor();
    let hold = crate::background::testing::pause();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("written.antitone");
    with_application(editor, |app| {
        let (visit, store, locator) = app.read(|e| {
            (
                e.visit_lifetime(),
                e.document.cache.clone(),
                e.document
                    .accepted()
                    .source_path(e.document.view().id().unwrap())
                    .unwrap(),
            )
        });
        app.enter(|e, access| {
            e.document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 0.25;
            e.save_project(path.clone(), crate::project::Save::New, None, access);
        });
        app.pump();
        assert!(app.read(|e| e.interaction_blocked() && e.document.write.pending()));
        app.update(|e| {
            let before = e.history_snapshot();
            e.document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 0.5;
            e.record_edit(before, "Later exposure", None);
        });
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .input
                .film_baseline()
                .exposure,
            0.25
        );
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project.input.film_baseline().exposure,
                0.5
            );
            assert!(e.document.dirty());
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Later exposure")
            );
            assert!(visit.is_live());
            assert!(Arc::ptr_eq(&e.document.cache, &store));
            assert_eq!(
                e.document
                    .accepted()
                    .source_path(e.document.view().id().unwrap())
                    .unwrap(),
                locator
            );
            assert!(
                !e.interaction_blocked() && e.activities.view().is_none() && !e.dialogs.is_open()
            );
        });
    });
    scheduler.close();
}

#[test]
fn queued_save_excludes_later_discoveries_and_keeps_them_for_the_next_save() {
    use crate::project::{Project, Save, Source};
    let base = crate::raw_fixture::bayer_dng_with_rgb([6000; 3]);
    let raw =
        crate::preview_fixture::append(base.path(), [32, 32], &[128; 32 * 32 * 3], true, Some(2));
    let mut editor = Editor::state();
    editor.document.fixture().project.input = crate::processing::InputSettings::Digital {};
    let id = editor
        .document
        .fixture()
        .register(Source::new(raw.path().to_owned()))
        .unwrap();
    let loader = crate::source::SourceLoader::new();
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("before.antitone");
    let next = directory.path().join("after.antitone");
    with_application(editor, |app| {
        let hold = crate::background::testing::pause();
        app.enter(|e, cx| e.save_project(first.clone(), Save::New, None, cx));
        app.pump();
        let measured = app.read(|e| {
            assert!(e.document.write.pending());
            let photo = crate::editor::prepare_source(&e.document.accepted(), id, &loader, None);
            assert!(e.document.accepted().image_recipe(id).is_ok());
            let Some(crate::exposure_reference::ReferenceExposure::Matched(exposure)) =
                photo.reference
            else {
                panic!("expected a measured starting exposure");
            };
            exposure.ev
        });
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        let before = Project::load(&first).unwrap();
        assert_eq!(before.source(id).unwrap().orientation, None);
        assert_eq!(before.source(id).unwrap().starting_ev, None);
        app.enter(|e, cx| {
            assert!(!e.document.dirty());
            e.save_project(next.clone(), Save::New, None, cx);
        });
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        let after = Project::load(&next).unwrap();
        let photo = after.source(id).unwrap();
        assert!(photo.orientation.is_some());
        assert_eq!(photo.starting_ev, Some(measured));
    });
    loader.close();
}

#[test]
fn failed_live_save_preserves_destination_dirty_state_and_guarded_transition() {
    let (editor, scheduler) = editor();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("occupied.antitone");
    std::fs::write(&path, b"existing destination").unwrap();
    with_application(editor, |app| {
        app.enter(|e, access| {
            e.save_project(
                path.clone(),
                crate::project::Save::New,
                Some(crate::editor::Transition::Close),
                access,
            );
        });
        let accepted = app.read(|e| e.document.accepted().project.clone());
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        assert_eq!(std::fs::read(&path).unwrap(), b"existing destination");
        app.read(|e| {
            assert_eq!(e.document.accepted().project, accepted);
            assert!(e.document.dirty());
            assert!(e.document.files.closing());
            assert!(!e.document.write.pending() && !e.document.files.allow_close());
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::Save.title()
            );
            assert!(!e.interaction_blocked() && e.activities.view().is_none());
        });
    });
    scheduler.close();
}

#[test]
fn retiring_queued_write_drops_its_continuation_and_cannot_finish_a_new_operation() {
    let (editor, scheduler) = editor();
    let hold = crate::background::testing::pause();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("retired.antitone");
    with_application(editor, |app| {
        app.enter(|e, access| {
            e.save_project(
                path.clone(),
                crate::project::Save::New,
                Some(crate::editor::Transition::Close),
                access,
            );
        });
        assert!(app.read(|e| e.document.write.pending()));
        app.pump();
        app.enter(|e, _| e.new_project());
        app.pump();
        drop(hold);
        pollster::block_on(crate::background::run(|_| {})).unwrap();
        app.read(|e| {
            assert!(!e.document.write.pending());
            assert!(!e.interaction_blocked() && e.activities.view().is_none());
            assert!(e.document.accepted().project.sources.is_empty());
            assert!(!e.document.files.allow_close());
            assert!(!e.dialogs.is_open());
        });
        assert!(!path.exists());
    });
    scheduler.close();
}

#[test]
fn cancelling_the_after_save_decision_does_not_cancel_the_accepted_write_or_close() {
    let (editor, scheduler) = editor();
    let hold = crate::background::testing::pause();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved.antitone");
    with_application(editor, |app| {
        app.enter(|e, access| {
            e.save_project(
                path.clone(),
                crate::project::Save::New,
                Some(crate::editor::Transition::Close),
                access,
            );
        });
        app.pump();
        app.update(|e| e.document.files = Default::default());
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        assert!(path.exists());
        app.read(|e| {
            assert!(!e.document.dirty());
            assert!(!e.document.files.pending() && !e.document.files.allow_close());
            assert!(!e.document.write.pending());
        });
    });
    scheduler.close();
}

#[test]
fn successful_save_continues_new_open_and_close_without_another_ui_pass() {
    use crate::editor::Transition;
    let directory = tempfile::tempdir().unwrap();
    let opened = directory.path().join("opened.antitone");
    crate::project::Project::default()
        .save(&opened, crate::project::Save::New)
        .unwrap();
    for (name, transition) in [
        ("new", Transition::New),
        ("open", Transition::Open(opened.clone())),
        ("close", Transition::Close),
    ] {
        let (editor, scheduler) = editor();
        let written = directory.path().join(format!("written-{name}.antitone"));
        let store = Arc::downgrade(&editor.document.cache);
        with_application(editor, |app| {
            let captured = app.enter(|e, access| {
                e.save_project(
                    written.clone(),
                    crate::project::Save::New,
                    Some(transition.clone()),
                    access,
                );

                e.document.accepted().project.clone()
            });
            app.run_until(Duration::from_secs(15), |e| {
                !e.interaction_blocked() && !e.document.write.pending()
            });
            assert_eq!(crate::project::Project::load(&written).unwrap(), captured);
            app.read(|e| {
                assert!(!e.dialogs.is_open(), "{}", e.status);
                assert!(!e.document.files.pending() && e.activities.view().is_none());
                match &transition {
                    Transition::New => {
                        assert!(
                            e.document.accepted().project.sources.is_empty()
                                && e.document.accepted().path.is_none()
                        );
                        assert!(store.upgrade().is_none() && !e.document.files.allow_close());
                    }
                    Transition::Open(path) => {
                        assert_eq!(e.document.accepted().path.as_ref(), Some(path));
                        assert!(
                            e.document.accepted().project.sources.is_empty()
                                && store.upgrade().is_none()
                                && !e.document.files.allow_close()
                        );
                    }
                    Transition::Close => {
                        assert_eq!(
                            e.application_quit_state(),
                            crate::platform::host::QuitState::Approved
                        );
                        assert_eq!(e.document.accepted().path.as_ref(), Some(&written));
                        assert_eq!(e.document.accepted().project, captured);
                        assert!(!e.document.dirty() && store.upgrade().is_some());
                        assert!(!e.document_command_available());
                    }
                }
            });
        });
        scheduler.close();
    }
}

#[test]
fn failed_open_after_successful_save_keeps_the_written_document_without_a_ui_pass() {
    let (editor, scheduler) = editor();
    let directory = tempfile::tempdir().unwrap();
    let written = directory.path().join("written.antitone");
    let missing = directory.path().join("missing.antitone");
    with_application(editor, |app| {
        let accepted = app.enter(|e, access| {
            e.save_project(
                written.clone(),
                crate::project::Save::New,
                Some(crate::editor::Transition::Open(missing)),
                access,
            );

            e.document.accepted().project.clone()
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.files.pending() && !e.document.write.pending()
        });
        app.read(|e| {
            assert_eq!(e.document.accepted().path.as_ref(), Some(&written));
            assert_eq!(e.document.accepted().project, accepted);
            assert!(!e.document.dirty() && !e.document.files.allow_close());
            let notice = e.dialogs.message().expect("Open failed without a notice");
            assert!(notice.details.contains("missing.antitone"));
            assert!(!notice.details.contains("Project: Project:"));
        });
        assert_eq!(crate::project::Project::load(&written).unwrap(), accepted);
    });
    scheduler.close();
}

#[test]
fn acquisition_validates_physical_inputs_without_editor_and_keeps_the_parent_cache_on_failure() {
    let mut document = Document::default();
    document
        .import(
            &[PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                .join("tests/fixtures/raw/patches.dng")],
        )
        .unwrap();
    let parent = Arc::new(crate::source::PixelCache::new(0));
    let accepted = document.project.clone();
    let source = document.project.sources[0].id;
    let path = document.source_path(source).unwrap();
    let scan =
        crate::scan::DevelopedSource::open(&path, document.project.acquisition_wb()).unwrap();
    let key = crate::source::SourceKey::capture(
        &path,
        &crate::source::Development::from_developed(
            &scan,
            crate::source::DevelopmentWhiteBalance::AsShot,
        )
        .unwrap(),
    )
    .unwrap();
    parent.publish_source(key.clone(), scan.clone()).unwrap();
    let loader = crate::source::SourceLoader::new();
    let provider = loader.provider(Some(parent.clone()));
    let acquired = pollster::block_on(
        crate::editor::source::acquire(&document, source, provider.clone()).unwrap(),
    )
    .unwrap();
    assert!(Arc::ptr_eq(&acquired.developed, &scan));
    let mut candidate = document.clone();
    candidate.project.source_mut(source).unwrap().path = "missing-source.dng".into();
    let load = crate::editor::source::acquire(&candidate, source, provider).unwrap();
    assert!(pollster::block_on(load).is_err());
    assert_eq!(document.project, accepted);
    assert!(Arc::ptr_eq(&parent.get(&key).unwrap(), &scan));
    loader.close();
}
