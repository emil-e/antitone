use super::*;
use crate::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    editor::history::Direction,
    geometry::SourcePoint,
    project::{AdjustmentLayerId, AdjustmentLayers},
};

pub(super) fn layers(editor: &Editor) -> AdjustmentLayers {
    editor
        .document
        .accepted()
        .project
        .photo(editor.document.view().id().unwrap())
        .unwrap()
        .adjustment_layers
        .clone()
        .unwrap_or_default()
}

fn header_label(harness: &Harness<'_, Editor>) -> String {
    harness
        .query_all_by_role(egui::accesskit::Role::Button)
        .filter_map(|node| node.accesskit_node().label())
        .find(|label| label == "Layers" || label.starts_with("Layers: "))
        .expect("Layers section header")
}

pub(super) fn show_layers(harness: &mut Harness<'_, Editor>) {
    harness.try_run_realtime().unwrap();
    if harness.read(|editor| editor.inspector_tab != crate::editor::ui::InspectorTab::Photo) {
        stage(harness, "Photo");
    }
    if harness
        .get_by_label(&header_label(harness))
        .accesskit_node()
        .data()
        .is_expanded()
        == Some(false)
    {
        harness.get_by_label(&header_label(harness)).scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_label(&header_label(harness)).click();
        harness.step();
        harness.try_run_realtime().unwrap();
    }
}

pub(super) fn install_layers(editor: &mut Editor) -> [AdjustmentLayerId; 2] {
    let source = editor.document.view().id().unwrap();
    let area = editor.document.view().loaded().unwrap().area();
    let mut layers = AdjustmentLayers::default();
    let adjustment = AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([area.x as f64, area.y as f64]),
            end: SourcePoint([(area.x + area.width) as f64, (area.y + area.height) as f64]),
        },
        grade: GradeSettings::default(),
        enabled: true,
        invert: false,
        strength: 1.,
    };
    let sky = layers.add("Sky".into(), adjustment).unwrap();
    let ground = layers
        .add(
            "Foreground".into(),
            AdjustmentLayer {
                mask: AdjustmentLayerCoverage::Radial {
                    center: SourcePoint([
                        area.x as f64 + area.width as f64 * 0.5,
                        area.y as f64 + area.height as f64 * 0.5,
                    ]),
                    radii: [area.width as f64 * 0.35, area.height as f64 * 0.25],
                    angle: 0.3,
                    feather: 0.8,
                },
                ..adjustment
            },
        )
        .unwrap();
    editor
        .document
        .fixture()
        .project
        .photo_mut(source)
        .unwrap()
        .adjustment_layers = Some(layers);
    editor.document.accepted().seed_fixture_ids(source);

    editor.select_adjustment_layer(super::super::adjustment_layers::Target::Layer(sky));
    prepare_positive(editor).unwrap();
    [sky, ground]
}

pub(super) fn click(harness: &mut Harness<'_, Editor>, name: &str) {
    let name = if name == "Layers" {
        header_label(harness)
    } else {
        name.into()
    };
    harness.get_by_label(&name).scroll_to_me();
    harness.try_run_realtime().unwrap();
    harness.get_by_label(&name).click();
    harness.step();
    harness.try_run_realtime().unwrap();
}

fn pending_exposure(harness: &mut Harness<'_, Editor>, text: &str) {
    let input = harness.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure");
    input.scroll_to_me();
    harness.try_run_realtime().unwrap();
    let input = harness.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure");
    input.click();
    harness.step();
    harness.event(egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    harness.event(egui::Event::Text(text.into()));
    harness.step();
}

fn delete_selected(harness: &mut Harness<'_, Editor>) {
    let name = harness.read(|editor| {
        let super::super::adjustment_layers::Target::Layer(id) = editor.adjustment_layer_target()
        else {
            panic!("select a layer");
        };
        layers(editor)
            .records()
            .iter()
            .find(|record| record.id == id)
            .unwrap()
            .name
            .clone()
    });
    click(harness, &name);
    harness.event(egui::Event::Key {
        key: egui::Key::Delete,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.try_run_realtime().unwrap();
    click(harness, "Delete layer");
}

#[test]
fn photographic_rows_keep_their_ranges_and_reset_only_the_edited_value() {
    type SetValue = fn(&mut GradeSettings, f64);
    let cases: [(&str, [f64; 2], f64, SetValue); 9] = [
        ("Contrast", [0.4, 2.], 1., |p, v| p.contrast.amount = v),
        ("Pivot", [0.01, 1.], 0.18, |p, v| p.contrast.pivot = v),
        ("Toe", [-1., 1.], 0., |p, v| p.contrast.toe = v),
        ("Shoulder", [-1., 1.], 0., |p, v| p.contrast.shoulder = v),
        ("Preserve", [0., 1.], 0., |p, v| {
            p.contrast.preserve_colour = v
        }),
        ("Saturation", [0., 2.], 1., |p, v| p.saturation.amount = v),
        ("Vibrance", [-1., 1.], 0., |p, v| p.saturation.vibrance = v),
        ("Shadows", [-1., 1.], 0., |p, v| p.dynamic_range.shadows = v),
        ("Highlights", [-1., 1.], 0., |p, v| {
            p.dynamic_range.highlights = v
        }),
    ];
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        show_layers(&mut harness);
        workflow::enter_numeric(&mut harness, "Exposure", "0.625");
        for (label, bounds, default, set) in cases {
            for value in bounds {
                let mut expected = harness.read(|editor| editor.photo_settings());
                set(&mut expected, value);
                workflow::enter_numeric(&mut harness, label, &value.to_string());
                harness.read(|editor| assert_eq!(editor.photo_settings(), expected));
            }
            let slider = harness.get_by_role_and_label(egui::accesskit::Role::Slider, label);
            assert_eq!(slider.accesskit_node().min_numeric_value(), Some(bounds[0]));
            assert_eq!(slider.accesskit_node().max_numeric_value(), Some(bounds[1]));
            let mut expected = harness.read(|editor| editor.photo_settings());
            set(&mut expected, default);
            let number = egui::accesskit::Role::SpinButton;
            harness.get_by_role_and_label(number, label).scroll_to_me();
            harness.try_run_realtime().unwrap();
            harness
                .get_by_role_and_label(number, label)
                .click_secondary();
            harness.try_run_realtime().unwrap();
            harness.get_by_label("Reset to default").click();
            harness.step();
            harness.read(|editor| assert_eq!(editor.photo_settings(), expected));
        }
        harness.event(egui::Event::PointerGone);
        workflow::wait_settled(&mut harness);
        save_capture(&harness.render().unwrap(), "photo-colourfulness");
    });
}

#[test]
fn dynamic_range_edits_and_resets_stay_with_their_layer_or_project() {
    use crate::grade::DynamicRange;
    use workflow::{enter_numeric, wait_settled};

    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        click(&mut harness, "Sky");

        enter_numeric(&mut harness, "Shadows", "0.1875");
        enter_numeric(&mut harness, "Highlights", "-0.28125");
        enter_numeric(&mut harness, "Exposure", "-0.5");
        wait_settled(&mut harness);
        let sky = harness.read(|editor| {
            let layers = layers(editor);
            let sky = layers.records()[0].adjustment.grade;
            assert_eq!(
                sky.dynamic_range,
                DynamicRange {
                    shadows: 0.1875,
                    highlights: -0.28125
                }
            );
            assert_eq!(sky.exposure, -0.5);
            assert_eq!(sky.contrast, Default::default());
            assert_eq!(
                layers.records()[1].adjustment.grade,
                GradeSettings::default()
            );
            assert_eq!(
                editor.document.accepted().project.grade.dynamic_range,
                DynamicRange::default()
            );
            sky
        });

        let highlights = harness.get_by_role_and_label(egui::accesskit::Role::Slider, "Highlights");
        assert_eq!(highlights.accesskit_node().numeric_value(), Some(-0.28125));
        click(&mut harness, "Dynamic Range");
        stage(&mut harness, "Project");
        enter_numeric(&mut harness, "Shadows", "-0.15625");
        enter_numeric(&mut harness, "Highlights", "0.09375");
        enter_numeric(&mut harness, "Exposure", "-0.25");
        wait_settled(&mut harness);
        let project = harness.read(|editor| {
            let grade = editor.document.accepted().project.grade;
            assert_eq!(
                grade.dynamic_range,
                DynamicRange {
                    shadows: -0.15625,
                    highlights: 0.09375
                }
            );
            assert_eq!(grade.exposure, -0.25);
            assert_eq!(grade.contrast, Default::default());
            assert_eq!(layers(editor).records()[0].adjustment.grade, sky);
            grade
        });
        click(&mut harness, "Reset Tone");
        harness.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.grade,
                GradeSettings {
                    exposure: 0.,
                    ..project
                }
            );
        });

        stage(&mut harness, "Photo");
        assert!(
            harness
                .query_by_role_and_label(egui::accesskit::Role::SpinButton, "Shadows")
                .is_none()
        );
        click(&mut harness, "Reset Dynamic Range");
        harness.read(|editor| {
            let layers = layers(editor);
            assert_eq!(
                layers.records()[0].adjustment.grade,
                GradeSettings {
                    dynamic_range: Default::default(),
                    ..sky
                }
            );
            assert_eq!(
                layers.records()[1].adjustment.grade,
                GradeSettings::default()
            );
            assert_eq!(
                editor.document.accepted().project.grade.dynamic_range,
                project.dynamic_range
            );
        });
    });
}

#[test]
fn default_global_is_an_ordinary_layer_and_new_layers_target_the_shared_controls() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        show_layers(&mut harness);
        harness.read(|editor| {
            let layers = layers(editor);
            assert_eq!(layers.records().len(), 1);
            assert_eq!(
                layers.records()[0].adjustment.mask,
                AdjustmentLayerCoverage::Global {}
            );
        });
        harness.get_by_label("Layers: Global");
        workflow::enter_numeric(&mut harness, "Exposure", "0.5");
        click(&mut harness, "Add global");
        harness.get_by_label("Layers: Global 2");
        workflow::enter_numeric(&mut harness, "Exposure", "-0.25");
        click(&mut harness, "Global");
        harness.read(|editor| {
            assert_eq!(editor.photo_settings().exposure, 0.5);
            let layers = layers(editor);
            assert_eq!(layers.records()[0].adjustment.grade.exposure, 0.5);
            assert_eq!(layers.records()[1].adjustment.grade.exposure, -0.25);
        });
        click(&mut harness, "Enable Global");
        harness.read(|editor| assert!(!layers(editor).records()[0].adjustment.enabled));
        delete_selected(&mut harness);
        harness.read(|editor| {
            let layers = layers(editor);
            assert_eq!(layers.records().len(), 1);
            assert_eq!(layers.records()[0].name, "Global 2");
            assert_eq!(editor.photo_settings().exposure, -0.25);
        });
        let selected = harness.read(Editor::adjustment_layer_target);
        for redo in [false, true] {
            let modifiers = if redo {
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
            } else {
                egui::Modifiers::COMMAND
            };
            harness.key_press_modifiers(modifiers, egui::Key::Z);
            harness.step();
            wait_for(&mut harness, |editor| !editor.interaction_blocked());
            harness.read(|editor| {
                assert_eq!(layers(editor).records().len(), if redo { 1 } else { 2 });
                assert_eq!(editor.adjustment_layer_target(), selected);
                assert_eq!(editor.photo_settings().exposure, -0.25);
            });
            harness.get_by_label("Layers: Global 2");
        }
    });
}

#[test]
fn selected_layer_controls_and_resets_preserve_other_layers() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        for (size, width) in [
            (egui::vec2(1100., 800.), 315.),
            (egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut harness, size, width);
            click(&mut harness, "Sky");
            workflow::enter_numeric(&mut harness, "Exposure", "1.125");
            click(&mut harness, "Foreground");
            harness.read(|editor| {
                assert_eq!(layers(editor).records()[0].adjustment.grade.exposure, 1.125)
            });
            let title = harness.get_by_label("Layers: Foreground").rect();
            let row = harness.get_by_label("Foreground").rect();
            let invert = harness.get_by_label("Invert mask").rect();
            let overlay = harness.get_by_label("Mask overlay").rect();
            assert!(row.left() > title.left());
            assert!((invert.left() - row.left()).abs() < 0.5);
            let slider = egui::accesskit::Role::Slider;
            let exposure = harness.get_by_role_and_label(slider, "Exposure").rect();
            for name in ["Strength", "Feather"] {
                let track = harness.get_by_role_and_label(slider, name).rect();
                assert!((track.left() - exposure.left()).abs() < 0.5);
            }
            assert!(invert.right() <= overlay.left());
            assert!(invert.y_range().contains(overlay.center().y));
            click(&mut harness, "Invert mask");
            harness.read(|editor| {
                let layers = layers(editor);
                assert!(!layers.records()[0].adjustment.invert);
                assert!(layers.records()[1].adjustment.invert);
            });
            click(&mut harness, "Invert mask");
            workflow::enter_numeric(&mut harness, "Exposure", "-0.75");
            click(&mut harness, "Reset Tone");
            harness.read(|editor| {
                let layers = layers(editor);
                assert_eq!(layers.records()[1].adjustment.grade.exposure, 0.);
                assert_eq!(layers.records()[0].adjustment.grade.exposure, 1.125);
            });
            workflow::enter_numeric(&mut harness, "Exposure", "0.25");
            click(&mut harness, "Enable Foreground");
            for name in ["Exposure", "Strength", "Feather"] {
                assert!(
                    harness
                        .get_by_role_and_label(egui::accesskit::Role::SpinButton, name)
                        .accesskit_node()
                        .is_disabled()
                );
            }
            assert!(
                harness
                    .get_by_label("Invert mask")
                    .accesskit_node()
                    .is_disabled()
            );
            assert!(
                !harness
                    .get_by_label("Enable Foreground")
                    .accesskit_node()
                    .is_disabled()
            );
            harness.read(|editor| {
                let layer = layers(editor).records()[1].adjustment;
                assert!(!layer.enabled);
                assert_eq!(layer.grade.exposure, 0.25);
                assert_eq!(layers(editor).records()[0].adjustment.grade.exposure, 1.125);
            });
            click(&mut harness, "Enable Foreground");
            assert!(
                !harness
                    .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                    .accesskit_node()
                    .is_disabled()
            );
            click(&mut harness, "Sky");
            click(&mut harness, "Reset Tone");
            harness.get_by_label(&header_label(&harness)).scroll_to_me();
            harness.try_run_realtime().unwrap();
            workflow::wait_settled(&mut harness);
            let capture = harness.render().unwrap();
            save_capture(
                &capture,
                if width == 315. {
                    "adjustment-layers-normal"
                } else {
                    "adjustment-layers-narrow"
                },
            );
        }
    });
}

#[test]
fn adding_a_layer_with_a_focused_number_does_not_transfer_the_old_value() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        let [sky, _] = harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        click(&mut harness, "Sky");
        workflow::enter_numeric(&mut harness, "Exposure", "0.375");
        pending_exposure(&mut harness, "0.625");
        assert!(harness.ctx.text_edit_focused());

        click(&mut harness, "Add global");
        let sky_exposure = harness.read(|editor| {
            use super::super::adjustment_layers::Target;
            let Target::Layer(new) = editor.adjustment_layer_target() else {
                panic!("the new layer should be selected");
            };
            let layers = layers(editor);
            let sky_index = layers
                .records()
                .iter()
                .position(|row| row.id == sky)
                .unwrap();
            let outgoing = &layers.records()[sky_index];
            let created = &layers.records()[sky_index + 1];
            assert_ne!(new, sky);
            assert_eq!(created.id, new);
            assert_eq!(created.adjustment.grade.exposure, 0.);
            let exposure = outgoing.adjustment.grade.exposure;
            assert_eq!(exposure, 0.375);
            exposure
        });

        let after = harness.read(|editor| editor.document.accepted().project.clone());
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.step();
        harness.read(|editor| {
            let layers = layers(editor);
            assert_eq!(
                layers.records().len(),
                2,
                "undo removes the added layer first"
            );
            assert_eq!(layers.records()[0].id, sky);
            assert_eq!(layers.records()[0].adjustment.grade.exposure, sky_exposure);
        });
        harness.key_press_modifiers(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::Z,
        );
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.accepted().project, after));
    });
}

#[test]
fn visual_order_is_bottom_to_top_and_creation_inserts_above_the_selected_layer() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        let ids = harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        click(&mut harness, "Sky");
        click(&mut harness, "Add global");
        harness.read(|editor| {
            let layers = layers(editor);
            assert_eq!(
                layers
                    .records()
                    .iter()
                    .map(|record| record.id)
                    .collect::<Vec<_>>(),
                vec![ids[0], AdjustmentLayerId(3), ids[1]]
            );
        });
        harness.get_by_label("Foreground").scroll_to_me();
        harness.try_run_realtime().unwrap();
        assert!(
            harness.get_by_label("Foreground").rect().center().y
                < harness.get_by_label("Global 3").rect().center().y
        );
        assert!(
            harness.get_by_label("Global 3").rect().center().y
                < harness.get_by_label("Sky").rect().center().y
        );
        let from = harness.get_by_label("Global 3").rect().center();
        let row = harness.get_by_label("Foreground").rect();
        let to = egui::pos2(row.center().x, row.top() + 2.);
        harness.hover_at(from);
        harness.event(egui::Event::PointerButton {
            pos: from,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.hover_at(to);
        harness.step();
        harness.event(egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            let layers = layers(editor);
            assert_eq!(
                layers
                    .records()
                    .iter()
                    .map(|record| record.id)
                    .collect::<Vec<_>>(),
                vec![ids[0], ids[1], AdjustmentLayerId(3)]
            );
            assert_eq!(
                editor.adjustment_layer_target(),
                super::super::adjustment_layers::Target::Layer(AdjustmentLayerId(3))
            );
        });
    });
}

#[test]
fn zero_strength_greys_out_ineffective_controls_but_can_be_restored() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        click(&mut harness, "Foreground");
        let settings = harness.read(|editor| editor.photo_settings());
        workflow::enter_numeric(&mut harness, "Strength", "0");
        harness.try_run_realtime().unwrap();
        for name in [
            "Exposure",
            "Shadows",
            "Highlights",
            "Contrast",
            "Toe",
            "Shoulder",
            "Saturation",
            "Feather",
        ] {
            assert!(
                harness
                    .get_by_role_and_label(egui::accesskit::Role::SpinButton, name)
                    .accesskit_node()
                    .is_disabled()
            );
        }
        assert!(
            harness
                .get_by_label("Invert mask")
                .accesskit_node()
                .is_disabled()
        );
        assert!(
            !harness
                .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Strength")
                .accesskit_node()
                .is_disabled()
        );
        harness.read(|editor| {
            let layer = layers(editor).records()[1].adjustment;
            assert!(layer.enabled);
            assert_eq!(layer.strength, 0.);
            assert_eq!(layer.grade, settings);
        });
        workflow::enter_numeric(&mut harness, "Strength", "0.5");
        harness.try_run_realtime().unwrap();
        assert!(
            !harness
                .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .accesskit_node()
                .is_disabled()
        );
        harness.read(|editor| {
            let layer = layers(editor).records()[1].adjustment;
            assert_eq!(layer.strength, 0.5);
            assert_eq!(layer.grade, settings);
        });
    });
}

#[test]
fn an_empty_stack_disables_grading_and_can_be_repopulated_without_a_privileged_base() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        show_layers(&mut harness);
        delete_selected(&mut harness);
        harness.read(|editor| {
            assert!(layers(editor).records().is_empty());
            assert_eq!(
                editor.adjustment_layer_target(),
                super::super::adjustment_layers::Target::None
            );
        });
        harness.get_by_label("Layers");
        assert!(
            harness
                .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .accesskit_node()
                .is_disabled()
        );
        click(&mut harness, "Add global");
        harness.read(|editor| {
            let layers = layers(editor);
            assert_eq!(layers.records().len(), 1);
            assert_eq!(layers.records()[0].id, AdjustmentLayerId(2));
        });
        assert!(
            !harness
                .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .accesskit_node()
                .is_disabled()
        );
    });
}

#[test]
fn collapsing_layers_does_not_retarget_controls_or_hide_the_target_indicator() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        let ids = harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        click(&mut harness, "Sky");
        click(&mut harness, "Layers");
        assert_eq!(harness.query_all_by_label("Sky").count(), 0);
        let title = harness.get_by_label("Layers: Sky").rect();
        for name in ["Add global", "Add linear", "Add radial"] {
            let button = harness.get_by_label(name).rect();
            assert!(title.right() <= button.left());
            assert!(title.y_range().contains(button.center().y));
        }
        workflow::enter_numeric(&mut harness, "Exposure", "0.75");
        harness.read(|editor| {
            assert_eq!(
                editor.adjustment_layer_target(),
                super::super::adjustment_layers::Target::Layer(ids[0])
            );
            assert_eq!(layers(editor).records()[0].adjustment.grade.exposure, 0.75);
            assert_eq!(layers(editor).records()[1].adjustment.grade.exposure, 0.);
        });

        click(&mut harness, "Add global");
        assert_eq!(
            harness
                .get_by_label("Layers: Global 3")
                .accesskit_node()
                .data()
                .is_expanded(),
            Some(false),
        );
    });
}

fn begin_rename(harness: &mut Harness<'_, Editor>, name: &str) {
    click(harness, name);
    // Separate the selection click from the double-click gesture.
    harness.run_steps(40);
    let point = harness.get_by_label(name).rect().center();
    for _ in 0..2 {
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
        }
    }
    harness.try_run_realtime().unwrap();
    assert!(harness.ctx.text_edit_focused());
}

#[test]
fn a_blank_layer_name_has_a_label_and_does_not_change_the_grade() {
    workflow::calibrated_workflow(|mut harness, _, _| {
        let id = harness.update(|editor| install_layers(editor)[0]);
        show_layers(&mut harness);
        begin_rename(&mut harness, "Sky");
        let before = harness.read(|editor| {
            let source = editor.document.view().id().unwrap();
            editor
                .document
                .accepted()
                .project
                .photo(source)
                .unwrap()
                .grade_snapshot()
        });
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.key_press(egui::Key::Backspace);
        harness.step();
        harness.key_press(egui::Key::Enter);
        harness.step();
        harness.try_run_realtime().unwrap();
        assert!(harness.query_by_label("Unnamed layer").is_some());
        assert_eq!(header_label(&harness), "Layers: Unnamed layer");
        harness.read(|editor| {
            let source = editor.document.view().id().unwrap();
            let document = editor.document.accepted();
            let source = document.project.photo(source).unwrap();
            assert_eq!(source.grade_snapshot(), before);
            assert_eq!(
                source
                    .adjustment_layers
                    .as_ref()
                    .unwrap()
                    .get(id)
                    .unwrap()
                    .name,
                ""
            );
        });
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.step();
        harness.try_run_realtime().unwrap();
        assert_eq!(header_label(&harness), "Layers: Sky");
    });
}

#[test]
fn inline_rename_commits_before_selection_and_escape_preserves_the_accepted_name() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        let ids = harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        begin_rename(&mut harness, "Sky");
        harness.event(egui::Event::Text(" renamed".into()));
        harness.step();
        click(&mut harness, "Foreground");
        let accepted = harness.read(|editor| layers(editor).records()[0].name.clone());
        assert!(accepted.contains("renamed"));
        harness.read(|editor| {
            assert_eq!(
                editor.adjustment_layer_target(),
                super::super::adjustment_layers::Target::Layer(ids[1])
            )
        });
        begin_rename(&mut harness, &accepted);
        harness.event(egui::Event::Text(" discarded".into()));
        harness.step();
        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| assert_eq!(layers(editor).records()[0].name, accepted));
    });
}

#[test]
fn starting_crop_commits_layer_rename_through_ordinary_focus_loss() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        let ids = harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        begin_rename(&mut harness, "Sky");
        harness.event(egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        });
        harness.event(egui::Event::Text("Renamed sky".into()));
        harness.step();
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        assert_eq!(
            harness.read(|editor| layers(editor).records()[0].name.clone()),
            "Sky"
        );

        click(&mut harness, "Crop & straighten");
        harness.read(|editor| {
            assert!(editor.cropping());
            assert_eq!(
                editor.adjustment_layer_target(),
                super::super::adjustment_layers::Target::Layer(ids[0]),
            );
            let mut expected = before;
            let source = expected
                .photo_mut(editor.document.view().id().unwrap())
                .unwrap();
            let layers = source.adjustment_layers.as_mut().unwrap();
            layers
                .rename(layers.records()[0].id, "Renamed sky".into())
                .unwrap();
            assert_eq!(editor.document.accepted().project, expected);
        });
    });
}

#[test]
fn delete_follows_layer_and_filmstrip_focus() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        let photo = harness.read(|editor| {
            let source = editor.document.view().id().unwrap();
            editor
                .document
                .accepted()
                .capture_path(source)
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        });
        click(&mut harness, "Sky");
        let (before, layer) = harness.read(|editor| {
            (
                editor.document.accepted().project.clone(),
                editor.adjustment_layer_target(),
            )
        });

        harness.key_press(egui::Key::Backspace);
        harness.step();
        harness.get_by_label("Delete layer");
        click(&mut harness, "Cancel");

        click(&mut harness, "Sky");
        assert!(harness.get_by_label("Sky").is_focused());
        harness.get_by_label(&photo).click();
        harness.step();
        assert!(harness.get_by_label(&photo).is_focused());
        harness.key_press(egui::Key::Delete);
        harness.step();
        harness.get_by_label("Remove photos");
        click(&mut harness, "Cancel");

        harness.key_press(egui::Key::Escape);
        harness.step();
        assert!(!harness.ctx.egui_wants_keyboard_input());
        harness.key_press(egui::Key::Delete);
        harness.step();
        harness.read(|editor| {
            assert!(!editor.dialogs.is_open());
            assert_eq!(editor.adjustment_layer_target(), layer);
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

#[test]
fn an_inactive_layer_list_cannot_reorder_or_change_the_stack() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        click(&mut harness, "Sky");
        let before = harness.read(layers);
        let selected = harness.read(|editor| editor.adjustment_layer_target());
        let from = harness.get_by_label("Sky").rect().center();
        let to = harness.get_by_label("Foreground").rect().center() - egui::vec2(0., 5.);
        super::masks::hold_drag(&mut harness, from, to);

        harness.update(|editor| editor.inspector_tab = crate::editor::ui::InspectorTab::Conversion);
        harness.step();
        assert!(harness.query_by_label("Foreground").is_none());
        super::masks::pointer(&mut harness, to, false);
        harness.key_press(egui::Key::Delete);
        harness.step();
        harness.read(|editor| {
            assert!(!editor.dialogs.is_open());
            assert_eq!(
                editor.inspector_tab,
                crate::editor::ui::InspectorTab::Conversion
            );
            assert_eq!(editor.adjustment_layer_target(), selected);
            assert_eq!(layers(editor), before);
        });
    });
}

#[test]
fn held_layer_drag_survives_a_hidden_list_but_not_a_photo_change() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        let [sky, foreground] = harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        harness.get_by_label("Sky").scroll_to_me();
        harness.try_run_realtime().unwrap();
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        let active = harness.read(|editor| editor.document.view().id());
        let before_undo = harness.read(|editor| editor.history_label(Direction::Undo));
        let from = harness.get_by_label("Sky").rect().center();
        let to = harness.get_by_label("Foreground").rect().center() - egui::vec2(0., 5.);

        super::masks::hold_drag(&mut harness, from, to);
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        harness.update(|editor| editor.inspector_tab = crate::editor::ui::InspectorTab::Conversion);
        harness.step();
        assert_eq!(harness.query_all_by_label("Foreground").count(), 0);
        harness.update(|editor| editor.inspector_tab = crate::editor::ui::InspectorTab::Photo);
        harness.step();
        let to = harness.get_by_label("Foreground").rect().center() - egui::vec2(0., 5.);
        harness.hover_at(to);
        harness.step();
        super::masks::pointer(&mut harness, to, false);
        harness.read(|editor| {
            let order: Vec<_> = layers(editor)
                .records()
                .iter()
                .map(|record| record.id)
                .collect();
            assert_eq!(order, [foreground, sky]);
            assert_eq!(
                editor.history_label(Direction::Undo),
                Some("Adjustment layers")
            );
        });
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.step();
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(Direction::Undo), before_undo);
        });

        let from = harness.get_by_label("Sky").rect().center();
        let to = harness.get_by_label("Foreground").rect().center() - egui::vec2(0., 5.);
        super::masks::hold_drag(&mut harness, from, to);
        harness.key_press(egui::Key::ArrowLeft);
        harness.step();
        harness.read(|editor| assert_ne!(editor.document.view().id(), active));
        harness.key_press(egui::Key::ArrowRight);
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.view().id(), active));
        show_layers(&mut harness);
        let to = harness.get_by_label("Foreground").rect().center() - egui::vec2(0., 5.);
        harness.hover_at(to);
        harness.step();
        super::masks::pointer(&mut harness, to, false);
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn row_drag_escape_and_outside_release_preserve_order_and_canvas_state() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        for escape in [false, true] {
            let before = harness.read(|editor| {
                (
                    editor.document.accepted().project.clone(),
                    editor.document.view().viewport(),
                )
            });
            let from = harness.get_by_label("Sky").rect().center();
            let outside = harness.read(|editor| editor.canvas_layout().unwrap().0.canvas.center());
            harness.hover_at(from);
            harness.event(egui::Event::PointerButton {
                pos: from,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
            harness.hover_at(outside);
            harness.step();
            let release = if escape {
                harness.key_press(egui::Key::Escape);
                harness.step();
                let target =
                    harness.get_by_label("Foreground").rect().center() - egui::vec2(0., 5.);
                harness.hover_at(target);
                harness.step();
                target
            } else {
                outside
            };
            harness.event(egui::Event::PointerButton {
                pos: release,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
            harness.try_run_realtime().unwrap();
            harness.read(|editor| {
                assert_eq!(
                    (
                        editor.document.accepted().project.clone(),
                        editor.document.view().viewport()
                    ),
                    before
                );
                assert!(editor.mask_preview_geometry().is_none());
            });
        }
    });
}

#[test]
fn deletion_confirmation_can_cancel_and_text_input_owns_delete() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        click(&mut harness, "Sky");
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        harness.key_press(egui::Key::Delete);
        harness.step();
        harness.get_by_label("Delete layer");
        click(&mut harness, "Cancel");
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        pending_exposure(&mut harness, "1.25");
        harness.key_press(egui::Key::Delete);
        harness.step();
        harness.read(|editor| assert!(!editor.dialogs.is_open()));
        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn source_switch_keeps_completed_edits_on_the_outgoing_layer_and_retires_private_text() {
    for complete in [false, true] {
        workflow::calibrated_workflow(|mut harness, _, _directory| {
            harness.update(install_layers);
            harness.step();
            show_layers(&mut harness);
            click(&mut harness, "Sky");
            let (outgoing, outgoing_grade, other, other_grade) = harness.read(|editor| {
                let outgoing = editor.document.view().id().unwrap();
                let project = &editor.document.accepted().project;
                let other = project
                    .photo_ids()
                    .find(|id| {
                        project.photo(*id).unwrap().source.file_name().unwrap() == "patches.dng"
                    })
                    .unwrap();
                (
                    outgoing,
                    project.photo(outgoing).unwrap().grade_snapshot(),
                    other,
                    project.photo(other).unwrap().grade_snapshot(),
                )
            });
            let layer = harness.read(|editor| {
                let document = editor.document.accepted();
                let layers = document
                    .project
                    .photo(outgoing)
                    .unwrap()
                    .adjustment_layers
                    .as_ref()
                    .unwrap();
                let index = layers
                    .records()
                    .iter()
                    .position(|record| record.name == "Sky")
                    .unwrap();
                assert_eq!(
                    editor.adjustment_layer_target(),
                    crate::editor::adjustment_layers::Target::Layer(layers.records()[index].id)
                );
                index
            });
            let mut expected = outgoing_grade.layers().to_vec();
            expected[layer].grade.exposure = 0.875;
            let expected = GradingSnapshot::new(expected).unwrap();
            let old_undo =
                harness.read(|editor| editor.history_label(super::super::history::Direction::Undo));
            pending_exposure(&mut harness, "0.875");
            if complete {
                harness.key_press(egui::Key::Enter);
                harness.step();
            }
            harness.get_by_label("patches.dng").click();
            harness.step();
            wait_for(&mut harness, |editor| {
                editor.document.view().id() == Some(other) && !editor.interaction_blocked()
            });
            let accepted = harness.read(|editor| {
                let project = &editor.document.accepted().project;
                let outgoing_now = project.photo(outgoing).unwrap().grade_snapshot();
                if complete {
                    assert_eq!(outgoing_now, expected);
                } else {
                    assert_eq!(outgoing_now, outgoing_grade);
                }
                let changed = outgoing_now != outgoing_grade;
                if !changed {
                    assert_eq!(
                        editor.history_label(super::super::history::Direction::Undo),
                        old_undo
                    );
                }
                assert_eq!(project.photo(other).unwrap().grade_snapshot(), other_grade);
                assert_eq!(
                    editor.photo_settings(),
                    editor.selected_adjustment_layer_settings().unwrap()
                );
                assert!(!editor.editing());
                changed
            });
            if !accepted {
                return;
            }
            harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
            harness.step();
            wait_for(&mut harness, |editor| !editor.interaction_blocked());
            harness.read(|editor| {
                assert_eq!(editor.document.view().id(), Some(outgoing));
                let project = &editor.document.accepted().project;
                assert_eq!(
                    project.photo(outgoing).unwrap().grade_snapshot(),
                    outgoing_grade
                );
                assert_eq!(project.photo(other).unwrap().grade_snapshot(), other_grade);
            });
        });
    }
}

#[test]
fn stale_deletion_confirmation_cannot_remove_a_changed_layer() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        click(&mut harness, "Sky");
        harness.key_press(egui::Key::Delete);
        harness.step();
        harness.get_by_label("Delete layer");
        // A captured confirmation must not authorize a later accepted record.
        harness.update(|editor| {
            editor
                .edit_adjustment_layers(|layers| {
                    layers
                        .rename(layers.records()[0].id, "Changed while confirming".into())
                        .unwrap();
                    Ok(())
                })
                .unwrap()
        });
        let changed = harness.read(|editor| editor.document.accepted().project.clone());
        click(&mut harness, "Delete layer");
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().project, changed);
            assert!(!editor.dialogs.is_open());
            assert!(editor.status.get().contains("deletion cancelled"));
        });
    });
}

#[test]
fn white_balance_picker_targets_masked_partial_strength_layers() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(|editor| {
            install_layers(editor);
            editor
                .edit_adjustment_layers(|layers| {
                    let ids: Vec<_> = layers.records().iter().map(|record| record.id).collect();
                    for id in ids {
                        layers.edit(id, |layer| {
                            layer.strength = 0.4;
                            layer.invert = true;
                        })?;
                    }
                    Ok(())
                })
                .unwrap();
        });
        harness.step();
        show_layers(&mut harness);
        for label in ["Sky", "Foreground"] {
            click(&mut harness, label);
            let picker = harness.get_by_label("Pick neutral for white balance");
            picker.scroll_to_me();
            harness.try_run_realtime().unwrap();
            assert!(
                !harness
                    .get_by_label("Pick neutral for white balance")
                    .accesskit_node()
                    .is_disabled()
            );
        }
    });
}

pub(super) fn canvas_handles(harness: &Harness<'_, Editor>) -> usize {
    let canvas = harness.read(|editor| editor.canvas_layout().unwrap().0.canvas);
    harness
        .inner
        .output()
        .shapes
        .iter()
        .filter(|shape| shape.clip_rect == canvas && matches!(shape.shape, egui::Shape::Circle(_)))
        .count()
}

pub(super) fn mask_center(editor: &Editor, mask: AdjustmentLayerCoverage) -> egui::Pos2 {
    let point = match mask {
        AdjustmentLayerCoverage::Linear { start, end } => {
            SourcePoint([(start.0[0] + end.0[0]) / 2., (start.0[1] + end.0[1]) / 2.])
        }
        AdjustmentLayerCoverage::Radial { center, .. } => center,
        _ => panic!("gradient"),
    };
    let layout = editor.canvas_layout().unwrap().0;
    layout.screen_frame_point(layout.composition.source_to_frame(point))
}

#[test]
fn collapsed_layers_keep_the_edited_mask_visible_through_grading_and_refinement() {
    workflow::calibrated_workflow(|mut harness, _, _| {
        harness.update(install_layers);
        harness.step();
        show_layers(&mut harness);
        for (index, name) in ["Sky", "Foreground"].into_iter().enumerate() {
            click(&mut harness, &format!("Edit {name}"));
            if !harness.read(|editor| editor.document.viewer.visit.panel.layers.show_coverage()) {
                click(&mut harness, "Mask overlay");
            }
            click(&mut harness, "Layers");
            assert!(canvas_handles(&harness) > 0);
            let before = harness.read(layers);

            let slider = egui::accesskit::Role::Slider;
            scroll_to_control(&mut harness, slider, "Exposure");
            let track = harness.get_by_role_and_label(slider, "Exposure").rect();
            let start = track.center();
            let end = start + egui::vec2(track.width() * 0.2, 0.);
            super::masks::hold_drag(&mut harness, start, end);
            assert!(
                canvas_handles(&harness) > 0,
                "grading keeps mask handles visible"
            );
            super::masks::pointer(&mut harness, end, false);
            let graded = harness.read(layers);
            assert_ne!(
                graded.records()[index].adjustment.grade.exposure,
                before.records()[index].adjustment.grade.exposure
            );
            assert_eq!(graded.records()[1 - index], before.records()[1 - index]);
            assert_eq!(
                graded.records()[index].adjustment.mask,
                before.records()[index].adjustment.mask
            );

            let point =
                harness.read(|editor| mask_center(editor, graded.records()[index].adjustment.mask));
            drag(&mut harness, point, point + egui::vec2(18., 12.));
            harness.read(|editor| {
                assert!(editor.masking() && !editor.mask_dragging());
                let refined = layers(editor);
                assert_ne!(
                    refined.records()[index].adjustment.mask,
                    graded.records()[index].adjustment.mask
                );
                assert_eq!(
                    refined.records()[index].adjustment.grade,
                    graded.records()[index].adjustment.grade
                );
                assert_eq!(refined.records()[1 - index], graded.records()[1 - index]);
            });
            click(&mut harness, "Layers");
            assert!(canvas_handles(&harness) > 0);
            harness
                .read(|editor| assert!(editor.document.viewer.visit.panel.layers.show_coverage()));
        }
    });
}

#[test]
fn collapsed_layers_keep_active_gradient_creation_visible_until_release() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        for name in ["Add linear", "Add radial"] {
            show_layers(&mut harness);
            let before = harness.read(|editor| layers(editor).records().len());
            click(&mut harness, name);
            click(&mut harness, "Layers");
            let start = harness.read(|editor| editor.canvas_layout().unwrap().0.image.center());
            let end = start + egui::vec2(30., 24.);
            assert_eq!(
                canvas_handles(&harness),
                0,
                "the undrawn mode has no handles"
            );
            super::masks::hold_drag(&mut harness, start, end);
            harness.read(|editor| assert!(editor.creating_mask()));
            assert!(
                canvas_handles(&harness) > 0,
                "the hosted canvas paints creation handles"
            );
            super::masks::pointer(&mut harness, end, false);
            harness.try_run_realtime().unwrap();
            harness.read(|editor| {
                assert!(editor.masking() && !editor.creating_mask());
                assert_eq!(layers(editor).records().len(), before + 1);
            });
            assert!(
                canvas_handles(&harness) > 0,
                "accepted handles remain in the active tool"
            );
        }
    });
}
