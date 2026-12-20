use super::*;

fn setup(test: impl FnOnce(Harness<'_, Editor>)) {
    editor_harness(|mut h, _| {
        h.update(|editor| editor.document.fixture().project.input = InputSettings::Digital {});
        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut h);
        stage(&mut h, "Photo");
        workflow::wait_settled(&mut h);
        test(h);
    });
}

#[test]
fn layer_name_history_preserves_pending_working_view_while_picking() {
    metadata_replay(false);
}

#[test]
fn layer_name_history_preserves_completed_working_view_while_picking() {
    metadata_replay(true);
}

fn metadata_replay(completed: bool) {
    setup(|mut h| {
        let before = h.read(|editor| editor.document.accepted().project.clone());
        h.update(|editor| {
            editor
                .edit_adjustment_layers_named("Layer name", |layers| {
                    layers
                        .rename(layers.records()[0].id, "Renamed".into())
                        .unwrap();
                    Ok(())
                })
                .unwrap();
        });
        let after = h.read(|editor| editor.document.accepted().project.clone());
        assert_ne!(before, after);
        open(&mut h, PickerCase::Wb);
        let hold = (!completed).then(crate::background::testing::pause);
        if !completed {
            h.update(|editor| {
                let (layout, density) = editor.canvas_frame.layout.unwrap();
                editor.document.visit.viewport.zoom_at(
                    layout,
                    density,
                    layout.scale * density * 2.,
                    layout.canvas.center(),
                );
            });
            h.step();
            wait_for(&mut h, |editor| {
                editor.document.visit.preview.working.updating
            });
        } else {
            workflow::wait_settled(&mut h);
        }
        let (revision, image) = h.read(|editor| {
            (
                editor.document.visit.preview.working.revision(),
                editor.document.visit.preview.working.displayed.clone(),
            )
        });
        for (direction, expected) in [(Direction::Undo, &before), (Direction::Redo, &after)] {
            h.enter(|editor, cx| editor.restore_history(direction, cx));
            h.step();
            h.read(|editor| {
                assert_eq!(&editor.document.accepted().project, expected);
                assert_eq!(editor.document.visit.preview.working.revision(), revision);
                if completed {
                    assert!(Arc::ptr_eq(
                        editor
                            .document
                            .visit
                            .preview
                            .working
                            .displayed
                            .as_ref()
                            .unwrap(),
                        image.as_ref().unwrap()
                    ));
                } else {
                    assert!(editor.document.visit.preview.working.updating);
                }
                assert_eq!(editor.test_pick(), Some(PickerCase::Wb.display()));
            });
        }
        drop(hold);
        workflow::wait_settled(&mut h);
        h.render().unwrap();
        h.read(|editor| {
            assert!(Arc::ptr_eq(
                editor.canvas_frame.displayed.as_ref().unwrap().view(),
                editor
                    .document
                    .visit
                    .preview
                    .working
                    .displayed
                    .as_ref()
                    .unwrap(),
            ))
        });
    });
}

#[test]
fn look_history_updates_the_normal_positive_view_without_ending_the_picker() {
    setup(|mut h| {
        let asset = crate::editor::kittest_tests::colour_treatments::constant_asset(0.4);
        h.enter(|editor, cx| {
            editor.select_treatment(treatments::Source::Loaded(asset.clone()), cx)
        });
        wait_for(&mut h, |editor| editor.document.lut.pending.is_none());
        open(&mut h, PickerCase::Wb);
        workflow::wait_settled(&mut h);
        h.render().unwrap();
        let selected = h.read(|editor| {
            editor
                .canvas_frame
                .displayed
                .as_ref()
                .unwrap()
                .view()
                .clone()
        });
        h.update(Editor::clear_lut);
        for expected in [None, Some(asset.lut().id()), None] {
            workflow::wait_settled(&mut h);
            h.render().unwrap();
            h.read(|editor| {
                assert_eq!(
                    editor
                        .canvas_frame
                        .displayed
                        .as_ref()
                        .unwrap()
                        .view()
                        .look_resources()
                        .first()
                        .map(|lut| lut.id()),
                    expected
                );
                assert_eq!(editor.test_pick(), Some(PickerCase::Wb.display()));
                if expected.is_none() {
                    assert!(!Arc::ptr_eq(
                        &selected,
                        editor.canvas_frame.displayed.as_ref().unwrap().view()
                    ));
                }
            });
            if expected.is_none() {
                h.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
            } else {
                h.enter(|editor, cx| editor.restore_history(Direction::Redo, cx));
            }
        }
    });
}

#[test]
fn layer_grading_replaces_the_working_image_while_picking() {
    changed_inputs(|editor| {
        editor
            .edit_adjustment_layers(|layers| {
                layers
                    .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.75)
                    .unwrap();
                Ok(())
            })
            .unwrap();
    });
}

#[test]
fn cropping_replaces_the_working_image_while_picking() {
    changed_inputs(|editor| {
        let area = editor.selected_area().unwrap();
        editor
            .accept_crop(Crop::from_region(Rect {
                x: area.x + 8,
                y: area.y + 8,
                width: area.width - 16,
                height: area.height - 16,
            }))
            .unwrap();
    });
}

#[test]
fn output_target_replaces_the_working_image_while_picking() {
    changed_inputs(|editor| {
        let mut edit = editor.edit_project("Output target").unwrap();
        edit.update(|project| project.rendering.display_target = OutputTarget::Srgb)
            .unwrap();
        editor.commit_project(edit).unwrap();
    });
}

fn changed_inputs(edit: impl FnOnce(&mut Editor)) {
    setup(|mut h| {
        open(&mut h, PickerCase::Wb);
        workflow::wait_settled(&mut h);
        h.render().unwrap();
        let (revision, image) = h.read(|editor| {
            (
                editor.document.visit.preview.working.revision(),
                editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .clone(),
            )
        });
        let hold = crate::background::testing::pause();
        h.update(edit);
        h.step();
        h.read(|editor| assert_ne!(editor.document.visit.preview.working.revision(), revision));
        drop(hold);
        workflow::wait_settled(&mut h);
        h.render().unwrap();
        h.read(|editor| {
            let displayed = editor.canvas_frame.displayed.as_ref().unwrap().view();
            assert!(!Arc::ptr_eq(displayed, &image));
            assert!(
                displayed.capture()
                    == editor
                        .document
                        .visit
                        .preview
                        .working
                        .completed_capture()
                        .unwrap()
            );
            assert_eq!(editor.test_pick(), Some(PickerCase::Wb.display()));
            assert!(editor.document.visit.preview.working.error().is_none());
        });
    });
}

#[test]
fn native_and_keyboard_history_keep_each_real_picker_and_its_selected_region() {
    workflow::calibrated_workflow(|mut h, _, _directory| {
        for (size, width) in [
            (egui::vec2(1100., 800.), 315.),
            (egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut h, size, width);
            for kind in [
                PickerCase::Dmin,
                PickerCase::Gamma,
                PickerCase::FilmWb,
                PickerCase::Wb,
            ] {
                let before = h.read(|editor| editor.document.accepted().project.clone());
                h.update(|editor| {
                    let mut edit = editor.edit_project("Grain").unwrap();
                    edit.update(|project| project.rendering.grain.amount += 0.01)
                        .unwrap();
                    editor.commit_project(edit).unwrap();
                });
                let after = h.read(|editor| editor.document.accepted().project.clone());
                open(&mut h, kind);
                let image = h.read(|editor| editor.canvas_frame.layout.unwrap().0.image);
                drag(
                    &mut h,
                    image.center() - egui::vec2(10., 10.),
                    image.center() + egui::vec2(10., 10.),
                );
                let region = h.read(|editor| editor.test_pick_region().unwrap());
                for (action, expected) in [
                    (crate::platform::menu::Action::Undo, &before),
                    (crate::platform::menu::Action::Redo, &after),
                ] {
                    if action == crate::platform::menu::Action::Undo {
                        h.update(|editor| host::App::menu_action(editor, action));
                    } else {
                        h.key_press_modifiers(
                            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                            egui::Key::Z,
                        );
                    }
                    h.step();
                    h.try_run_realtime().unwrap();
                    h.read(|editor| {
                        assert_eq!(&editor.document.accepted().project, expected);
                        assert_eq!(editor.test_pick(), Some(kind.display()));
                        assert_eq!(editor.test_pick_region(), Some(region));
                        assert!(!editor.measurement_pending());
                    });
                    assert!(!h.get_by_label("Apply").accesskit_node().is_disabled());
                }
                h.get_by_label("Cancel").click();
                h.step();
                h.try_run_realtime().unwrap();
                h.read(|editor| assert!(!editor.picking()));
            }
        }
    });
}

#[test]
fn photographic_history_replaces_the_working_image_without_ending_the_picker() {
    setup(|mut h| {
        h.update(|editor| {
            editor
                .edit_adjustment_layers(|layers| {
                    layers.edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.75)
                })
                .unwrap();
        });
        open(&mut h, PickerCase::Wb);
        workflow::wait_settled(&mut h);
        let previous = h.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .displayed
                .clone()
                .unwrap()
        });
        h.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        workflow::wait_settled(&mut h);
        h.render().unwrap();
        h.read(|editor| {
            assert_eq!(editor.photo_settings().exposure, 0.);
            assert_eq!(editor.test_pick(), Some(PickerCase::Wb.display()));
            assert!(
                editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .capture()
                    != previous.capture()
            );
        });
    });
}

#[test]
fn reinterpretation_retires_picker_and_its_captured_input_scope() {
    setup(|mut h| {
        open(&mut h, PickerCase::Wb);
        h.update(|editor| {
            editor.reinterpret_photo();
        });
        h.read(|editor| assert!(!editor.picking()));
    });
}
