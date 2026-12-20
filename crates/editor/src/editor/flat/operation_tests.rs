use super::*;

use crate::{
    application::test_support::{TestApplication, with_application},
    editor::{document::Document, source::provider_fixture::ProviderFixture, tests::fixture},
    source::{SourceLoader, SourceProvider},
};
use std::sync::{Arc, atomic::Ordering};
use std::{path::PathBuf, sync::atomic::AtomicUsize, time::Duration};

fn path(name: &str) -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw")
        .join(name)
}

fn editor() -> Editor {
    editor_with_provider(SourceLoader::new().provider(None))
}

fn editor_with_provider(provider: Arc<dyn SourceProvider>) -> Editor {
    let mut e = fixture();
    e.document = Document::default().into();
    e.set_dmin(None);
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });

    e.source_backend = Some(provider);
    e.display.renderer =
        Some(crate::editor::display::DisplayFixture::for_device(&device).renderer(&queue));
    e.document.visit.preview.working =
        crate::editor::working_view::WorkingView::new(e.display.renderer.clone().unwrap());
    e
}

#[test]
fn flat_reuses_unity_pixels_without_initializing_a_registered_photo() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
    let path = file.path().to_owned();
    with_application(editor(), |app| {
        let open = |app: &mut TestApplication<'_, Editor>| {
            app.enter(|e, cx| e.begin_flat_edit(path.clone(), None, cx));
            wait(app);
            app.read(|e| {
                let edit = e.document.flat_edit().expect("drawable reference");
                let edit = edit.borrow();
                edit.view.ready.as_ref().unwrap().source.clone()
            })
        };
        let bare = open(app);
        assert_eq!(bare.white_balance(), crate::source::UNITY_WB);
        let id = app.update(|e| {
            e.finish_flat_edit();
            e.document
                .fixture()
                .register(Source::new(path.clone()))
                .unwrap()
        });
        let registered = open(app);
        assert!(Arc::ptr_eq(&bare, &registered));
        app.update(|e| {
            let document = e.document.accepted();
            assert!(document.source_key(id).is_err());
            assert!(
                document
                    .photo_facts(document.project.source(id).unwrap())
                    .initial_orientation()
                    .is_none()
            );
            e.finish_flat_edit();
            e.document.fixture().project.input = InputSettings::Digital {};
        });
        assert!(Arc::ptr_eq(&bare, &open(app)));
        app.update(|e| {
            let document = e.document.accepted();
            assert!(document.source_key(id).is_err());
            assert!(document.exposure_slot(id).get().is_none());
            e.finish_flat_edit();
            e.document
                .fixture()
                .project
                .remove_from_filmstrip(id)
                .unwrap();
        });
        assert!(Arc::ptr_eq(&bare, &open(app)));
        app.read(|e| assert!(e.document.accepted().project.sources.is_empty()));
    });
}

#[cfg(unix)]
#[test]
fn flat_resolves_the_chosen_locator_on_demand_and_keeps_its_name_when_reusing_a_photo() {
    let directory = tempfile::tempdir().unwrap();
    let alias = directory.path().join("scanner.dng");
    with_application(editor(), |app| {
        app.enter(|e, cx| e.add_raws(vec![path("bare-light.dng")], cx));
        wait(app);
        let photo = app.read(|e| {
            e.document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .developed
                .clone()
        });
        app.enter(|e, cx| e.begin_flat_edit(alias.clone(), None, cx));
        std::os::unix::fs::symlink(path("bare-light.dng"), &alias).unwrap();
        wait(app);
        app.read(|e| {
            let edit = e.document.flat_edit().unwrap();
            let edit = edit.borrow();
            let reference = edit.view.ready.as_ref().unwrap();
            assert!(Arc::ptr_eq(&photo, &reference.source));
            assert_eq!(reference.path, alias);
        });
        apply(app);
        wait(app);
        app.read(|e| {
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .input
                    .flat_field()
                    .unwrap()
                    .reference_name,
                "scanner.dng"
            );
            assert_eq!(e.document.accepted().project.sources.len(), 1);
        });
    });
}

#[test]
fn reference_draft_survives_import_and_photo_removal_and_applies_to_current_document() {
    let e = editor();
    with_application(e, |app| {
        begin(app, "bare-light.dng");
        wait(app);
        app.read(|editor| assert!(editor.document.flat_edit().is_some()));
        import(app);
        let removed = app.read(|editor| editor.document.visit.current_source.unwrap());
        app.enter(|editor, cx| editor.request_removal(cx));
        app.read(|editor| assert!(editor.dialogs.is_open()));
        app.update(|editor| editor.dialogs.answer_for_test("Remove photos"));
        app.run_until(Duration::from_secs(20), |editor| {
            editor.document.accepted().project.source(removed).is_err()
        });
        app.read(|editor| {
            assert!(editor.document.flat_edit().is_some());
            assert!(editor.document.accepted().project.sources.is_empty());
        });
        apply(app);
        wait(app);
        app.read(|editor| {
            assert!(
                editor.document.accepted().project.sources.is_empty(),
                "reference acceptance must not resurrect removed photos"
            );
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .flat_field()
                    .is_some(),
                "{}",
                editor.status
            );
            assert!(
                editor.correction().prepared().is_some(),
                "{}",
                editor.status
            );
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                Some("Correction")
            );
        });
    });
}

fn begin(app: &TestApplication<'_, Editor>, name: &str) {
    let cx = app.access();
    app.update(|e| e.begin_flat_edit(path(name), None, &cx));
}

fn apply(app: &TestApplication<'_, Editor>) {
    let cx = app.access();
    app.update(|e| e.apply_flat_edit(&cx));
}

fn wait(app: &mut TestApplication<'_, Editor>) {
    let cx = app.access();
    app.run_until(Duration::from_secs(20), |e| {
        let _ = e.correction();
        e.document.correction.observe(&cx);
        !e.interaction_blocked() && !e.document.visit.source.pending() && !e.correction().pending()
    });
}

fn import(app: &mut TestApplication<'_, Editor>) {
    app.enter(|e, cx| {
        e.add_raws(vec![path("illuminated-patches.dng")], cx);
    });
    app.run_until(Duration::from_secs(20), |e| {
        !e.interaction_blocked() && !e.document.visit.source.pending()
    });
}

#[test]
fn reference_proposal_and_correction_finish_without_backend_or_paint_and_keep_working_context() {
    let reference_reads = Arc::new(AtomicUsize::new(0));
    let observed = reference_reads.clone();
    let provider = ProviderFixture::observing(SourceLoader::new().provider(None), move |key, _| {
        if key.path() == path("bare-light.dng") {
            observed.fetch_add(1, Ordering::Relaxed);
        }
    });
    with_application(editor_with_provider(provider), |app| {
        import(app);
        app.run_until(Duration::from_secs(20), |e| {
            !e.document.visit.preview.preparing_proxy()
        });
        let (before, visit, camera) = app.update(|e| {
            let camera = e.document.visit.source.ready.as_ref().unwrap().clone();
            let proxy = e.document.visit.preview.developed_proxy().cloned().unwrap();
            e.document.visit.viewport.zoom = Some(1.375);
            (e.history_snapshot(), e.visit_lifetime(), (camera, proxy))
        });
        begin(app, "bare-light.dng");
        assert!(app.read(|e| e.document.flat_edit().unwrap().borrow().task.is_some()));
        wait(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(e.test_pick_region().is_some());
            assert!(
                e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .ready
                    .is_some()
            );
            assert!(visit.upgrade().is_some());
        });
        apply(app);
        wait(app);
        app.read(|e| {
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            assert!(e.document.flat_edit().is_none());
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .source_ids()
                    .collect::<Vec<_>>(),
                before.source_ids().collect::<Vec<_>>()
            );
            assert_eq!(e.document.visit.viewport.zoom, Some(1.375));
            assert_eq!(e.document.accepted().project.dmin(), before.dmin());
            assert_eq!(
                e.document.visit.source.ready.as_ref().unwrap().key.path(),
                path("illuminated-patches.dng")
            );
            assert!(visit.upgrade().is_some());
            let ready = e.document.visit.source.ready.as_ref().unwrap();
            assert!(Arc::ptr_eq(&camera.0.developed, &ready.developed));
            assert!(
                camera
                    .1
                    .same_source(e.document.visit.preview.developed_proxy().unwrap()),
                "correction must retain the uploaded camera input"
            );
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Correction")
            );
        });
        assert_eq!(
            reference_reads.load(Ordering::Relaxed),
            1,
            "estimation must consume the captured reference, not reopen it"
        );
        let accepted = app.read(|e| e.document.accepted().project.clone());
        let current = app.read(|e| {
            e.document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .developed
                .clone()
        });
        begin(app, "missing-reference.dng");
        wait(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project, accepted);
            assert!(Arc::ptr_eq(
                &current,
                &e.document.visit.source.ready.as_ref().unwrap().developed
            ));
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::FlatReference.title()
            );
        });
    });
}

#[test]
fn correction_acquisition_rejects_an_existing_edit_without_retiring_it_or_its_reference_tool() {
    with_application(editor(), |app| {
        begin(app, "bare-light.dng");
        wait(app);
        let (before, mut edit) = app.update(|e| {
            let before = e.document.accepted().project.clone();
            (before, e.edit_project("Existing edit").unwrap())
        });
        apply(app);
        app.read(|e| {
            assert!(
                e.document.flat_edit().is_some(),
                "rejected Apply retains the reference"
            );
            assert!(e.document.flat_correction.is_none());
            assert!(
                e.document
                    .editing
                    .project_preview()
                    .same_edit(&edit.preview())
            );
            assert!(!e.document.editing.document_preview().active());
            assert_eq!(e.document.accepted().project, before);
            assert!(e.history_label(history::Direction::Undo).is_none());
            assert!(!e.dialogs.is_open());
        });
        edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.25)
            .unwrap();
        app.update(|e| e.commit_project(edit).unwrap());
        apply(app);
        wait(app);
        app.read(|e| {
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            assert_eq!(
                e.document.accepted().project.input.film_baseline().exposure,
                0.25
            );
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Correction")
            );
        });
    });
}

#[test]
fn accepted_correction_outlives_tool_dismissal_before_and_after_its_first_poll() {
    for poll in [false, true] {
        with_application(editor(), |app| {
            import(app);
            begin(app, "bare-light.dng");
            wait(app);
            let before = app.read(|editor| editor.document.accepted().project.clone());
            let hold = crate::background::testing::pause();
            apply(app);
            let publication = app.update(|editor| {
                assert!(
                    editor.document.flat_edit().is_none(),
                    "Apply ends selection synchronously"
                );
                assert!(editor.interaction_blocked());
                assert_eq!(editor.document.accepted().project, before);
                assert_eq!(editor.document.project_snapshot(), before);
                assert!(editor.correction().prepared().is_none());
                assert!(editor.edit_project("Overlapping edit").is_err());
                assert_eq!(
                    editor.history_label(history::Direction::Undo),
                    Some("Import photos")
                );
                editor.document.editing.document_preview()
            });
            if poll {
                app.pump();
            }
            app.update(Editor::finish_flat_edit);
            app.read(|editor| {
                assert!(publication.active());
                assert!(editor.interaction_blocked());
                assert_eq!(editor.document.accepted().project, before);
            });
            drop(hold);
            wait(app);
            app.read(|editor| {
                assert!(
                    editor.correction().prepared().is_some(),
                    "{}",
                    editor.status
                );
                assert!(editor.document.flat_edit().is_none());
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .source_ids()
                        .collect::<Vec<_>>(),
                    before.source_ids().collect::<Vec<_>>()
                );
                assert_eq!(editor.document.accepted().project.dmin(), before.dmin());
                assert_eq!(
                    editor.history_label(crate::editor::history::Direction::Undo),
                    Some("Correction")
                );
            });
        });
    }
}

#[test]
fn retiring_preparation_or_replacing_accepted_work_cannot_publish_into_a_successor_document() {
    for accept in [false, true] {
        with_application(editor(), |app| {
            let before = app.read(|e| e.document.accepted().project.clone());
            if accept {
                begin(app, "bare-light.dng");
                wait(app);
            }
            let hold = crate::background::testing::pause();
            if accept {
                apply(app);
            } else {
                begin(app, "bare-light.dng");
            }
            let publication = app.read(|e| {
                let preview = e.document.editing.document_preview();
                preview.active().then_some(preview)
            });
            assert_eq!(publication.is_some(), accept);
            app.pump();
            app.update(Editor::finish_flat_edit);
            app.pump();
            app.read(|e| {
                assert_eq!(e.document.accepted().project, before);
                assert_eq!(e.interaction_blocked(), accept);
                assert_eq!(e.document.flat_correction.is_some(), accept);
                assert!(e.document.flat_edit().is_none());
            });
            app.enter(|e, _| {
                e.new_project();
            });
            app.read(|e| {
                assert!(
                    publication.as_ref().is_none_or(|owner| !e
                        .document
                        .editing
                        .document_preview()
                        .same_edit(owner))
                )
            });
            app.read(|e| assert!(!e.document.write.pending()));
            drop(hold);
            wait(app);
            app.read(|e| {
                assert!(!e.dialogs.is_open());
                assert!(e.document.accepted().project.input.flat_field().is_none());
            });
        });
    }
}

#[test]
fn input_rejects_an_owned_correction_without_retiring_its_work_or_visit() {
    with_application(editor(), |app| {
        import(app);
        let (before, pixels, visit) = app.update(|e| {
            (
                e.history_snapshot(),
                e.document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed
                    .clone(),
                e.visit_lifetime(),
            )
        });
        begin(app, "bare-light.dng");
        wait(app);
        let hold = crate::background::testing::pause();
        apply(app);
        let publication = app.read(|e| e.document.editing.document_preview());
        app.pump();
        app.enter(|e, cx| e.request_input(crate::processing::InputSettings::Digital {}, cx));
        app.read(|e| {
            assert!(e.document.flat_edit().is_none());
            assert!(e.document.visit.source.ready.is_some());

            assert!(e.document.flat_correction.is_some());
            assert!(!e.dialogs.is_open());
            assert!(
                e.document
                    .editing
                    .document_preview()
                    .same_edit(&publication)
            );
        });
        drop(hold);
        wait(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project.sources, before.sources);
            assert!(e.document.accepted().project.input.is_negative());
            assert!(e.document.flat_edit().is_none() && e.correction().prepared().is_some());
            assert!(Arc::ptr_eq(
                &pixels,
                &e.document.visit.source.ready.as_ref().unwrap().developed
            ));
            assert!(visit.upgrade().is_some());
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Correction")
            );
        });
    });
}

#[test]
fn departed_reference_waiter_cannot_publish_into_a_new_setup_for_the_same_source() {
    let (provider, held) =
        ProviderFixture::holding_after_acquisition(SourceLoader::new().provider(None), |key, _| {
            key.path() == path("bare-light.dng")
        });
    with_application(editor_with_provider(provider), |app| {
        begin(app, "bare-light.dng");
        let retired = held.wait_in(app, Duration::from_secs(15));
        app.update(Editor::finish_flat_edit);
        app.pump();
        assert!(retired.is_retired());

        begin(app, "bare-light.dng");
        let current = held.wait_in(app, Duration::from_secs(15));
        assert_eq!(current.key, retired.key);
        assert_eq!(current.priority, Priority::Foreground);
        assert!(!retired.resume(), "retired preparation cannot publish");
        app.read(|e| {
            assert!(
                e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .ready
                    .is_none()
            )
        });
        assert!(current.resume());

        wait(app);
        app.read(|e| {
            assert!(
                e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .ready
                    .is_some()
            );
            assert!(e.document.visit.source.ready.is_none());
            assert!(e.document.accepted().project.input.flat_field().is_none());
        });
    });
}

#[test]
fn reference_session_keeps_its_prepared_input_when_the_display_visit_retires() {
    with_application(editor(), |app| {
        begin(app, "bare-light.dng");
        wait(app);
        app.update(|e| {
            e.replace_photo_scope(e.document.visit.current_source);
            assert!(e.document.visit.source.ready.is_none());
            assert!(
                e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .ready
                    .is_some()
            );
        });
        apply(app);
        assert!(app.read(|e| e.document.flat_correction.is_some()));
        wait(app);
        app.read(|e| {
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            assert!(e.document.accepted().project.sources.is_empty());
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .input
                    .flat_field()
                    .unwrap()
                    .reference_name,
                "bare-light.dng"
            );
        });
    });
}

#[test]
fn history_interpretation_change_retires_the_old_stage_reference_scope() {
    with_application(editor(), |app| {
        import(app);
        app.enter(|e, cx| e.request_input(crate::processing::InputSettings::Digital {}, cx));
        app.update(|e| {
            if e.document.input_change.is_some() {
                e.dialogs.answer_for_test("Switch stage");
            }
        });
        wait(app);
        assert!(app.read(|e| !e.document.accepted().project.input.is_negative()));
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        wait(app);
        assert!(app.read(|e| e.document.accepted().project.input.is_negative()));
        begin(app, "bare-light.dng");
        wait(app);
        app.read(|e| {
            assert!(
                e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .ready
                    .is_some()
            )
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Redo, cx));
        wait(app);
        let restored = app.read(|e| {
            assert!(!e.document.accepted().project.input.is_negative());
            assert!(e.document.flat_edit().is_none());
            assert!(!e.has_hosted_tool());
            e.document.accepted().project.clone()
        });
        apply(app);
        app.pump();
        app.read(|e| assert_eq!(e.document.accepted().project, restored));
    });
}

#[test]
fn history_keeps_the_prepared_reference_and_apply_uses_the_restored_document() {
    with_application(editor(), |app| {
        import(app);
        let before = app.update(|e| {
            let before = e.document.accepted().project.clone();
            let mut edit = e.edit_project("Grain").unwrap();
            edit.update(|project| project.rendering.grain.amount = 0.12)
                .unwrap();
            e.commit_project(edit).unwrap();
            before
        });
        begin(app, "bare-light.dng");
        wait(app);
        let (reference, region) = app.read(|e| {
            let state = e.document.flat_edit().unwrap();
            let state = state.borrow();
            (
                state.view.ready.as_ref().unwrap().source.clone(),
                state.region,
            )
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            let state = e.document.flat_edit().unwrap();
            let state = state.borrow();
            assert!(Arc::ptr_eq(
                &reference,
                &state.view.ready.as_ref().unwrap().source
            ));
            assert_eq!(state.region, region);
        });
        apply(app);
        wait(app);
        app.read(|e| {
            assert!(e.document.flat_edit().is_none());
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            assert_eq!(e.document.accepted().project.rendering, before.rendering);
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Correction")
            );
        });
    });
}

#[test]
fn switching_an_empty_corrected_document_clears_the_map_and_undo_restores_it_without_a_reference_record()
 {
    with_application(editor(), |app| {
        begin(app, "bare-light.dng");
        wait(app);
        apply(app);
        wait(app);
        let corrected = app.read(|e| {
            assert!(e.document.accepted().project.sources.is_empty());
            assert!(e.correction().prepared().is_some());
            e.document.accepted().project.clone()
        });
        app.enter(|e, cx| e.apply_input(crate::processing::InputSettings::Digital {}, cx));
        app.read(|e| {
            assert!(e.document.accepted().project.input.flat_field().is_none());
            assert!(e.correction().prepared().is_none());
            assert_eq!(
                e.document.accepted().project.input,
                crate::processing::InputSettings::Digital {}
            );
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Input stage")
            );
        });
        app.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        wait(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project, corrected);
            assert_eq!(
                e.correction().prepared().unwrap().field().clone(),
                corrected.input.flat_field().unwrap().map
            );
            assert!(e.document.accepted().project.sources.is_empty());
        });
    });
}

#[test]
fn accepted_correction_completes_after_the_display_visit_retires() {
    with_application(editor(), |app| {
        import(app);
        let (before, pixels, viewport, source) = app.update(|e| {
            e.document.visit.viewport.zoom = Some(1.375);
            (
                e.history_snapshot(),
                e.document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed
                    .clone(),
                e.document.visit.viewport,
                e.document.source,
            )
        });
        begin(app, "bare-light.dng");
        wait(app);
        app.read(|e| {
            assert!(Arc::ptr_eq(
                &pixels,
                &e.document.visit.source.ready.as_ref().unwrap().developed
            ))
        });
        let hold = crate::background::testing::pause();
        apply(app);
        let publication = app.read(|e| e.document.editing.document_preview());
        app.pump();
        app.update(|e| {
            e.replace_photo_scope(e.document.visit.current_source);
            e.finish_flat_edit();
            assert!(publication.active());
            assert!(e.interaction_blocked() && !e.has_hosted_tool());
            assert_eq!(e.document.accepted().project, before);
        });
        drop(hold);
        wait(app);
        app.read(|e| {
            assert!(e.document.flat_edit().is_none());
            assert!(!e.interaction_blocked() && e.activities.view().is_none());
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .source_ids()
                    .collect::<Vec<_>>(),
                before.source_ids().collect::<Vec<_>>()
            );
            assert_eq!(e.document.accepted().project.dmin(), before.dmin());
            assert_eq!(e.document.visit.viewport, viewport);
            assert_eq!(e.document.source, source);
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Correction")
            );
        });
    });
}

#[test]
fn reference_failure_after_a_visit_change_finishes_its_own_preparation_activity() {
    with_application(editor(), |app| {
        import(app);
        let (before, pixels, viewport, source) = app.read(|e| {
            (
                e.document.accepted().project.clone(),
                e.document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed
                    .clone(),
                e.document.visit.viewport,
                e.document.source,
            )
        });
        begin(app, "missing-reference.dng");
        app.read(|e| {
            assert!(Arc::ptr_eq(
                &pixels,
                &e.document.visit.source.ready.as_ref().unwrap().developed
            ))
        });
        app.update(|e| {
            e.replace_photo_scope(e.document.visit.current_source);
        });
        wait(app);
        app.read(|e| {
            assert!(e.document.flat_edit().is_none() && e.activities.view().is_none());
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::FlatReference.title()
            );
            assert_eq!(e.document.accepted().project, before);
            assert_eq!(e.document.visit.viewport, viewport);
            assert_eq!(e.document.source, source);
            assert!(e.document.visit.source.ready.is_none());
        });
    });
}

#[test]
fn invalid_measured_support_fails_without_accepting_reference_records_or_history() {
    with_application(editor(), |app| {
        let before = app.read(|e| e.document.accepted().project.clone());
        begin(app, "bare-light.dng");
        wait(app);
        app.update(|e| {
            let area = e
                .document
                .flat_edit()
                .unwrap()
                .borrow()
                .view
                .ready
                .as_ref()
                .unwrap()
                .source
                .area();
            e.set_test_pick_region(Some(crate::coverage::Coverage::rectangle(
                crate::raw::Rect {
                    x: area.x,
                    y: area.y,
                    width: 2,
                    height: 2,
                },
            )));
        });
        apply(app);
        assert!(
            app.read(|e| e.document.flat_correction.is_some()),
            "integer support reaches the actual estimator"
        );
        wait(app);
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(e.document.flat_edit().is_none() && e.correction().prepared().is_none());
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::FlatCorrection.title()
            );
            assert!(
                e.history_label(crate::editor::history::Direction::Undo)
                    .is_none()
            );
        });
    });
}

#[test]
fn failed_replacement_preserves_the_previous_correction_and_adds_no_history_entry() {
    with_application(editor(), |app| {
        let original = app.read(|editor| editor.document.accepted().project.clone());
        begin(app, "bare-light.dng");
        wait(app);
        apply(app);
        wait(app);
        let (accepted, correction) = app.read(|editor| {
            (
                editor.document.accepted().project.clone(),
                editor.correction().prepared().cloned().unwrap(),
            )
        });
        begin(app, "bare-light.dng");
        wait(app);
        app.update(|editor| {
            let area = editor
                .document
                .flat_edit()
                .unwrap()
                .borrow()
                .view
                .ready
                .as_ref()
                .unwrap()
                .source
                .area();
            editor.set_test_pick_region(Some(crate::coverage::Coverage::rectangle(
                crate::raw::Rect {
                    x: area.x,
                    y: area.y,
                    width: 2,
                    height: 2,
                },
            )));
        });
        apply(app);
        app.read(|editor| {
            assert!(!editor.has_hosted_tool() && editor.document.flat_correction.is_some());
            assert_eq!(editor.document.accepted().project, accepted);
            assert!(Arc::ptr_eq(
                editor.correction().prepared().unwrap(),
                &correction
            ));
        });
        wait(app);
        app.read(|editor| {
            assert_eq!(
                editor.dialogs.message().unwrap().title,
                FailureCase::FlatCorrection.title()
            );
            assert_eq!(editor.document.accepted().project, accepted);
            assert!(Arc::ptr_eq(
                editor.correction().prepared().unwrap(),
                &correction
            ));
        });
        let context = egui::Context::default();
        frame(app, &context, vec![]);
        frame(app, &context, key(egui::Key::Escape));
        app.read(|editor| {
            assert!(
                !editor.dialogs.is_open(),
                "acknowledge the rejected replacement before Undo"
            )
        });
        app.enter(|editor, cx| {
            editor.restore_history(crate::editor::history::Direction::Undo, cx);
            assert_eq!(editor.document.accepted().project, original);
            assert!(editor.correction().prepared().is_none());
            assert!(!editor.interaction_blocked());
            assert!(
                editor
                    .history_label(crate::editor::history::Direction::Redo)
                    .is_some()
            );
        });
        wait(app);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, original);
            assert!(editor.correction().prepared().is_none());
        });
    });
}

#[test]
fn missing_reference_services_finish_activity_and_preserve_accepted_state() {
    let mut e = fixture();
    crate::editor::tests::add_ready_fixture(&mut e);
    let pixels = e
        .document
        .visit
        .source
        .ready
        .as_ref()
        .unwrap()
        .developed
        .clone();
    with_application(e, |app| {
        let before = app.update(|e| e.history_snapshot());
        begin(app, "bare-light.dng");
        assert!(
            app.read(|e| e.interaction_blocked()
                && e.document.flat_edit().unwrap().borrow().task.is_some())
        );
        wait(app);
        app.read(|e| {
            assert!(!e.interaction_blocked() && e.activities.view().is_none());
            assert!(e.document.flat_edit().is_none());
            assert_eq!(e.document.accepted().project, before);
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::FlatReference.title()
            );
            assert!(Arc::ptr_eq(
                &pixels,
                &e.document.visit.source.ready.as_ref().unwrap().developed
            ));
        });
    });
}

#[test]
fn ending_setup_while_waiting_for_support_leaves_the_working_view_and_allows_a_new_setup() {
    with_application(editor(), |app| {
        import(app);
        let (before, pixels, viewport, source) = app.update(|e| {
            e.document.visit.viewport.zoom = Some(1.375);
            (
                e.history_snapshot(),
                e.document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed
                    .clone(),
                e.document.visit.viewport,
                e.document.source,
            )
        });
        begin(app, "bare-light.dng");
        wait(app);
        app.update(|e| {
            assert!(
                e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .ready
                    .is_some()
            );
            assert!(!e.interaction_blocked());
            e.finish_flat_edit();
        });
        app.pump();
        app.read(|e| {
            assert!(
                e.document.flat_edit().is_none()
                    && !e.interaction_blocked()
                    && e.activities.view().is_none()
            );
            assert_eq!(e.document.accepted().project, before);
            assert_eq!(e.document.visit.viewport, viewport);
            assert_eq!(e.document.source, source);
            assert!(Arc::ptr_eq(
                &pixels,
                &e.document.visit.source.ready.as_ref().unwrap().developed
            ));
        });
        begin(app, "bare-light.dng");
        wait(app);
        apply(app);
        wait(app);
        app.read(|e| assert!(e.correction().prepared().is_some(), "{}", e.status));
    });
}

#[test]
fn retired_setup_cleanup_does_not_end_a_new_reference_interaction() {
    with_application(editor(), |app| {
        import(app);
        let before = app.read(|e| e.document.accepted().project.clone());
        begin(app, "bare-light.dng");
        wait(app);
        app.enter(|e, cx| {
            e.finish_flat_edit();
            e.begin_flat_edit(path("bare-light.dng"), None, cx);
        });
        wait(app);
        app.read(|e| {
            let edit = e
                .document
                .flat_edit()
                .expect("replacement setup remains active");
            assert!(edit.borrow().view.ready.is_some());
            assert!(!e.interaction_blocked());
            assert!(e.test_pick_region().is_some());
            assert_eq!(e.document.accepted().project, before);
        });
        apply(app);
        wait(app);
        app.read(|e| assert!(e.correction().prepared().is_some(), "{}", e.status));
    });
}

#[test]
fn correction_uses_the_prepared_reference_even_if_its_file_disappears_before_apply() {
    let directory = tempfile::tempdir().unwrap();
    let reference = directory.path().join("captured-light.dng");
    std::fs::copy(path("bare-light.dng"), &reference).unwrap();
    with_application(editor(), |app| {
        app.enter(|e, cx| e.begin_flat_edit(reference.clone(), None, cx));
        wait(app);
        app.read(|e| assert!(e.test_pick_region().is_some()));
        std::fs::remove_file(&reference).unwrap();
        apply(app);
        wait(app);
        app.read(|e| {
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            let document = e.document.accepted();
            let settings = document.project.input.flat_field().unwrap();
            assert_eq!(settings.reference_name, "captured-light.dng");
            assert!(document.project.sources.is_empty());
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Correction")
            );
        });
    });
}

#[test]
fn correction_estimation_toggle_and_removal_do_not_load_an_unavailable_selected_photo() {
    let directory = tempfile::tempdir().unwrap();
    with_application(editor(), |app| {
        import(app);
        let (selected, visit) = app.enter(|e, cx| {
            let missing = directory.path().join("missing-selected.dng");
            let selected = e
                .document
                .fixture()
                .register(crate::project::Source::new(missing))
                .unwrap();
            e.browse_photo(selected, cx);
            (selected, e.visit_lifetime())
        });
        app.run_until(Duration::from_secs(20), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert!(e.document.visit.source.ready.is_none());
            assert!(e.document.accepted().project.input.flat_field().is_none());
        });
        begin(app, "bare-light.dng");
        wait(app);
        apply(app);
        wait(app);
        let accepted = app.read(|e| {
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            e.document.accepted().project.clone()
        });
        for bypass in [true, false] {
            app.update(|e| e.set_flat_preview_bypass(bypass));
            app.read(|e| {
                assert_eq!(e.preview_bypasses_flat_field(), bypass);
                assert_eq!(e.document.accepted().project, accepted);
                assert!(e.correction().prepared().is_some(), "{}", e.status);
                assert!(e.document.visit.source.ready.is_none());
                assert!(!e.document.visit.source.pending());
                assert_eq!(e.document.visit.current_source, Some(selected));
                assert!(visit.upgrade().is_some());
            });
        }
        app.enter(|e, cx| e.clear_correction(cx));
        wait(app);
        app.read(|e| {
            let mut cleared = accepted;
            *cleared.input.flat_field_mut().unwrap() = None;
            assert_eq!(e.document.accepted().project, cleared, "{}", e.status);
            assert!(e.correction().prepared().is_none());
            assert!(e.document.visit.source.ready.is_none());
            assert!(!e.document.visit.source.pending());
            assert_eq!(e.document.visit.current_source, Some(selected));
            assert!(visit.upgrade().is_some());
        });
    });
}

#[test]
fn each_correction_change_is_one_exact_undo_and_redo() {
    with_application(editor(), |app| {
        import(app);
        let mut versions = vec![app.read(|e| e.document.accepted().project.clone())];
        begin(app, "bare-light.dng");
        wait(app);
        apply(app);
        wait(app);
        versions.push(app.read(|e| {
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            e.document.accepted().project.clone()
        }));
        app.enter(|e, cx| e.clear_correction(cx));
        wait(app);
        versions.push(app.read(|e| e.document.accepted().project.clone()));
        for expected in versions[..versions.len() - 1].iter().rev() {
            app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
            wait(app);
            app.read(|e| {
                assert_eq!(&e.document.accepted().project, expected, "{}", e.status);
                assert_eq!(
                    e.correction().prepared().is_some(),
                    expected.input.flat_field().is_some()
                );
            });
        }
        app.read(|e| {
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Import photos")
            )
        });
        for expected in &versions[1..] {
            app.enter(|e, cx| e.restore_history(history::Direction::Redo, cx));
            wait(app);
            app.read(|e| {
                assert_eq!(&e.document.accepted().project, expected, "{}", e.status);
                assert_eq!(
                    e.correction().prepared().is_some(),
                    expected.input.flat_field().is_some()
                );
            });
        }
        app.read(|e| assert!(e.history_label(history::Direction::Redo).is_none()));
    });
}

#[test]
fn apply_captures_support_before_the_correction_task_runs() {
    with_application(editor(), |app| {
        import(app);
        begin(app, "bare-light.dng");
        wait(app);
        let former = app.read(|e| e.document.flat_edit().unwrap());
        let chosen = app.enter(|e, cx| {
            let area = e
                .document
                .flat_edit()
                .unwrap()
                .borrow()
                .view
                .ready
                .as_ref()
                .unwrap()
                .source
                .area();
            let chosen = e.test_pick_region().unwrap().exact_rectangle(area).unwrap();
            e.apply_flat_edit(cx);
            let later = crate::raw::Rect {
                x: chosen.x + 8,
                y: chosen.y + 8,
                width: chosen.width - 16,
                height: chosen.height - 16,
            };
            assert_ne!(chosen, later);
            former.borrow_mut().region = Some(crate::coverage::Coverage::rectangle(later));
            assert_eq!(
                former.borrow().region.unwrap().exact_rectangle(area),
                Some(later)
            );
            assert!(e.document.flat_edit().is_none());
            chosen
        });
        wait(app);
        app.read(|e| {
            let map = e.correction().map().expect("correction accepted").clone();
            assert_eq!(
                map.area(),
                [chosen.x, chosen.y, chosen.width, chosen.height]
            );
        });
    });
}

#[test]
fn correction_after_reference_selection_does_not_require_a_source_provider() {
    with_application(editor(), |app| {
        import(app);
        begin(app, "bare-light.dng");
        wait(app);
        app.update(|e| e.source_backend = None);
        apply(app);
        wait(app);
        app.read(|e| {
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            assert!(e.document.flat_edit().is_none());
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Correction")
            );
        });
    });
}

fn frame(
    app: &TestApplication<'_, Editor>,
    context: &egui::Context,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    context.enable_accesskit();
    let cx = app.access();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| app.update(|e| e.draw_ui(ui, &cx)));
        },
    );
    output.textures_delta.clear();
    output
}

fn key(key: egui::Key) -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]
}

fn click(app: &TestApplication<'_, Editor>, context: &egui::Context, label: &str) {
    let output = frame(app, context, vec![]);
    let nodes = output.platform_output.accesskit_update.unwrap().nodes;
    let action = &nodes
        .iter()
        .find(|(_, node)| {
            node.role() == egui::accesskit::Role::Button && node.label() == Some(label)
        })
        .unwrap()
        .1;
    assert!(!action.is_disabled());
    let bounds = action.bounds().unwrap();
    let pos = egui::pos2(
        ((bounds.x0 + bounds.x1) * 0.5) as f32,
        ((bounds.y0 + bounds.y1) * 0.5) as f32,
    );
    for pressed in [true, false] {
        frame(
            app,
            context,
            vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

#[test]
fn reference_button_and_enter_accept_and_return_without_post_draw_launchers_or_another_paint() {
    for enter in [false, true] {
        with_application(editor(), |app| {
            import(app);
            let context = egui::Context::default();
            for _ in 0..4 {
                frame(app, &context, vec![]);
            }
            let (before, selected, viewport, source) = app.update(|e| {
                e.document.visit.viewport.zoom = Some(1.375);
                (
                    e.history_snapshot(),
                    e.document.visit.current_source,
                    e.document.visit.viewport,
                    e.document.source,
                )
            });
            // Supply the chooser's path through the real admitted control action.
            app.enter(|e, cx| FlatTool::open(e, path("bare-light.dng"), None, cx));
            wait(app);
            let region = app.update(|e| {
                let region = e.test_pick_region().expect("proposed reference support");
                e.set_test_pick_region(None);
                region
            });
            let disabled = frame(app, &context, vec![])
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes;
            assert!(
                disabled
                    .iter()
                    .find(|(_, node)| node.label() == Some("Apply"))
                    .unwrap()
                    .1
                    .is_disabled()
            );
            frame(app, &context, key(egui::Key::Enter));
            assert!(!app.read(|e| e.interaction_blocked()));
            app.update(|e| e.set_test_pick_region(Some(region)));
            if enter {
                frame(app, &context, key(egui::Key::Enter));
            } else {
                click(app, &context, "Apply");
            }
            app.read(|e| {
                assert!(e.interaction_blocked() && e.document.flat_correction.is_some());
                assert!(!e.has_hosted_tool() && e.document.flat_edit().is_none());
                assert_eq!(e.document.accepted().project, before);
            });
            let busy = frame(app, &context, vec![])
                .platform_output
                .accesskit_update
                .unwrap()
                .nodes;
            assert!(
                !busy
                    .iter()
                    .any(|(_, node)| node.role() == egui::accesskit::Role::Button
                        && matches!(node.label(), Some("Cancel" | "Apply"))),
                "accepted work has no remaining tool actions"
            );
            frame(app, &context, key(egui::Key::Escape));
            assert!(app.read(|e| e.document.flat_edit().is_none()
                && e.interaction_blocked()
                && e.document.flat_correction.is_some()));
            // The document operation completes without another UI frame.
            wait(app);
            app.read(|e| {
                assert!(e.correction().prepared().is_some(), "{}", e.status);
                assert!(e.document.flat_edit().is_none());
                assert_eq!(e.document.visit.current_source, selected);
                assert_eq!(e.document.visit.viewport, viewport);
                assert_eq!(e.document.source, source);
                assert_eq!(
                    e.document
                        .accepted()
                        .project
                        .source_ids()
                        .collect::<Vec<_>>(),
                    before.source_ids().collect::<Vec<_>>()
                );
                assert_eq!(e.document.accepted().project.dmin(), before.dmin());
                assert_eq!(
                    e.document.visit.source.ready.as_ref().unwrap().key.path(),
                    path("illuminated-patches.dng")
                );
                assert!(
                    e.history_label(crate::editor::history::Direction::Undo)
                        .is_some()
                );
            });
            let accepted = app.read(|e| e.document.accepted().project.clone());
            begin(app, "bare-light.dng");
            wait(app);
            if enter {
                frame(app, &context, key(egui::Key::Escape));
            } else {
                click(app, &context, "Cancel");
            }
            app.read(|e| {
                assert!(e.document.flat_edit().is_none() && !e.interaction_blocked());
                assert_eq!(e.document.accepted().project, accepted);
                assert_eq!(e.document.visit.current_source, selected);
                assert_eq!(e.document.visit.viewport, viewport);
                assert_eq!(e.document.source, source);
            });
        });
    }
}

#[test]
fn unpolled_preparation_can_be_retired_and_closed_execution_rejects_new_work() {
    for accept in [false, true] {
        with_application(editor(), |app| {
            let before = app.read(|e| e.document.accepted().project.clone());
            if accept {
                begin(app, "bare-light.dng");
                wait(app);
            }
            if accept {
                apply(app);
            } else {
                begin(app, "bare-light.dng");
            }
            if accept {
                assert!(
                    app.read(|e| e.document.flat_edit().is_none()
                        && e.document.flat_correction.is_some())
                );
                app.update(Editor::new_project);
            } else {
                assert!(app.read(|e| e.document.flat_edit().unwrap().borrow().task.is_some()));
                app.update(Editor::finish_flat_edit);
            }
            wait(app);
            app.read(|e| {
                assert!(e.document.flat_edit().is_none() && !e.interaction_blocked());
                assert_eq!(e.document.accepted().project, before);
            });
            if accept {
                begin(app, "bare-light.dng");
                wait(app);
            }
            let status = app.read(|e| e.status.get());
            app.close_execution();
            if accept {
                apply(app);
            } else {
                begin(app, "bare-light.dng");
            }
            app.read(|e| {
                assert!(e.document.flat_edit().is_none() && !e.interaction_blocked());
                assert_eq!(e.document.accepted().project, before);
                assert!(!e.editing() && e.document.flat_correction.is_none());
                assert!(
                    !e.dialogs.is_open(),
                    "shutdown must not create an error notification"
                );
                assert_eq!(e.status.get(), status);
            });
        });
    }
}
