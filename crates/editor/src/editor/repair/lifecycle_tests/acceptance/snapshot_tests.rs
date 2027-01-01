use super::*;
use crate::editor::{export, files};
use crate::platform::menu::Action;

fn authored_editor() -> Editor {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    editor.document.view().set_source(false);
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    let source = editor.document.view().id().unwrap();
    let id = {
        let mut document = editor.document.fixture();
        let path = document.capture_path(source).unwrap();
        document.path = Some(path.with_extension("antitone"));
        document.project.photo_mut(source).unwrap().source =
            crate::project::Source::capture(path.file_name().unwrap().into());
        document.register_photos();
        document
            .ids
            .repair(document.project.photo(source).unwrap())
            .unwrap()
    };
    editor
        .repairs_mut(source)
        .add(crate::repair::Repair {
            id,
            origin: RepairOrigin::Manual,
            mask: RepairMask::new([60, 110], [3, 3], vec![true; 9]).unwrap(),
            offset: [30, 0],
        })
        .unwrap();
    editor
}

#[test]
fn save_as_during_a_real_search_writes_only_capture_and_preserves_publication_on_either_side_of_acceptance()
 {
    for complete_before_write in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("pending.antitone");
        with_search(authored_editor(), |app, gate| {
            let stroke = app.enter(|editor, cx| {
                editor.begin_repair();
                queue(editor, [100, 110], cx)
            });
            let call = gate.next(app);
            let locator = app.read(|editor| {
                editor
                    .document
                    .accepted()
                    .project
                    .photo(stroke.photo.id)
                    .unwrap()
                    .source
                    .clone()
            });
            let hold = crate::background::testing::pause();
            let captured = app.enter(|editor, cx| {
                for action in [Action::Save, Action::SaveAs, Action::Export] {
                    assert!(editor.application_menu_state().enabled(action));
                }
                assert!(editor.document_command_available());
                let captured = editor
                    .document
                    .accepted()
                    .project
                    .photo(stroke.photo.id)
                    .unwrap()
                    .repairs
                    .clone();
                editor.save_destination_action(
                    files::Destination {
                        path: path.clone(),
                        policy: crate::project::Save::New,
                        confirm_replace: false,
                    },
                    None,
                    cx,
                );
                assert!(editor.document.write.pending());
                captured
            });
            app.pump();
            assert!(!call.cancelled.is_cancelled());
            if complete_before_write {
                call.complete(Ok(SearchOutcome::Candidate([20, 0])));
                settled(app);
                assert!(app.read(|editor| editor.document.write.pending()));
                drop(hold);
                app.run_until(Duration::from_secs(15), |editor| {
                    !editor.document.write.pending()
                });
            } else {
                drop(hold);
                app.run_until(Duration::from_secs(15), |editor| {
                    !editor.document.write.pending()
                });
                assert!(
                    app.read(|editor| editor.donor_search_pending() && !editor.document.dirty())
                );
                call.complete(Ok(SearchOutcome::Candidate([20, 0])));
                settled(app);
            }
            assert_eq!(
                crate::project::Project::load(&path)
                    .unwrap()
                    .photo(stroke.photo.id)
                    .unwrap()
                    .repairs,
                captured
            );
            app.read(|editor| {
                assert!(editor.repairing());
                assert!(!editor.dialogs.is_open(), "{}", editor.status);
                assert_eq!(editor.document.accepted().path.as_ref(), Some(&path));
                assert_ne!(
                    editor
                        .document
                        .accepted()
                        .project
                        .photo(stroke.photo.id)
                        .unwrap()
                        .source,
                    locator
                );
                let document = editor.document.accepted();
                let repairs = document.repairs(stroke.photo.id).unwrap().repairs();
                assert_eq!(repairs.len(), 2);
                assert_eq!(repairs[1].mask, stroke.mask);
                assert_eq!(repairs[1].offset, [20, 0]);
                assert!(editor.document.dirty());
                assert_eq!(
                    editor.history_label(history::Direction::Undo),
                    Some("Add repair")
                );
            });
        });
    }
}

fn open_form(app: &mut TestApplication<'_, Editor>, folder: &std::path::Path) {
    app.update(|editor| {
        editor.open_export_dialog();
        let form = editor
            .document
            .export
            .form
            .as_mut()
            .expect("export form with a pending donor search");
        form.draft.folder = folder.to_owned();
        form.draft.kind = export::Kind::Exr;
        form.draft.precision = ExrPrecision::Full;
    });
}

fn confirm_form(app: &mut TestApplication<'_, Editor>) {
    let context = egui::Context::default();
    app.enter(|editor, cx| {
        frame(editor, &context, vec![], cx);
        let labels = frame(editor, &context, vec![], cx);
        let button = labels
            .iter()
            .rev()
            .find(|(label, _)| label == "Export 1 photo")
            .unwrap()
            .1
            .center();
        frame(
            editor,
            &context,
            crate::editor::ui::test_support::pointer(button, true),
            cx,
        );
        frame(
            editor,
            &context,
            crate::editor::ui::test_support::pointer(button, false),
            cx,
        );
        assert!(editor.document.export.form.is_none());
        assert!(
            editor.document.export.operation.is_some(),
            "{}",
            editor.status
        );
    });
}

#[test]
fn export_confirmation_captures_search_results_only_if_already_accepted_and_freezes_later_grades() {
    for complete_before_confirmation in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        with_search(authored_editor(), |app, gate| {
            app.enter(|editor, cx| {
                editor.begin_repair();
                queue(editor, [100, 110], cx);
            });
            let call = gate.next(app);
            open_form(app, directory.path());
            let call = if complete_before_confirmation {
                call.complete(Ok(SearchOutcome::Candidate([20, 0])));
                settled(app);
                None
            } else {
                Some(call)
            };
            let request = app.update(|editor| {
                let form = editor.document.export.form.take().unwrap();
                let request = editor.capture_export(&form.draft);
                editor.document.export.form = Some(form);
                request.unwrap()
            });
            let recipe = request.photos[0].test_recipe().unwrap().clone();
            let path = request.photos[0].path.clone();
            assert_eq!(
                recipe.repairs.len(),
                if complete_before_confirmation { 2 } else { 1 }
            );
            let (source, calibration, gpu) = app.read(|editor| {
                let document = editor.document.accepted();
                (
                    document.capture_path(request.photos[0].id).unwrap(),
                    document
                        .project
                        .calibration()
                        .unwrap()
                        .unwrap()
                        .validate()
                        .unwrap(),
                    editor.gpu.clone().unwrap(),
                )
            });
            let scan = crate::scan::LoadedCapture::open(&source).unwrap();
            let pipeline = crate::adjustment_layers::AdjustmentLayerPipeline::new(
                calibration,
                recipe.baseline,
                recipe.grade.clone(),
                crate::source_recipe::SourceRecipe::from_capture(&scan, None).scan_basis(),
            )
            .unwrap();
            let camera =
                crate::scan::CameraReference::new(&scan, &gpu.evaluation, &gpu.queue).unwrap();
            let expected = crate::color::ap1_to_ap0()
                * pipeline
                    .apply(camera.sample([32, 32]).unwrap(), [32, 32])
                    .unwrap()
                    .rgb;
            let hold = crate::background::testing::pause();
            confirm_form(app);
            if let Some(call) = call {
                // The form/worker reservation owns input, not this search's right to publish.
                call.complete(Ok(SearchOutcome::Candidate([20, 0])));
                settled(app);
            }
            app.update(|editor| {
                let mut edit = editor.edit_photo("After export capture").unwrap();
                let source = editor.document.view().id().unwrap();
                edit.update(|project| {
                    let layers = project
                        .photo_mut(source)
                        .unwrap()
                        .adjustment_layers
                        .as_mut()
                        .unwrap();
                    layers
                        .edit(layers.records()[0].id, |layer| layer.grade.exposure += 1.)
                        .unwrap();
                })
                .unwrap();
                editor.commit_project(edit).unwrap();
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .repairs(source)
                        .unwrap()
                        .repairs()
                        .len(),
                    2
                );
            });
            drop(hold);
            app.run_until(Duration::from_secs(20), |editor| {
                editor.document.export.operation.is_none()
            });
            app.read(|editor| {
                assert!(editor.repairing());
                assert!(editor.dialogs.message().is_none(), "{}", editor.status);
                let summary = editor.document.export.summary.as_ref().unwrap();
                assert_eq!((summary.exported(), summary.failed()), (1, 0));
                assert_eq!(request.photos[0].test_recipe().unwrap(), recipe);
            });
            let image = exr::prelude::read_first_flat_layer_from_file(&path).unwrap();
            let index = image.layer_data.size.0 * 24 + 24;
            for (channel, name) in ["R", "G", "B"].into_iter().enumerate() {
                let values = image
                    .layer_data
                    .channel_data
                    .list
                    .iter()
                    .find(|c| c.name.to_string() == name)
                    .unwrap();
                let exr::prelude::FlatSamples::F32(values) = &values.sample_data else {
                    panic!("full-float EXR")
                };
                assert!(
                    (f64::from(values[index]) - expected[channel]).abs()
                        <= crate::working_precision::allowance(expected[channel]),
                    "{name}: {} != {}",
                    values[index],
                    expected[channel]
                );
            }
        });
    }
}

#[test]
fn snapshot_failures_leave_search_publication_and_existing_destinations_intact() {
    for exporting in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("occupied.antitone");
        std::fs::write(&path, b"existing destination").unwrap();
        let mut editor = authored_editor();
        if exporting {
            editor.set_capture_backend(None, None);
        }
        with_search(editor, |app, gate| {
            let stroke = app.enter(|editor, cx| {
                editor.begin_repair();
                queue(editor, [100, 110], cx)
            });
            let call = gate.next(app);
            if exporting {
                open_form(app, directory.path());
                confirm_form(app);
                app.run_until(Duration::from_secs(15), |editor| {
                    editor.document.export.operation.is_none()
                });
            } else {
                app.enter(|editor, cx| {
                    editor.save_project(path.clone(), crate::project::Save::New, None, cx)
                });
                app.run_until(Duration::from_secs(15), |editor| {
                    !editor.document.write.pending()
                });
            }
            app.read(|editor| {
                assert!(editor.repairing() && editor.donor_search_pending());
                assert_eq!(
                    editor.dialogs.message().unwrap().title,
                    if exporting {
                        "Could not export image"
                    } else {
                        "Could not save project"
                    }
                );
            });
            assert!(!call.cancelled.is_cancelled());
            call.complete(Ok(SearchOutcome::Candidate([20, 0])));
            settled(app);
            app.read(|editor| {
                assert!(editor.repairing() && editor.dialogs.is_open());
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .repairs(stroke.photo.id)
                        .unwrap()
                        .repairs()
                        .len(),
                    2
                );
                assert!(editor.document.dirty());
            });
            assert_eq!(std::fs::read(&path).unwrap(), b"existing destination");
        });
    }
}

#[test]
fn cancelling_export_does_not_cancel_an_existing_donor_search_or_close_its_tool() {
    let directory = tempfile::tempdir().unwrap();
    with_search(authored_editor(), |app, gate| {
        let stroke = app.enter(|editor, cx| {
            editor.begin_repair();
            queue(editor, [100, 110], cx)
        });
        let call = gate.next(app);
        open_form(app, directory.path());
        let context = egui::Context::default();
        app.enter(|editor, cx| {
            frame(editor, &context, vec![], cx);
            frame(
                editor,
                &context,
                crate::editor::ui::test_support::key(egui::Key::Escape),
                cx,
            );
            assert!(editor.document.export.form.is_none());
            assert!(editor.document.export.operation.is_none());
            assert!(editor.repairing() && editor.donor_search_pending());
        });
        call.complete(Ok(SearchOutcome::Candidate([20, 0])));
        settled(app);
        app.read(|editor| {
            assert!(editor.repairing());
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .repairs(stroke.photo.id)
                    .unwrap()
                    .repairs()
                    .len(),
                2
            );
        });
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    });
}
