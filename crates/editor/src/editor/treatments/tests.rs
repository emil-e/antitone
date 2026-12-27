use super::*;
use crate::{
    application::test_support::with_application,
    colour_treatments::Lut3D,
    editor::{FailureCase, document::Document, source_loading, tests::fixture},
    photographic::parameters::ProcessingParameters,
    rendering::preview::PhotographRequest,
};
use std::{sync::Mutex, time::Duration};

pub(super) fn asset(value: f32) -> Arc<LutAsset> {
    Arc::new(LutAsset::new(
        format!("Constant {value}"),
        Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], vec![[value; 3]; 8]).unwrap()),
    ))
}

pub(super) fn editor() -> (Editor, source_loading::SourceLoader) {
    editor_with_limits(Default::default())
}

pub(super) fn editor_with_limits(limits: wgpu::Limits) -> (Editor, source_loading::SourceLoader) {
    let mut e = fixture();
    e.document = Document::default().into();
    e.set_dmin(None);
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(
            &adapter,
            &wgpu::DeviceDescriptor {
                required_limits: limits,
                ..Default::default()
            },
        )
        .await
        .unwrap()
    });
    let scheduler = source_loading::SourceLoader::new();
    let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
    e.set_source_backend(Some(scheduler.provider(None)), None);
    e.gpu = Some(crate::editor::GpuHandles {
        evaluation: renderers.evaluation().clone(),
        queue: queue.clone(),
    });
    e.initialize_viewer(renderers.renderer(&queue));
    (e, scheduler)
}

fn assert_loaded_assets(editor: &Editor, expected: &[Arc<LutAsset>]) {
    assert_eq!(editor.loaded_luts().len(), expected.len());
    for asset in expected {
        assert!(editor.loaded_luts().contains(asset));
    }
}

#[test]
fn captured_choice_accepts_without_paint_and_records_only_accepted_content() {
    let (e, scheduler) = editor();
    let selected = asset(0.4);
    with_application(e, |app| {
        let mut expected = app.read(|e| e.document.accepted().project.clone());
        app.enter(|e, access| {
            e.select_treatment(Source::Loaded(selected.clone()), access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.rendering.pending_lut().is_none()
        });
        expected.rendering.lut = Some(selected.clone());
        app.read(|e| {
            assert_eq!(e.document.accepted().project, expected);
            assert_eq!(e.loaded_luts(), vec![selected]);
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("LUT")
            );
            assert!(!e.interaction_blocked() && e.activities.view().is_none());
        });
    });
    scheduler.close();
}

#[test]
fn awaited_choices_keep_a_unique_session_list_and_one_undoable_accepted_selection() {
    use crate::editor::history::Direction::{Redo, Undo};

    let (e, scheduler) = editor();
    let first = asset(0.2);
    let second = asset(0.7);
    let renamed = Arc::new(LutAsset::new("Renamed first".into(), first.lut().clone()));
    with_application(e, |app| {
        for chosen in [&first, &second, &renamed] {
            app.enter(|e, cx| e.select_treatment(Source::Loaded(chosen.clone()), cx));
            app.run_until(Duration::from_secs(15), |e| {
                e.document.rendering.pending_lut().is_none()
            });
            app.read(|e| {
                assert_eq!(
                    e.document.accepted().project.rendering.lut.as_ref(),
                    Some(chosen)
                )
            });
        }
        let list = vec![renamed.clone(), second.clone()];
        app.read(|e| assert_loaded_assets(e, &list));
        app.update(Editor::clear_lut);
        app.read(|e| {
            assert!(e.document.accepted().project.rendering.lut.is_none());
            assert_loaded_assets(e, &list);
        });
        app.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project.rendering.lut,
                Some(renamed.clone())
            );
            assert_loaded_assets(e, &list);
        });
        for (direction, accepted) in [
            (Undo, second.clone()),
            (Undo, first),
            (Redo, second),
            (Redo, renamed),
        ] {
            app.enter(|e, cx| e.restore_history(direction, cx));
            app.read(|e| {
                assert_eq!(e.document.accepted().project.rendering.lut, Some(accepted));
                assert_loaded_assets(e, &list);
            });
        }
    });
    scheduler.close();
}

#[test]
fn cancelling_a_prepared_value_retires_its_continuation_instead_of_accepting_it() {
    for cancelled in [false, true] {
        let (mut e, scheduler) = editor();
        let accepted = asset(0.2);
        let selected = asset(0.7);
        e.document.fixture().project.rendering.lut = Some(accepted.clone());
        e.document
            .rendering
            .session
            .library
            .remember(accepted.clone());
        let before = e.document.accepted().project.clone();
        let (prepared, ready) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let (finished, done) = std::sync::mpsc::channel();
        let resume = Mutex::new(resume);
        e.document.rendering.prepared = Some(Arc::new(move |valid, stop| {
            prepared.send((valid, stop)).unwrap();
            resume
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(15))
                .unwrap();
            finished.send(()).unwrap();
        }));
        with_application(e, |app| {
            let activity = app.enter(|e, cx| {
                e.select_treatment(Source::Loaded(selected.clone()), cx);
                e.document.rendering.pending_lut().unwrap().activity.clone()
            });
            app.pump();
            let (valid, stop) = ready.recv_timeout(Duration::from_secs(15)).unwrap();
            assert!(valid && !stop.is_cancelled());
            if cancelled {
                app.update(|_| activity.request_cancel());
                app.pump();
            }
            app.read(|e| {
                assert_eq!(e.document.rendering.pending_lut().is_none(), cancelled);
                assert!(!e.interaction_blocked());
                assert!(!e.workspace_input.is_blocked());
                assert_eq!(e.document.accepted().project, before);
            });
            if cancelled {
                app.pump();
                assert!(stop.is_cancelled());
            }
            release.send(()).unwrap();
            done.recv_timeout(Duration::from_secs(15)).unwrap();
            app.run_until(Duration::from_secs(15), |e| {
                e.document.rendering.pending_lut().is_none()
            });
            app.read(|e| {
                assert!(!e.interaction_blocked() && e.activities.view().is_none());
                if cancelled {
                    assert_eq!(e.document.accepted().project, before);
                    assert_eq!(e.loaded_luts(), vec![accepted]);
                    assert!(
                        e.history_label(crate::editor::history::Direction::Undo)
                            .is_none()
                    );
                } else {
                    assert_eq!(
                        e.document.accepted().project.rendering.lut,
                        Some(selected.clone())
                    );
                    assert_loaded_assets(e, &[accepted, selected]);
                    assert_eq!(
                        e.history_label(crate::editor::history::Direction::Undo),
                        Some("LUT")
                    );
                }
            });
        });
        scheduler.close();
    }
}

#[test]
fn device_preflight_rejects_an_unsupported_asset_without_remembering_or_recording_it() {
    let (mut e, scheduler) = editor_with_limits(wgpu::Limits {
        max_storage_buffer_binding_size: 1024,
        ..Default::default()
    });
    assert_eq!(
        e.gpu
            .as_ref()
            .unwrap()
            .evaluation
            .device()
            .limits()
            .max_storage_buffer_binding_size,
        1024
    );
    let accepted = asset(0.2);
    e.document.fixture().project.rendering.lut = Some(accepted.clone());
    e.document
        .rendering
        .session
        .library
        .remember(accepted.clone());
    let before = e.document.accepted().project.clone();
    let unsupported = Arc::new(LutAsset::new(
        "Too large for this device".into(),
        Arc::new(
            crate::colour_treatments::Lut3D::new(5, [0.; 3], [1.; 3], vec![[0.5; 3]; 125]).unwrap(),
        ),
    ));
    with_application(e, |app| {
        app.enter(|e, cx| e.select_treatment(Source::Loaded(unsupported), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.rendering.pending_lut().is_none()
        });
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert_eq!(e.loaded_luts(), vec![accepted.clone()]);
            assert!(
                e.history_label(crate::editor::history::Direction::Undo)
                    .is_none()
            );
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::Treatment.title()
            );
        });
        app.update(|e| e.dialogs.answer_for_test("OK"));
        let supported = asset(0.7);
        app.enter(|e, cx| e.select_treatment(Source::Loaded(supported.clone()), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.rendering.pending_lut().is_none()
        });
        app.read(|e| {
            assert_eq!(e.document.accepted().project.rendering.lut, Some(supported));
            assert!(!e.dialogs.is_open());
        });
    });
    scheduler.close();
}

#[test]
fn import_and_loaded_reselection_need_no_original_file_and_failures_preserve_the_accepted_asset() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("look.cube");
    std::fs::write(
        &path,
        "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
    )
    .unwrap();
    let (e, scheduler) = editor();
    with_application(e, |app| {
        app.enter(|e, access| {
            e.select_treatment(Source::Imported(path.clone()), access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.rendering.pending_lut().is_none()
        });
        let accepted = app.read(|e| {
            e.document
                .accepted()
                .project
                .rendering
                .lut
                .clone()
                .expect("valid imported LUT")
        });
        let before = app.read(|e| e.document.accepted().project.clone());
        std::fs::write(&path, "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").unwrap();
        app.enter(|e, access| {
            e.select_treatment(Source::Imported(path.clone()), access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.rendering.pending_lut().is_none()
        });
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert_eq!(e.loaded_luts(), vec![accepted.clone()]);
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::Treatment.title()
            );
        });
        std::fs::remove_file(&path).unwrap();
        app.update(|e| e.dialogs.answer_for_test("OK"));
        app.enter(|e, access| {
            e.select_treatment(Source::Imported(path.clone()), access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.rendering.pending_lut().is_none()
        });
        app.read(|e| {
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::Treatment.title()
            );
            assert!(Arc::ptr_eq(
                e.document
                    .accepted()
                    .project
                    .rendering
                    .lut
                    .as_ref()
                    .unwrap(),
                &accepted
            ));
        });
        app.update(|e| e.dialogs.answer_for_test("OK"));
        app.enter(|e, access| {
            e.clear_lut();
            e.select_treatment(Source::Loaded(accepted.clone()), access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.rendering.pending_lut().is_none()
        });
        app.read(|e| {
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .rendering
                    .lut
                    .as_ref()
                    .unwrap(),
                &accepted
            );
            assert_eq!(e.loaded_luts().len(), 1);
            assert!(!e.dialogs.is_open());
        });
    });
    scheduler.close();
}

#[test]
fn choosing_a_lut_does_not_acquire_an_edit_until_the_asset_is_ready() {
    let (e, scheduler) = editor();
    with_application(e, |app| {
        let control = app.read(Editor::preview_exposure);
        let chosen = asset(0.7);
        let call = app.update(testing::Gate::install);
        app.enter(|editor, cx| editor.select_treatment(Source::Loaded(chosen.clone()), cx));
        let work = call.next(app);
        app.read(|editor| editor.commit_project(control).unwrap());
        let mut expected = app.read(|editor| editor.document.accepted().project.clone());
        expected.rendering.lut = Some(chosen);
        work.finish();
        app.run_until(Duration::from_secs(5), |editor| {
            editor.document.rendering.pending_lut().is_none()
        });
        app.read(|editor| {
            assert!(editor.activities.view().is_none());
            assert_eq!(editor.document.accepted().project, expected);
            assert!(!editor.dialogs.is_open());
        });
    });
    scheduler.close();
}

#[test]
fn user_cancel_retires_queued_work_without_changing_the_accepted_look() {
    let (mut e, scheduler) = editor();
    e.document.fixture().project.rendering.lut = Some(asset(0.2));
    let before = e.document.accepted().project.clone();
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        let activity = app.enter(|e, cx| {
            e.select_treatment(Source::Loaded(asset(0.7)), cx);
            e.document.rendering.pending_lut().unwrap().activity.clone()
        });
        app.pump();
        app.update(|_| activity.request_cancel());
        app.pump();
        app.read(|e| {
            assert!(
                !e.interaction_blocked()
                    && e.document.rendering.pending_lut().is_none()
                    && e.activities.view().is_none()
            );
            assert_eq!(e.document.accepted().project, before);
            assert!(e.loaded_luts().is_empty());
        });
        drop(hold);
        app.pump();
        app.read(|e| assert_eq!(e.document.accepted().project, before));
    });
    scheduler.close();
}

#[test]
fn superseded_look_drops_queued_input_but_the_current_operation_survives_photo_retirement() {
    let (e, scheduler) = editor();
    let hold = crate::background::testing::pause();
    let old = asset(0.3);
    let weak = Arc::downgrade(&old);
    let chosen = asset(0.7);
    with_application(e, |app| {
        app.enter(|e, access| e.select_treatment(Source::Loaded(old), access));
        app.pump();
        app.enter(|e, access| {
            e.select_treatment(Source::Loaded(chosen.clone()), access);

            e.replace_photo_scope(e.document.selected_id());
        });
        app.pump();
        assert!(weak.upgrade().is_none());
        app.read(|e| {
            assert!(!e.interaction_blocked() && e.document.rendering.pending_lut().is_some())
        });
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.rendering.pending_lut().is_none()
        });
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project.rendering.lut,
                Some(chosen.clone())
            );
            assert_eq!(e.loaded_luts(), vec![chosen]);
            assert!(!e.dialogs.is_open());
        });
    });
    scheduler.close();
}

#[test]
fn document_transition_retires_look_but_keeps_session_comparison_assets() {
    let (mut e, scheduler) = editor();
    let previous = asset(0.2);
    e.document.fixture().project.rendering.lut = Some(previous.clone());
    e.document
        .rendering
        .session
        .library
        .remember(previous.clone());
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        app.enter(|e, access| e.select_treatment(Source::Loaded(asset(0.9)), access));
        app.pump();
        app.enter(|e, _| {
            e.new_project();
        });
        app.read(|e| {
            assert!(!e.interaction_blocked());
            assert!(e.document.accepted().project.rendering.lut.is_none());
        });
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert!(e.document.accepted().project.rendering.lut.is_none());
            assert_eq!(e.loaded_luts(), vec![previous]);
        });
    });
    scheduler.close();
}

#[test]
fn owner_and_application_retirement_release_unpolled_and_queued_inputs() {
    for application in [false, true] {
        for polled in [false, true] {
            let (e, scheduler) = editor();
            let hold = crate::background::testing::pause();
            let selected = asset(0.8);
            let weak = Arc::downgrade(&selected);
            with_application(e, |app| {
                app.enter(|e, cx| e.select_treatment(Source::Loaded(selected), cx));
                if polled {
                    app.pump();
                }
                if application {
                    app.close_execution();
                } else {
                    app.update(|e| e.document = Document::default().into());
                    app.pump();
                }
                assert!(weak.upgrade().is_none());
                app.read(|e| assert!(e.document.accepted().project.rendering.lut.is_none()));
                drop(hold);
            });
            scheduler.close();
        }
    }
}

#[test]
fn unavailable_look_service_restores_idle_feedback_without_changing_the_project() {
    let e = fixture();
    let before = e.document.accepted().project.clone();
    with_application(e, |app| {
        app.enter(|e, access| {
            e.select_treatment(Source::Loaded(asset(0.4)), access);
            assert!(!e.interaction_blocked() && e.document.rendering.pending_lut().is_some());
        });
        app.run_until(Duration::from_secs(5), |e| {
            e.document.rendering.pending_lut().is_none()
        });
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(!e.interaction_blocked() && e.activities.view().is_none());
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::Treatment.title()
            );
        });
    });
}

#[test]
fn opening_retains_an_imported_lut_that_exceeds_device_limits() {
    let (e, scheduler) = editor_with_limits(wgpu::Limits {
        max_storage_buffer_binding_size: 1024,
        ..Default::default()
    });
    let device = e.gpu.as_ref().unwrap().evaluation.device().clone();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("candidate.antitone");
    let make = |size| {
        Arc::new(LutAsset::new(
            "Device admission".into(),
            Arc::new(
                Lut3D::new(
                    size,
                    [0.; 3],
                    [1.; 3],
                    vec![[0.4; 3]; (size as usize).pow(3)],
                )
                .unwrap(),
            ),
        ))
    };
    crate::photographic::stages::look::Lut::new(&device, make(3).lut()).unwrap();
    let mut project = crate::project::Project::default();
    project.rendering.lut = Some(make(5));
    project.save(&path, crate::project::Save::New).unwrap();
    with_application(e, |app| {
        app.enter(|e, cx| e.open_project(path.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert_eq!(e.document.accepted().project, project);
            assert_eq!(e.document.accepted().path.as_ref(), Some(&path));
            assert!(!e.document.accepted().dirty());
            let document = e.document.accepted();
            let lut = document.project.rendering.lut.as_ref().unwrap();
            assert!(crate::photographic::stages::look::Lut::new(&device, lut.lut()).is_err());
        });
    });
    scheduler.close();
}

#[test]
fn open_keeps_catalogue_intent_and_only_warns_for_unavailable_records_before_rendering() {
    use crate::colour_treatments::reproduction::{Reproduction, Selection};

    let directory = tempfile::tempdir().unwrap();
    let mut project = crate::project::Project::default();
    let imported = asset(0.35);
    project.rendering.lut = Some(imported.clone());
    let paper = crate::colour_treatments::monochrome::Paper::default();
    let supported = Selection::BlackAndWhitePrint(paper.into()).record();
    let unknown = Reproduction::ColourPrint {
        negative: None,
        paper: "retired_paper".into(),
    };
    for (record, available) in [(unknown, false), (supported, true)] {
        project.rendering.reproduction = Some(record.clone());
        let path = directory.path().join(format!("{available}.antitone"));
        project.save(&path, crate::project::Save::New).unwrap();
        with_application(fixture(), |app| {
            app.enter(|e, cx| e.open_project(path, cx));
            app.run_until(Duration::from_secs(30), |e| !e.document.files.opening());
            app.read(|e| {
                assert_eq!(e.document.accepted().project, project);
                assert!(!e.document.accepted().dirty());
                let captured = e.document.accepted().project.rendering.treatments();
                assert_eq!(captured.lut.as_ref(), Some(&imported));
                assert_eq!(captured.reproduction.as_ref(), Some(&record));
                if available {
                    assert!(e.project_display_issue().is_none());
                    assert!(!e.dialogs.is_open());
                } else {
                    let issue = e.project_display_issue().unwrap();
                    assert!(issue.cause().to_string().contains("catalogue"));
                    assert_eq!(
                        e.dialogs.message().unwrap().title,
                        "Reproduction unavailable"
                    );
                }
                assert!(
                    e.history_label(crate::editor::history::Direction::Undo)
                        .is_none()
                );
            });
        });
    }
}

#[test]
fn completing_preparation_preserves_a_notice_reported_while_it_was_running() {
    let (mut editor, scheduler) = editor();
    let selected = asset(0.7);

    let before = editor.document.accepted().project.clone();

    let (prepared, ready) = std::sync::mpsc::channel();
    let (release, resume) = std::sync::mpsc::channel();
    let resume = Mutex::new(resume);
    editor.document.rendering.prepared = Some(Arc::new(move |valid, _stop| {
        prepared.send(valid).unwrap();
        resume
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(15))
            .unwrap();
    }));
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.select_treatment(Source::Loaded(selected.clone()), cx));
        app.pump();
        assert!(ready.recv_timeout(Duration::from_secs(15)).unwrap());
        app.update(|editor| {
            editor.treatment_failed("previous preparation error".into());
        });
        let message = app.read(|editor| editor.dialogs.message().unwrap());
        app.read(|editor| {
            assert!(editor.document.rendering.pending_lut().is_some());
            assert_eq!(editor.dialogs.message().unwrap().details, message.details);
            assert_eq!(editor.document.accepted().project, before);
        });
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.rendering.pending_lut().is_none()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.rendering.lut,
                Some(selected.clone())
            );
            assert!(editor.dialogs.is_open());
            assert_eq!(editor.dialogs.message().unwrap().details, message.details);
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                Some("LUT")
            );
        });
        app.update(|editor| editor.dialogs.answer_for_test("OK"));
        app.read(|editor| {
            assert!(!editor.dialogs.is_open());
            assert_eq!(
                editor.document.accepted().project.rendering.lut,
                Some(selected.clone())
            );
        });
    });
    scheduler.close();
}

#[test]
fn loaded_assets_reuse_samples_without_reimport() {
    let cancel = AtomicBool::new(false);
    let selected = asset(0.7);
    let loaded = prepare_asset(
        Source::Loaded(selected.clone()),
        &cancel,
        &wgpu::Limits::default(),
    )
    .unwrap()
    .unwrap();
    assert!(Arc::ptr_eq(loaded.lut(), selected.lut()));
    assert_eq!(loaded, selected);
}

fn identity_asset() -> Arc<LutAsset> {
    let mut nodes = Vec::new();
    for b in 0..2 {
        for g in 0..2 {
            for r in 0..2 {
                nodes.push([r as f32, g as f32, b as f32]);
            }
        }
    }
    Arc::new(LutAsset::new(
        "Embedded test look".into(),
        Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], nodes).unwrap()),
    ))
}

#[test]
fn loaded_menu_names_are_unique_without_relabelling_the_accepted_assets() {
    let first = identity_asset();
    let mut nodes = first.lut().nodes().to_vec();
    nodes[0][0] += 0.01;
    let second = Arc::new(LutAsset::new(
        first.name().into(),
        Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], nodes).unwrap()),
    ));
    assert_eq!(
        loaded_lut_labels(&[first.clone(), second.clone()]),
        ["Embedded test look", "Embedded test look (2)"]
    );
    assert_eq!(first.name(), "Embedded test look");
    assert_eq!(second.name(), "Embedded test look");
    let reserved = Arc::new(LutAsset::new("None".into(), first.lut().clone()));
    let collision = Arc::new(LutAsset::new("None (2)".into(), second.lut().clone()));
    assert_eq!(
        loaded_lut_labels(&[reserved.clone(), collision, reserved]),
        ["None (2)", "None (2) (2)", "None (3)"]
    );
    let blank = Arc::new(LutAsset::new(" ".into(), first.lut().clone()));
    let named = Arc::new(LutAsset::new("Unnamed LUT".into(), second.lut().clone()));
    assert_eq!(
        loaded_lut_labels(&[blank.clone(), named]),
        ["Unnamed LUT", "Unnamed LUT (2)"]
    );
    assert_eq!(blank.name(), " ");
}

#[test]
fn positive_input_adopts_look_but_source_inspection_cannot() {
    let (mut editor, _, _) = pollster::block_on(crate::editor::processing::tests::fixture());
    let capture = |editor: &Editor| editor.document.photograph().unwrap();
    let unlooked = capture(&editor);
    let look = identity_asset();
    editor.document.fixture().project.rendering.lut = Some(look.clone());
    let looked = capture(&editor);
    assert_eq!(looked.treatments.lut.as_ref(), Some(&look));
    assert_eq!(unlooked.neutral, looked.neutral);
    assert_eq!(unlooked.baseline, looked.baseline);
    assert_eq!(unlooked.grade, looked.grade);

    let inspection = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
    assert!(inspection.is_inspection());
    assert!(inspection.recipe().is_none());
}
