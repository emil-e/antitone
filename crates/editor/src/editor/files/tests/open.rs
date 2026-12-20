use super::*;
use crate::{
    editor::{
        export::{Draft, Kind, Outcome},
        source::provider_fixture::ProviderFixture,
        source_loading,
    },
    project::Save,
};
use std::{path::Path, sync::Arc};

fn path(name: &str) -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw")
        .join(name)
}

fn editor(loader: source_loading::SourceLoader, limits: wgpu::Limits) -> Editor {
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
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
    let mut editor = Editor::new(&device, &queue);
    editor.source_backend = Some(loader.provider(None));
    editor.source_loader = Some(loader);
    editor
}

fn saved(directory: &Path) -> Document {
    let mut document = Document::default();
    let paths: Vec<_> = ["first.dng", "second.dng"]
        .into_iter()
        .map(|name| {
            let destination = directory.join(name);
            std::fs::copy(path("patches.dng"), &destination).unwrap();
            destination
        })
        .collect();
    document.import(&paths).unwrap();
    document.project.input.film_baseline_mut().unwrap().exposure = 0.375;
    document.project.set_dmin(Some([0.7; 3]));
    document.project.sources.reverse();
    document
        .save(&directory.join("grade.antitone"), Save::New)
        .unwrap()
}

#[test]
fn cancelled_open_rejects_another_open_in_the_same_frame_but_allows_a_retry() {
    with_application(Editor::state(), |app| {
        let context = egui::Context::default();
        context
            .run_ui(Default::default(), |_| {
                app.enter(|editor, cx| {
                    editor.picker_results.project = Some(Box::new(|| None));
                    editor.file_action(FileAction::Open, &context, cx);
                    assert!(editor.picker_results.project.is_none());
                    assert!(editor.file_command_available());

                    // Try both a second picker and a recent project without a picker.
                    editor.picker_results.project = Some(Box::new(|| None));
                    editor.file_action(FileAction::Open, &context, cx);
                    editor.request_open_project(Some("recent.antitone".into()), &context, cx);
                    assert!(editor.picker_results.project.is_some());
                    assert!(!editor.document.files.pending());
                });
            })
            .drop_without_applying_deltas();
        context
            .run_ui(Default::default(), |_| {
                app.enter(|editor, cx| {
                    editor.file_action(FileAction::Open, &context, cx);
                    assert!(editor.picker_results.project.is_none());
                });
            })
            .drop_without_applying_deltas();
    });
}

#[test]
fn all_missing_photos_open_with_intact_metadata_and_a_clean_history() {
    let directory = tempfile::tempdir().unwrap();
    let saved = saved(directory.path());
    for source in &saved.project.sources {
        std::fs::remove_file(&source.path).unwrap();
    }
    let loader = source_loading::SourceLoader::new();
    let mut editor = editor(loader.clone(), Default::default());
    let before = editor.history_snapshot();
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 1.;
    editor.record_edit(before, "Old exposure", None);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.open_project(saved.path.clone().unwrap(), cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.files.opening() && !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, saved.project);
            assert_eq!(editor.document.accepted().path, saved.path);
            assert_eq!(
                editor.document.visit.current_source,
                saved.project.source_ids().next()
            );
            assert!(!editor.document.dirty());
            assert!(editor.history_label(history::Direction::Undo).is_none());
            assert!(editor.history_label(history::Direction::Redo).is_none());
            assert!(editor.document.visit.source.ready.is_none());
            assert!(!editor.interaction_blocked());
            let copy = directory.path().join("grade-copy.antitone");
            editor.document.accepted().save(&copy, Save::New).unwrap();
            assert_eq!(crate::project::Project::load(&copy).unwrap(), saved.project);
        });
    });
    loader.close();
}

#[test]
fn reopened_edits_bind_to_the_current_decoder_rectangle() {
    let directory = tempfile::tempdir().unwrap();
    let mut saved = saved(directory.path());
    let id = saved.project.sources[0].id;
    let original_area = saved.fixture_area(id);
    let crop = crate::crop::Crop::from_region([24, 24, 32, 24].into());
    let source = saved.project.source_mut(id).unwrap();
    source.crop = Some(crop);
    source.orientation.get_or_insert_default().turn_clockwise();
    let orientation = source.orientation.unwrap();
    let saved = saved
        .save(saved.path.as_ref().unwrap(), Save::Replace)
        .unwrap();
    std::fs::copy(path("bare-light.dng"), saved.source_path(id).unwrap()).unwrap();

    let loader = source_loading::SourceLoader::new();
    with_application(editor(loader.clone(), Default::default()), |app| {
        app.enter(|editor, cx| editor.open_project(saved.path.clone().unwrap(), cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.files.opening() && !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            let ready = editor
                .document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap_or_else(|| panic!("{}", editor.status));
            let active = ready.key.development().layout.active_area;
            assert_ne!(active, original_area);
            let composition = editor
                .document
                .accepted()
                .image_recipe(id)
                .unwrap()
                .composition;
            assert_eq!(composition.area(), active.into());
            assert_eq!(composition.crop(), crop);
            assert_eq!(composition.size(), [24, 32]);
            assert_eq!(editor.photo_orientation(), orientation);
            assert_eq!(editor.document.accepted().project, saved.project);
            assert!(!editor.document.dirty());
        });
    });
    loader.close();
}

#[test]
fn unreadable_malformed_and_unsupported_projects_preserve_the_current_document_and_view() {
    let directory = tempfile::tempdir().unwrap();
    let malformed = directory.path().join("malformed.antitone");
    std::fs::write(&malformed, b"{").unwrap();
    let unsupported = directory.path().join("unsupported.antitone");
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let before = editor.history_snapshot();
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 0.625;
    editor.record_edit(before, "Old exposure", None);
    editor.document.visit.viewport.zoom = Some(1.375);
    let mut invalid = serde_json::to_value(&editor.document.accepted().project).unwrap();
    invalid["schema"] = serde_json::json!(u32::MAX);
    std::fs::write(&unsupported, serde_json::to_vec(&invalid).unwrap()).unwrap();
    let invalid_baseline = directory.path().join("invalid-baseline.antitone");
    invalid["schema"] = crate::project::SCHEMA_VERSION.into();
    invalid["sources"][0]["starting_ev"] = "not a number".into();
    std::fs::write(&invalid_baseline, serde_json::to_vec(&invalid).unwrap()).unwrap();
    let accepted = editor.document.accepted().project.clone();
    let visit = editor.visit_lifetime();
    let native = editor
        .document
        .visit
        .source
        .ready
        .as_ref()
        .unwrap()
        .developed
        .clone();
    with_application(editor, |app| {
        for path in [
            directory.path().join("absent.antitone"),
            malformed,
            unsupported,
            invalid_baseline,
        ] {
            app.enter(|editor, cx| editor.open_project(path.clone(), cx));
            app.run_until(Duration::from_secs(10), |editor| {
                !editor.document.files.opening()
            });
            app.update(|editor| {
                let message = editor
                    .dialogs
                    .message()
                    .expect("Open failed without a notice");
                assert!(message.details.contains(&path.display().to_string()));
                assert!(!editor.document_command_available());
                editor.dialogs.answer_for_test("OK");
                assert_eq!(editor.document.accepted().project, accepted);
                assert!(visit.upgrade().is_some());
                assert_eq!(editor.document.visit.viewport.zoom, Some(1.375));
                assert!(Arc::ptr_eq(
                    &editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .unwrap()
                        .developed,
                    &native
                ));
                assert_eq!(
                    editor.history_label(history::Direction::Undo),
                    Some("Old exposure")
                );
                assert!(editor.document.dirty());
                assert!(editor.document_command_available());
            });
        }
    });
}

#[test]
fn startup_and_menu_open_accept_before_raw_work_and_retire_it_on_new() {
    for startup in [false, true] {
        for retire in [false, true] {
            let directory = tempfile::tempdir().unwrap();
            let saved = saved(directory.path());
            let loader = source_loading::SourceLoader::new();
            let mut workspace = editor(loader, Default::default());
            let selected = saved.source_path(saved.project.sources[0].id).unwrap();
            let (provider, held) = ProviderFixture::holding(
                workspace.source_backend.clone().unwrap(),
                move |key, priority| {
                    key.path() == selected && priority == source_loading::Priority::Foreground
                },
            );
            workspace.source_backend = Some(provider);
            with_application(workspace, |app| {
                app.enter(|editor, cx| {
                    let path = saved.path.clone().unwrap();
                    if startup {
                        editor.open_initial(path, cx);
                    } else {
                        editor.guard_transition(Transition::Open(path), cx);
                    }
                });
                let request = held.wait_in(app, Duration::from_secs(15));
                held.allow_future();
                let visit = app.read(|editor| {
                    assert_eq!(editor.document.accepted().project, saved.project);
                    assert!(!editor.document.dirty() && !editor.document.files.opening());
                    assert!(editor.document.visit.source.pending());
                    assert!(editor.document.visit.source.ready.is_none());
                    assert!(!editor.interaction_blocked());
                    editor.visit_lifetime()
                });
                let accepted = app.update(|editor| {
                    if retire {
                        editor.new_project();
                    } else {
                        let mut edit = editor.edit_project("Exposure while loading").unwrap();
                        edit.update(|project| {
                            project.input.film_baseline_mut().unwrap().exposure = 0.625
                        })
                        .unwrap();
                        editor.commit_project(edit).unwrap();
                    }
                    editor.document.accepted().project.clone()
                });
                if retire {
                    app.run_until(Duration::from_secs(15), |_| request.is_retired());
                    assert!(!request.resume());
                } else {
                    assert!(request.resume());
                }
                app.run_until(Duration::from_secs(15), |editor| {
                    !editor.document.visit.source.pending()
                });
                app.read(|editor| {
                    assert_eq!(editor.document.accepted().project, accepted);
                    if retire {
                        assert!(visit.upgrade().is_none());
                        assert!(editor.document.visit.source.ready.is_none());
                        assert!(editor.document.accepted().project.sources.is_empty());
                    } else {
                        assert!(visit.upgrade().is_some());
                        assert!(
                            editor.document.visit.source.ready.is_some(),
                            "{}",
                            editor.status
                        );
                        assert_eq!(
                            editor
                                .document
                                .accepted()
                                .project
                                .input
                                .film_baseline()
                                .exposure,
                            0.625
                        );
                        assert_eq!(
                            editor.history_label(history::Direction::Undo),
                            Some("Exposure while loading")
                        );
                    }
                });
            });
        }
    }
}

#[test]
fn a_bad_first_photo_does_not_roll_back_open_or_prevent_loading_another_photo() {
    for failure in ["missing", "corrupt", "incompatible"] {
        let directory = tempfile::tempdir().unwrap();
        let mut saved = saved(directory.path());
        let first = saved.project.sources[0].id;
        let first_path = saved.source_path(first).unwrap();
        match failure {
            "missing" => std::fs::remove_file(first_path).unwrap(),
            "corrupt" => std::fs::write(first_path, b"not a RAW photograph").unwrap(),
            "incompatible" => {
                saved.project.source_mut(first).unwrap().crop =
                    Some(crate::crop::Crop::from_region([900, 900, 32, 32].into()));
                saved
                    .project
                    .save(saved.path.as_ref().unwrap(), Save::Replace)
                    .unwrap();
            }
            _ => unreachable!(),
        }
        let loader = source_loading::SourceLoader::new();
        with_application(editor(loader.clone(), Default::default()), |app| {
            app.enter(|editor, cx| editor.open_project(saved.path.clone().unwrap(), cx));
            app.run_until(Duration::from_secs(15), |editor| {
                !editor.document.files.opening() && !editor.document.visit.source.pending()
            });
            app.read(|editor| {
                assert_eq!(editor.document.accepted().project, saved.project);
                assert_eq!(editor.document.visit.current_source, Some(first));
                assert_eq!(
                    editor.document.visit.source.ready.is_some(),
                    failure == "incompatible"
                );
                assert!(editor.selected_area().is_none());
            });
            if failure == "incompatible" {
                app.enter(|editor, cx| {
                    editor.begin_crop();
                    editor.begin_find_dust(cx);
                    assert!(!editor.cropping() && !editor.finding_dust());
                });
            }
            let second = saved.project.sources[1].id;
            app.enter(|editor, cx| editor.browse_photo(second, cx));
            app.run_until(Duration::from_secs(15), |editor| {
                !editor.document.visit.source.pending()
            });
            app.read(|editor| {
                assert_eq!(editor.document.visit.current_source, Some(second));
                assert!(
                    editor.document.visit.source.ready.is_some(),
                    "{}",
                    editor.status
                );
                assert_eq!(editor.document.accepted().project, saved.project);
                assert!(!editor.document.dirty());
            });
        });
        loader.close();
    }
}

#[test]
fn undo_restores_an_incompatible_crop_without_losing_the_raw_or_panicking_on_paint() {
    let directory = tempfile::tempdir().unwrap();
    let mut saved = saved(directory.path());
    let first = saved.project.sources[0].id;
    let second = saved.project.sources[1].id;
    let incompatible = Some(crate::crop::Crop::from_region([900, 900, 32, 32].into()));
    saved.project.source_mut(first).unwrap().crop = incompatible;
    let project_path = saved.path.clone().unwrap();
    saved.save(&project_path, Save::Replace).unwrap();

    let loader = source_loading::SourceLoader::new();
    with_application(editor(loader.clone(), Default::default()), |app| {
        app.enter(|editor, cx| editor.open_project(project_path, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.files.opening() && !e.document.visit.source.pending()
        });
        app.update(|e| {
            assert_eq!(e.photo_crop(), incompatible);
            let mut edit = e.edit_project("Replace crop").unwrap();
            edit.update(|p| p.source_mut(first).unwrap().crop = None)
                .unwrap();
            e.commit_project(edit).unwrap();
        });
        for id in [second, first] {
            app.enter(|e, cx| e.browse_photo(id, cx));
            app.run_until(Duration::from_secs(15), |e| {
                !e.document.visit.source.pending()
            });
        }
        let raw = app.read(|e| {
            assert!(e.selected_area().is_some());
            e.document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .developed
                .clone()
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        let context = egui::Context::default();
        let text = ui_frame(app, &context, vec![]);
        assert!(
            text.iter()
                .any(|(label, _)| label.contains("crop is outside the active source area"))
        );
        app.read(|e| {
            assert_eq!(e.photo_crop(), incompatible);
            assert!(Arc::ptr_eq(
                &e.document.visit.source.ready.as_ref().unwrap().developed,
                &raw
            ));
            assert!(e.canvas_frame.layout.is_none());
            assert!(!e.document.dirty());
        });
    });
    loader.close();
}

#[test]
fn correction_resource_failure_keeps_the_enabled_map_visible_and_saveable() {
    let directory = tempfile::tempdir().unwrap();
    let mut saved = saved(directory.path());
    let reference = saved.project.sources[1].id;
    let record = saved.project.source(reference).unwrap().clone();
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            saved.fixture_area(record.id),
            [256, 256],
            vec![glam::DVec3::new(1.1, 0.9, 1.05); 256 * 256],
        )
        .unwrap(),
    );
    let settings = crate::flat_field::FlatFieldSettings::new(record.path.clone(), map);
    *saved.project.input.flat_field_mut().unwrap() = Some(settings.clone());
    saved.project.remove_from_filmstrip(reference).unwrap();
    saved = saved
        .save(saved.path.as_ref().unwrap(), Save::Replace)
        .unwrap();
    std::fs::remove_file(&record.path).unwrap();
    let loader = source_loading::SourceLoader::new();
    let editor = editor(
        loader.clone(),
        wgpu::Limits {
            // The active 240×176 RGBA source fits; the 256×256 RGB correction grid does not.
            max_storage_buffer_binding_size: 720_896,
            ..Default::default()
        },
    );
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.open_project(saved.path.clone().unwrap(), cx));
        let cx = app.access();
        app.run_until(Duration::from_secs(15), |editor| {
            if !editor.document.files.opening() {
                let _ = editor.correction();
                editor.document.correction.observe(&cx);
            }
            !editor.document.files.opening()
                && !editor.correction().pending()
                && !editor.document.visit.source.pending()
        });
        app.update(Editor::correction_feedback);
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, saved.project);
            assert_eq!(
                editor.document.accepted().project.input.flat_field(),
                Some(&settings)
            );
            assert!(editor.correction().prepared().is_none());
            assert!(
                editor.document.visit.source.ready.is_some(),
                "{}",
                editor.status
            );
            assert!(
                editor.document.source,
                "resource failure falls back to the existing source view"
            );
            assert!(
                editor
                    .correction()
                    .error()
                    .unwrap()
                    .contains("flat-field grid exceeds GPU limits")
            );
            assert!(!editor.document.dirty());
        });
        let (source, request, services, failure) = app.enter(|editor, _| {
            editor.status.set("An unrelated operation finished");
            let mut draft = Draft::new(OutputTarget::DisplayP3, directory.path().to_owned());
            draft.kind = Kind::Exr;
            (
                editor.capture_source_context().unwrap(),
                editor.capture_export(&draft).unwrap(),
                editor.output_services().unwrap(),
                editor.correction().error().unwrap().to_owned(),
            )
        });
        let source_error = pollster::block_on(source)
            .err()
            .expect("correction acquisition must fail");
        assert_eq!(source_error, failure);
        let summary = pollster::block_on(services.export_batch(
            request,
            crate::cancellation::Cancellation::default(),
            |_, _| {},
        ));
        assert_eq!((summary.exported(), summary.failed()), (0, 1));
        let Outcome::Failed { path, error } = &summary.outcomes[0] else {
            panic!("expected preparation failure")
        };
        assert_eq!(error, &failure);
        assert!(!path.exists());
        let context = egui::Context::default();
        let mut labels = Vec::new();
        for _ in 0..3 {
            labels = ui_frame(app, &context, vec![]);
        }
        assert!(
            labels
                .iter()
                .any(|(label, _)| label.contains("flat-field grid exceeds GPU limits"))
        );
        let destination = directory.path().join("still-corrected.antitone");
        app.enter(|editor, cx| editor.save_project(destination.clone(), Save::New, None, cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.files.pending() && !editor.document.write.pending()
        });
        let written = crate::project::Project::load(&destination).unwrap();
        assert_eq!(written.input.flat_field(), Some(&settings));
        assert_eq!(written.sources, saved.project.sources);
        app.read(|editor| assert!(!editor.document.dirty()));
    });
    loader.close();
}

#[test]
fn queued_open_cannot_replace_new_and_closed_execution_keeps_the_current_document() {
    let directory = tempfile::tempdir().unwrap();
    let saved = saved(directory.path());
    let hold = crate::background::testing::pause();
    with_application(Editor::state(), |app| {
        app.enter(|editor, cx| {
            editor.open_project(saved.path.clone().unwrap(), cx);
            assert!(editor.document.files.pending() && !editor.document.files.closing());
        });
        app.pump();
        app.update(Editor::new_project);
        drop(hold);
        pollster::block_on(crate::background::run(|_| {})).unwrap();
        app.pump();
        app.read(|editor| {
            assert_eq!(
                *editor.document.accepted().project,
                crate::project::Project::default()
            );
            assert!(editor.document.accepted().path.is_none());
            assert!(!editor.document.files.pending() && editor.activities.view().is_none());
        });
        app.close_execution();
        let accepted = app.read(|editor| editor.document.accepted().project.clone());
        app.enter(|editor, cx| editor.open_project(saved.path.clone().unwrap(), cx));
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(editor.status.get(), "Project ready");
            assert!(!editor.document.files.pending() && !editor.interaction_blocked());
            assert!(editor.activities.view().is_none());
        });
    });
}

#[test]
fn new_needs_neither_a_source_provider_nor_a_gpu_and_retires_unfinished_edits() {
    let mut editor = Editor::state();
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 1.;
    let mut edit = editor.edit_project("Retired exposure").unwrap();
    edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 2.)
        .unwrap();
    editor.new_project();
    assert!(editor.source_backend.is_none());
    assert!(editor.document.visit.preview.working.device().is_none());
    assert_eq!(
        *editor.document.accepted().project,
        crate::project::Project::default()
    );
    assert!(!editor.document.dirty());
    assert!(!editor.editing() && !editor.interaction_blocked());
    assert!(editor.commit_project(edit).is_err());
}
