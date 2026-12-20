use super::*;

fn start(editor: &mut Editor) -> AdjustmentLayerId {
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    let source = editor.document.viewer.id().unwrap();
    let id = editor
        .document
        .accepted()
        .project
        .source(source)
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
        .records()[0]
        .id;
    editor.select_adjustment_layer(adjustment_layers::Target::Layer(id));
    editor.begin_linear_mask(Some(id));
    editor.test_mask_preview(AdjustmentLayerCoverage::Linear {
        start: SourcePoint([100., 70.]),
        end: SourcePoint([149., 99.]),
    });
    assert!(editor.mask_preview_source().is_some());
    assert!(editor.has_hosted_tool());
    assert!(editor.masking());
    id
}

#[test]
fn rejected_mask_activation_and_late_cancellation_preserve_the_current_tool() {
    pollster::block_on(async {
        let (editor, _, _) = processing::tests::fixture().await;
        let stack = &editor.document.visit.adjustment_layers.stack;
        let host = tool::ToolHost::<dyn tool::Tool>::default();
        let tools = host.handle();
        let status = editor.status.handle();
        let mut first = MaskEditor::default();
        let mut next = MaskEditor::default();

        assert!(first.begin(stack, &tools, Kind::Linear, None, &status));
        let original = first.active().unwrap();
        let document = editor.document.accepted();
        let source = document.project.source(stack.id().unwrap()).unwrap();
        let layers = source.adjustment_layers.as_ref().unwrap();
        let linear = layers.records()[0].id;
        assert!(!next.begin(stack, &tools, Kind::Radial, Some(linear), &status));
        assert!(Rc::ptr_eq(&original, &first.active().unwrap()));

        assert!(next.begin(stack, &tools, Kind::Linear, Some(linear), &status));
        assert!(first.active().is_none());
        first.cancel();
        assert_eq!(next.target(), Some(linear));
        assert_eq!(stack.target(), Target::Layer(linear));
        next.cancel();
        assert!(tools.vacant());
    });
}

#[test]
fn gradient_refinement_does_not_require_an_executable_image() {
    pollster::block_on(async {
        for bad_calibration in [true, false] {
            let (mut editor, _, _) = processing::tests::fixture().await;
            let source = editor.document.viewer.id().unwrap();
            if bad_calibration {
                if let InputSettings::Film {
                    interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
                    ..
                } = &mut editor.document.fixture().project.input
                {
                    *dmin = Some(DVec3::ZERO);
                }
            } else {
                let mut document = editor.document.fixture();
                let layers = document
                    .project
                    .source_mut(source)
                    .unwrap()
                    .adjustment_layers
                    .as_mut()
                    .unwrap();
                layers
                    .edit(layers.records()[1].id, |layer| {
                        if let AdjustmentLayerCoverage::Radial { radii, .. } = &mut layer.mask {
                            radii[0] = f64::MIN_POSITIVE;
                        } else {
                            panic!("fixture has a radial layer");
                        }
                    })
                    .unwrap();
            }
            assert_eq!(editor.prepared_positive_recipe().is_err(), bad_calibration);
            let before = editor.document.accepted().project.clone();
            let id = start(&mut editor);
            let mask = editor.mask_preview_geometry().unwrap();
            editor.finish_mask(true);
            let mut expected = before.clone();
            expected
                .source_mut(source)
                .unwrap()
                .adjustment_layers
                .as_mut()
                .unwrap()
                .edit(id, |layer| layer.mask = mask)
                .unwrap();
            assert_eq!(editor.document.accepted().project, expected);
            assert_eq!(editor.prepared_positive_recipe().is_err(), bad_calibration);
            editor.restore_history(history::Direction::Undo, &UiContext::render_only());
            assert_eq!(editor.document.accepted().project, before);
        }
    });
}

#[test]
fn visit_retirement_and_layer_selection_discard_only_the_unfinished_refinement() {
    pollster::block_on(async {
        for depart in [false, true] {
            let (mut editor, _, _) = processing::tests::fixture().await;

            let before = editor.document.accepted().project.clone();
            let history = editor.history_label(history::Direction::Undo);
            start(&mut editor);
            if depart {
                editor.replace_photo_scope(editor.document.viewer.id());
            } else {
                editor.select_adjustment_layer(adjustment_layers::Target::None);
            }
            assert!(!editor.masking());
            assert!(editor.mask_preview_source().is_none());
            editor.finish_mask(true);
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(history::Direction::Undo), history);
        }
    });
}

#[test]
fn refinement_changes_only_geometry_and_preserves_later_accepted_controls() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        let id = start(&mut editor);
        editor
            .edit_adjustment_layers(|layers| layers.edit(id, |layer| layer.grade.exposure = 0.75))
            .unwrap();
        let graded = editor.document.accepted().project.clone();
        let source = editor.document.viewer.id().unwrap();
        assert_eq!(
            graded
                .source(source)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()
                .iter()
                .find(|layer| layer.id == id)
                .unwrap()
                .adjustment
                .grade
                .exposure,
            0.75
        );
        let mut expected = graded.clone();
        expected
            .source_mut(source)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap()
            .edit(id, |layer| {
                layer.mask = editor.mask_preview_geometry().unwrap()
            })
            .unwrap();
        assert!(editor.mask_preview_source().is_some());
        editor.finish_mask(true);
        assert!(editor.masking());
        assert!(!editor.mask_dragging());
        assert_eq!(editor.document.accepted().project, expected);
        editor.restore_history(history::Direction::Undo, &UiContext::render_only());
        assert_eq!(editor.document.accepted().project, graded);
    });
}

#[test]
fn document_admission_retires_the_gesture_before_preparation_is_polled() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        start(&mut editor);
        let before = editor.document.accepted().project.clone();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, _| editor.new_project());
            app.read(|editor| {
                assert!(
                    !editor.masking(),
                    "replacement retires the unfinished refinement"
                );
                assert_ne!(editor.document.accepted().project, before);
                assert!(editor.document.accepted().project.sources.is_empty());
            });
        });
    });
}

#[test]
fn history_retains_refinement_and_release_applies_only_mask_geometry_to_restored_state() {
    pollster::block_on(async {
        for changed_source in [false, true] {
            let (mut editor, _, _) = processing::tests::fixture().await;
            let source = editor.document.viewer.id().unwrap();
            let mut edit = editor.edit_photo("Before gesture").unwrap();
            edit.update(|project| {
                if changed_source {
                    let layers = project
                        .source_mut(source)
                        .unwrap()
                        .adjustment_layers
                        .as_mut()
                        .unwrap();
                    layers
                        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.75)
                        .unwrap();
                } else {
                    project.rendering.grain.amount = 0.12;
                }
            })
            .unwrap();
            editor.commit_project(edit).unwrap();
            let id = start(&mut editor);
            let mask = editor.mask_preview_geometry().unwrap();
            editor.restore_history(history::Direction::Undo, &UiContext::render_only());
            let restored = editor.document.accepted().project.clone();
            let mut expected = restored.clone();
            expected
                .source_mut(source)
                .unwrap()
                .adjustment_layers
                .as_mut()
                .unwrap()
                .edit(id, |layer| layer.mask = mask)
                .unwrap();
            assert!(editor.masking());
            assert!(editor.mask_preview_source().is_some());
            editor.finish_mask(true);
            assert!(editor.masking());
            assert!(!editor.mask_dragging());
            assert_eq!(editor.document.accepted().project, expected);
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Adjustment layers")
            );
            editor.restore_history(history::Direction::Undo, &UiContext::render_only());
            assert_eq!(editor.document.accepted().project, restored);
        }
    });
}

#[test]
fn removed_or_changed_mask_targets_cannot_be_overwritten_by_a_held_refinement() {
    pollster::block_on(async {
        for remove in [false, true] {
            let (mut editor, _, _) = processing::tests::fixture().await;
            let id = start(&mut editor);
            editor
                .edit_adjustment_layers(|layers| {
                    if remove {
                        layers.remove(id)?;
                    } else {
                        layers.edit(id, |layer| {
                            layer.mask = AdjustmentLayerCoverage::Linear {
                                start: SourcePoint([2., 3.]),
                                end: SourcePoint([18., 22.]),
                            }
                        })?;
                    }
                    Ok(())
                })
                .unwrap();
            let accepted = editor.document.accepted().project.clone();
            let history = editor
                .history_label(history::Direction::Undo)
                .map(str::to_owned);
            assert!(editor.mask_preview_source().is_none());
            editor.finish_mask(true);
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                history.as_deref()
            );
            assert!(
                editor.status.get().starts_with("Mask rejected:"),
                "{}",
                editor.status
            );
        }
    });
}

#[test]
fn cancelled_new_keeps_refinement_and_actual_new_retires_it_without_applying() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        start(&mut editor);
        let before = editor.document.accepted().project.clone();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.file_action(FileAction::New, &egui::Context::default(), cx)
            });
            app.run_until(Duration::from_secs(5), |editor| editor.dialogs.is_open());
            app.update(|editor| editor.dialogs.answer_for_test("Cancel"));
            app.run_until(Duration::from_secs(5), |editor| {
                !editor.document.files.pending()
            });
            app.read(|editor| {
                assert!(editor.masking());
                assert_eq!(editor.document.accepted().project, before);
            });
            app.enter(|editor, cx| {
                editor.file_action(FileAction::New, &egui::Context::default(), cx)
            });
            app.run_until(Duration::from_secs(5), |editor| editor.dialogs.is_open());
            app.update(|editor| editor.dialogs.answer_for_test("Discard changes"));
            app.run_until(Duration::from_secs(5), |editor| {
                !editor.document.files.pending()
            });
            app.update(|editor| editor.finish_mask(true));
            app.read(|editor| {
                assert!(!editor.masking());
                assert!(editor.document.accepted().project.sources.is_empty());
                assert_eq!(editor.history_label(history::Direction::Undo), None);
            });
        });
    });
}

#[test]
fn snapshots_and_roll_commands_remain_available_during_private_refinement() {
    pollster::block_on(async {
        let (mut editor, _, _) = processing::tests::fixture().await;
        assert!(
            editor.document_command_available(),
            "idle mask editing does not block file actions"
        );
        start(&mut editor);
        let before = editor.document.accepted().project.clone();
        crate::application::test_support::with_application(editor, |app| {
            app.read(|editor| {
                assert!(editor.has_hosted_tool());
                assert!(editor.document_command_available());
                for action in [
                    crate::platform::menu::Action::New,
                    crate::platform::menu::Action::AddScans,
                    crate::platform::menu::Action::Open,
                    crate::platform::menu::Action::Close,
                    crate::platform::menu::Action::Quit,
                ] {
                    assert!(editor.application_menu_state().enabled(action));
                }
            });
            app.update(Editor::open_export_dialog);
            app.read(|editor| {
                assert!(!editor.document.files.pending());
                assert!(editor.document.export.form.is_some());
                assert!(editor.masking());
                assert_eq!(editor.document.accepted().project, before);
            });
            app.update(|editor| {
                editor.document.export.form = None;
                editor.finish_mask(false);
            });
            app.read(|editor| assert!(editor.document_command_available()));
            app.update(Editor::open_export_dialog);
            app.read(|editor| {
                assert!(
                    editor.document.export.form.is_some(),
                    "export remains reachable immediately after the individual gesture"
                );
                assert_eq!(editor.document.accepted().project, before);
            });
        });
    });
}
