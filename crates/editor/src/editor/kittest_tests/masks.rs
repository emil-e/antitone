use super::*;
use crate::adjustment_layers::AdjustmentLayerCoverage;
use crate::editor::{
    history::Direction,
    kittest_tests::tool_browsing::{depart, return_to_photo},
};

mod contextual;
mod creation;
mod radial;
mod unified;
mod workflows;

fn click(harness: &mut Harness<'_, Editor>, label: &str) {
    if ["Sky", "Mask overlay"].contains(&label) {
        adjustment_layers::show_layers(harness);
    }
    harness.get_by_label(label).scroll_to_me();
    harness.try_run_realtime().unwrap();
    harness.get_by_label(label).click();
    harness.step();
    harness.try_run_realtime().unwrap();
}

fn arm(harness: &mut Harness<'_, Editor>, radial: bool) {
    adjustment_layers::show_layers(harness);
    click(harness, if radial { "Add radial" } else { "Add linear" });
}

fn accepted_mask(editor: &Editor) -> AdjustmentLayerCoverage {
    let super::super::adjustment_layers::Target::Layer(id) = editor.adjustment_layer_target()
    else {
        panic!("select a gradient layer");
    };
    adjustment_layers::layers(editor)
        .records()
        .iter()
        .find(|record| record.id == id)
        .unwrap()
        .adjustment
        .mask
}

pub(super) fn pointer(harness: &mut Harness<'_, Editor>, point: egui::Pos2, pressed: bool) {
    harness.hover_at(point);
    harness.event(egui::Event::PointerButton {
        pos: point,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
}

pub(super) fn hold_drag(harness: &mut Harness<'_, Editor>, start: egui::Pos2, end: egui::Pos2) {
    pointer(harness, start, true);
    harness.hover_at(end);
    harness.step();
}

fn endpoint(editor: &Editor) -> egui::Pos2 {
    let AdjustmentLayerCoverage::Linear { end, .. } = accepted_mask(editor) else {
        unreachable!()
    };
    let layout = editor.canvas_frame.layout.unwrap().0;
    layout.screen_frame_point(layout.composition.source_to_frame(end))
}

#[test]
fn drawing_accepts_on_release_and_keeps_mask_editing_and_exposure_available() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        arm(&mut harness, false);
        let image = harness.read(|editor| editor.canvas_frame.layout.unwrap().0.image);
        pointer(&mut harness, image.center(), true);
        pointer(&mut harness, image.center(), false);
        harness.read(|editor| {
            assert!(
                editor.creating_mask(),
                "a rejected zero-size creation remains retryable"
            )
        });
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        hold_drag(
            &mut harness,
            image.center() - egui::vec2(80., 40.),
            image.center() + egui::vec2(80., 40.),
        );
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        harness.read(|editor| assert!(editor.mask_creation().unwrap().borrow().dragging()));
        harness.key_press(egui::Key::Escape);
        harness.step();
        pointer(&mut harness, image.center() + egui::vec2(80., 40.), false);
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        harness.read(|editor| assert!(!editor.masking()));
        arm(&mut harness, false);
        let image = harness.read(|editor| editor.canvas_frame.layout.unwrap().0.image);
        drag(
            &mut harness,
            image.center() - egui::vec2(80., 40.),
            image.center() + egui::vec2(80., 40.),
        );
        harness.read(|editor| {
            assert!(
                editor.masking() && !editor.creating_mask() && !editor.mask_dragging(),
                "{}",
                editor.status
            )
        });
        harness.try_run_realtime().unwrap();
        let layers = harness.read(adjustment_layers::layers);

        assert_eq!(layers.records().len(), 2);
        assert_eq!(
            layers.records()[1].adjustment.grade,
            GradeSettings::default()
        );
        harness.read(|editor| {
            assert_eq!(
                editor.adjustment_layer_target(),
                super::super::adjustment_layers::Target::Layer(layers.records()[1].id)
            )
        });
        assert!(
            !harness
                .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .accesskit_node()
                .is_disabled()
        );
        workflow::enter_numeric(&mut harness, "Exposure", "0.25");
        harness.read(|editor| {
            assert_eq!(
                adjustment_layers::layers(editor).records()[1]
                    .adjustment
                    .grade
                    .exposure,
                0.25
            )
        });
        harness.read(|editor| serde_json::to_value(&editor.document.accepted().project).unwrap());
    });
}

#[test]
fn selected_linear_handles_preview_commit_and_cancel_individual_gestures_through_rotated_crops() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(|editor| {
            let area = editor.document.view().loaded().unwrap().area();
            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_clockwise();
            editor.photo_orientation_mut().flip_horizontal = true;
            *editor.photo_crop_mut() =
                Some(Crop::from_region(area).straightened(area, 0.13).unwrap());
        });
        harness.step();
        arm(&mut harness, false);
        let image = harness.read(|editor| editor.canvas_frame.layout.unwrap().0.image);
        drag(
            &mut harness,
            image.center() - egui::vec2(30., 50.),
            image.center() + egui::vec2(30., 50.),
        );
        workflow::enter_numeric(&mut harness, "Exposure", "0.25");
        for (name, size, width) in [
            ("normal", egui::vec2(1100., 800.), 315.),
            ("narrow", egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut harness, size, width);
            workflow::wait_settled(&mut harness);
            let before = harness.read(|editor| editor.document.accepted().project.clone());
            let (input, snapshot, layout, start) = harness.read(|editor| {
                let input = editor.document.view().photograph().unwrap();
                let snapshot = input.grade.clone();
                let layout = editor.canvas_frame.layout.unwrap().0;
                let start = endpoint(editor);
                (input, snapshot, layout, start)
            });
            let end = egui::pos2(layout.canvas.right() - 8., layout.canvas.bottom() - 12.);
            hold_drag(&mut harness, start, end);
            harness.read(|editor| assert!(editor.mask_dragging()));
            harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
            let (preview, preview_end, original_end) = harness.read(|editor| {
                let preview = editor.expected_preview().unwrap();
                assert_ne!(preview.clone(), input.clone());
                assert_eq!(input.grade, snapshot);
                let AdjustmentLayerCoverage::Linear {
                    end: preview_end, ..
                } = preview.grade.layers().last().unwrap().mask
                else {
                    unreachable!()
                };
                let AdjustmentLayerCoverage::Linear {
                    end: original_end, ..
                } = accepted_mask(editor)
                else {
                    unreachable!()
                };
                (preview, preview_end, original_end)
            });
            let pressed = layout
                .composition
                .frame_to_source(layout.frame_point(start));
            let released = layout.composition.frame_to_source(layout.frame_point(end));
            let expected = crate::geometry::SourcePoint(
                (glam::DVec2::from_array(original_end.0) + glam::DVec2::from_array(released.0)
                    - glam::DVec2::from_array(pressed.0))
                .to_array(),
            );
            assert!(
                (glam::DVec2::from_array(preview_end.0) - glam::DVec2::from_array(expected.0))
                    .length()
                    < 1e-8
            );
            pointer(&mut harness, end, false);
            harness.read(|editor| assert!(editor.masking() && !editor.mask_dragging()));
            harness.read(|editor| {
                assert_eq!(
                    accepted_mask(editor),
                    preview.grade.layers().last().unwrap().mask
                )
            });
            harness.read(|editor| {
                assert_eq!(
                    adjustment_layers::layers(editor).records()[1]
                        .adjustment
                        .grade
                        .exposure,
                    0.25
                )
            });
            let accepted = harness.read(|editor| editor.document.accepted().project.clone());
            let start = harness.read(endpoint);
            hold_drag(&mut harness, start, start - egui::vec2(20., 20.));
            harness.key_press(egui::Key::Escape);
            harness.step();
            pointer(&mut harness, start - egui::vec2(20., 20.), false);
            harness.read(|editor| {
                assert!(!editor.masking());
                assert_eq!(editor.document.accepted().project, accepted);
            });
            click(&mut harness, "Edit Linear 2");
            let layout = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
            let outside = layout.canvas.min + egui::vec2(8., 20.);
            drag(&mut harness, outside, outside + egui::vec2(5., 70.));
            harness.read(|editor| assert!(editor.masking() && !editor.mask_dragging()));
            harness.read(|editor| {
                assert_eq!(
                    editor.document.accepted().project,
                    accepted,
                    "outside drags never redraw an existing mask"
                )
            });
            click(&mut harness, "Mask overlay");
            workflow::wait_settled(&mut harness);
            save_capture(
                &harness.render().unwrap(),
                &format!("local-linear-direct-{name}-offscreen"),
            );
            click(&mut harness, "Mask overlay");
        }
    });
}

#[test]
fn creation_popup_escape_and_repair_keep_canvas_ownership_unambiguous() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        arm(&mut harness, false);
        click(&mut harness, "Viewer help");
        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| assert!(editor.creating_mask(), "popup owns the first Escape"));
        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| assert!(!editor.masking()));
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        click(&mut harness, "Repair");
        harness.read(|editor| assert!(editor.repairing()));
        assert!(
            !harness
                .get_by_role_and_label(egui::accesskit::Role::Button, "Add linear")
                .accesskit_node()
                .is_disabled()
        );
        harness.read(|editor| assert!(!editor.masking()));
        click(&mut harness, "Add linear");
        harness.read(|editor| {
            assert!(!editor.repairing());
            assert!(editor.creating_mask());
            assert_eq!(editor.document.accepted().project, before);
        });
        harness.key_press(egui::Key::Escape);
        harness.step();
        adjustment_layers::show_layers(&mut harness);
        assert!(
            !harness
                .get_by_role_and_label(egui::accesskit::Role::Button, "Add linear")
                .accesskit_node()
                .is_disabled()
        );
    });
}

#[test]
fn photo_tools_leave_lightbox_without_switching_away_from_source() {
    workflow::calibrated_workflow(|mut h, _, _directory| {
        click(&mut h, "View source");
        h.key_press(egui::Key::G);
        h.step();
        h.read(|editor| {
            assert!(editor.showing_lightbox() && editor.document.view().showing_source())
        });
        picking::open(&mut h, PickerCase::Wb);
        h.read(|editor| {
            assert!(editor.picking() && !editor.showing_lightbox());
            assert!(editor.document.view().showing_source());
        });
        h.key_press(egui::Key::Escape);
        h.step();
        h.key_press(egui::Key::G);
        h.step();
        h.read(|editor| {
            assert!(editor.showing_lightbox() && editor.document.view().showing_source())
        });
        arm(&mut h, false);
        h.read(|editor| {
            assert!(editor.creating_mask() && !editor.showing_lightbox());
            assert!(editor.document.view().showing_source());
        });
    });
}

#[test]
fn gradients_remain_editable_across_tabs_and_views() {
    workflow::calibrated_workflow(|mut h, _, _directory| {
        click(&mut h, "View source");
        for radial in [false, true] {
            arm(&mut h, radial);
            stage(&mut h, "Conversion");
            let image = h.read(|editor| editor.canvas_frame.layout.unwrap().0.image);
            drag(
                &mut h,
                image.center() - egui::vec2(30., 30.),
                image.center() + egui::vec2(30., 30.),
            );
            workflow::wait_settled(&mut h);
            let original = h.read(|editor| {
                assert!(editor.document.view().showing_source());
                assert!(editor.masking() && !editor.creating_mask());
                accepted_mask(editor)
            });

            if !h.read(|editor| editor.document.visit.panel.layers.show_coverage()) {
                click(&mut h, "Mask overlay");
            }
            stage(&mut h, "Rendering");
            for source in [false, true] {
                click(&mut h, "View source");
                workflow::wait_settled(&mut h);
                let canvas = h.read(|editor| {
                    let painted = editor.canvas_frame.displayed.as_ref().unwrap();
                    assert_eq!(painted.view().capture().is_inspection(), source);
                    editor.canvas_frame.layout.unwrap().0.canvas
                });
                assert!(adjustment_layers::canvas_handles(&h) > 0);
                assert!(
                    h.inner.output().shapes.iter().any(|shape| {
                        let egui::Shape::Mesh(mesh) = &shape.shape else {
                            return false;
                        };
                        shape.clip_rect == canvas
                            && mesh.vertices.iter().any(|v| v.color.a() == 0)
                            && mesh.vertices.iter().any(|v| v.color.a() > 0)
                    }),
                    "coverage overlay missing (radial={radial}, source={source})"
                );
            }
            let start = h.read(|editor| adjustment_layers::mask_center(editor, original));
            let end = start + egui::vec2(20., 15.);
            hold_drag(&mut h, start, end);
            let preview = h.read(|editor| {
                assert_eq!(accepted_mask(editor), original);
                editor.mask_preview_geometry().unwrap()
            });
            assert_ne!(preview, original);
            pointer(&mut h, end, false);
            assert_eq!(h.read(accepted_mask), preview);
            click(&mut h, "Done");
        }
    });
}

#[test]
fn armed_gradient_creation_ends_on_pointer_or_keyboard_photo_departure() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        for (size, width) in [
            (egui::vec2(1100., 800.), 315.),
            (egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut harness, size, width);
            for radial in [false, true] {
                for keyboard in [false, true] {
                    let before = harness.read(|editor| editor.document.accepted().project.clone());
                    let history = harness.read(|editor| editor.history_label(Direction::Undo));
                    arm(&mut harness, radial);
                    harness.read(|editor| assert!(editor.creating_mask()));
                    harness.get_by_label("working-photo.dng").click();
                    harness.step();
                    harness.read(|editor| assert!(editor.creating_mask()));
                    depart(&mut harness, keyboard);
                    harness.read(|editor| {
                        assert!(!editor.masking() && !editor.has_hosted_tool());
                        assert_eq!(editor.document.accepted().project, before);
                        assert_eq!(editor.history_label(Direction::Undo), history);
                    });
                    return_to_photo(&mut harness);
                    harness.read(|editor| assert!(!editor.masking()));
                }
            }
        }
    });
}

#[test]
fn keyboard_departure_discards_held_creation_and_refinement_before_a_late_release() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        for (size, width) in [
            (egui::vec2(1100., 800.), 315.),
            (egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut harness, size, width);
            for radial in [false, true] {
                for refining in [false, true] {
                    arm(&mut harness, radial);
                    let image = harness.read(|editor| editor.canvas_frame.layout.unwrap().0.image);
                    let first = image.center() - egui::vec2(35., 25.);
                    let last = image.center() + egui::vec2(35., 25.);
                    let start = if refining {
                        drag(&mut harness, first, last);
                        harness.read(|editor| assert!(!editor.creating_mask()));
                        harness.read(|editor| {
                            let source = match accepted_mask(editor) {
                                AdjustmentLayerCoverage::Linear { end, .. } => end,
                                AdjustmentLayerCoverage::Radial { center, .. } => center,
                                AdjustmentLayerCoverage::Global {} => unreachable!(),
                            };
                            let layout = editor.canvas_frame.layout.unwrap().0;
                            layout.screen_frame_point(layout.composition.source_to_frame(source))
                        })
                    } else {
                        first
                    };
                    let before = harness.read(|editor| editor.document.accepted().project.clone());
                    let history = harness.read(|editor| editor.history_label(Direction::Undo));
                    let end = start + egui::vec2(25., 20.);
                    hold_drag(&mut harness, start, end);
                    harness.read(|editor| {
                        assert!(editor.mask_dragging());
                        assert_eq!(!editor.creating_mask(), refining);
                    });
                    depart(&mut harness, true);
                    pointer(&mut harness, end, false);
                    harness.try_run_realtime().unwrap();
                    harness.read(|editor| {
                        assert!(!editor.masking());
                        assert_eq!(editor.document.accepted().project, before);
                        assert_eq!(editor.history_label(Direction::Undo), history);
                    });
                    return_to_photo(&mut harness);
                    harness.read(|editor| {
                        assert!(!editor.masking());
                        assert_eq!(editor.document.accepted().project, before);
                    });
                }
            }
        }
    });
}

#[test]
fn captured_mask_gestures_leave_shared_navigation_commands_available() {
    workflow::calibrated_workflow(|mut h, _, _directory| {
        for radial in [false, true] {
            arm(&mut h, radial);
            let image = h.read(|editor| editor.canvas_frame.layout.unwrap().0.image);
            drag(
                &mut h,
                image.center() - egui::vec2(30., 30.),
                image.center() + egui::vec2(30., 30.),
            );
            let layout = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
            h.update(|editor| {
                editor.document.view().viewport_mut().zoom_at(
                    layout,
                    1.,
                    2.,
                    layout.canvas.center(),
                )
            });
            h.step();
            let layout = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
            let mask = h.read(|editor| {
                adjustment_layers::layers(editor)
                    .records()
                    .last()
                    .unwrap()
                    .adjustment
                    .mask
            });
            let point = match mask {
                AdjustmentLayerCoverage::Global {} => panic!("fixture requires a gradient layer"),
                AdjustmentLayerCoverage::Linear { end, .. } => end,
                AdjustmentLayerCoverage::Radial { center, .. } => center,
            };
            let start = layout.screen_frame_point(layout.composition.source_to_frame(point));
            let end = start + egui::vec2(20., 15.);
            let viewport = h.read(|editor| editor.document.view().viewport());
            hold_drag(&mut h, start, end);
            h.read(|editor| {
                assert!(editor.mask_dragging());
                assert_eq!(
                    editor.document.view().viewport(),
                    viewport,
                    "primary mask dragging does not pan"
                );
                for action in [
                    crate::platform::menu::Action::Fit,
                    crate::platform::menu::Action::ActualSize,
                    crate::platform::menu::Action::ZoomIn,
                    crate::platform::menu::Action::ZoomOut,
                ] {
                    assert!(editor.application_menu_state().enabled(action));
                }
            });
            for label in ["Fit", "100%", "Zoom in", "Zoom out"] {
                assert!(
                    !h.get_by_role_and_label(egui::accesskit::Role::Button, label)
                        .accesskit_node()
                        .is_disabled()
                );
            }
            h.key_press(egui::Key::Z);
            h.step();
            h.read(|editor| assert!(editor.document.view().viewport().zoom.is_none()));
            h.event(egui::Event::Zoom(1.25));
            h.step();
            h.read(|editor| assert!(editor.document.view().viewport().zoom.is_some()));
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: end,
                    button: egui::PointerButton::Middle,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                h.hover_at(end + egui::vec2(10., 5.));
                h.step();
            }
            h.read(|editor| assert_ne!(editor.document.view().viewport(), viewport));
            h.read(|editor| assert_ne!(editor.canvas_frame.layout.unwrap().0.image, layout.image));
            let preview = h.read(|editor| {
                editor
                    .mask_preview_source()
                    .unwrap()
                    .adjustment_layers
                    .clone()
            });
            pointer(&mut h, end + egui::vec2(10., 5.), false);
            h.read(|editor| {
                assert!(
                    editor.masking() && !editor.creating_mask() && !editor.mask_dragging(),
                    "{}",
                    editor.status
                )
            });
            h.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .accepted()
                        .project
                        .source(editor.document.view().id().unwrap())
                        .unwrap()
                        .adjustment_layers,
                    preview
                )
            });
            h.key_press(egui::Key::Z);
            h.step();
            h.read(|editor| assert!(editor.document.view().viewport().zoom.is_none()));
        }
    });
}

#[test]
fn fullscreen_keeps_the_mask_gesture_and_accepts_release_in_the_current_view() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        arm(&mut harness, false);
        let layout = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
        let start = layout.image.center() - egui::vec2(40., 40.);
        let end = layout.image.center() + egui::vec2(40., 40.);
        hold_drag(&mut harness, start, end);
        let source_anchor = harness.read(|editor| {
            let AdjustmentLayerCoverage::Linear { end, .. } =
                editor.mask_preview_geometry().unwrap()
            else {
                unreachable!()
            };
            end
        });
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        harness.key_press(egui::Key::F);
        harness.step();
        harness.read(|editor| assert!(editor.fullscreen.is_none()));
        let context = harness.ctx.clone();
        harness.update(|editor| editor.toggle_fullscreen(&context));
        harness.step();
        harness.read(|editor| assert!(editor.fullscreen.is_some()));
        harness.read(|editor| {
            assert!(editor.mask_dragging());
            assert_eq!(editor.document.accepted().project, before);
        });
        let layout = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
        let end = layout.image.center() + egui::vec2(80., 50.);
        let source_end = layout.source_point(end);
        pointer(&mut harness, end, false);
        let accepted = harness.read(|editor| {
            assert_ne!(editor.document.accepted().project, before);
            let mask = accepted_mask(editor);
            let AdjustmentLayerCoverage::Linear { start, end } = mask else {
                unreachable!()
            };
            assert_eq!(end, source_anchor);
            assert!((start.0[0] - f64::from(source_end.x)).abs() < 1e-3);
            assert!((start.0[1] - f64::from(source_end.y)).abs() < 1e-3);
            mask
        });
        harness.key_press(egui::Key::F);
        harness.step();
        harness.update(|editor| host::App::photo_fullscreen_changed(editor, false));
        harness.step();
        harness.read(|editor| assert!(editor.fullscreen.is_none()));
        harness.read(|editor| {
            assert!(editor.masking() && !editor.creating_mask() && !editor.mask_dragging());
            assert_eq!(accepted_mask(editor), accepted);
        });
    });
}
