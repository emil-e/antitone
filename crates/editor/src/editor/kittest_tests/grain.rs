use super::workflow::enter_numeric;
use super::*;

pub(super) fn painted(harness: &mut Harness<'_, Editor>) {
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        harness.step();
        harness.render().unwrap();
        let ready = harness.read(|editor| {
            editor
                .document
                .visit
                .working_view
                .displayed
                .as_ref()
                .is_some_and(|view| {
                    let expected = editor
                        .view_recipe(
                            editor.document.project.input.clone(),
                            editor.photo_settings(),
                        )
                        .unwrap();
                    view.capture()
                        .recipe()
                        .is_some_and(|recipe| recipe.as_ref() == &expected)
                        && !view.in_flight()
                })
        });
        if ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "film working view did not settle"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn out_of_range_grain_controls_reopen_render_and_remain_editable() {
    use crate::{
        processing::InputSettings,
        project::{Project, Save, Source},
    };

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("texture.antitone");
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project
        .add_source(Source::new(fixture("roll-0.dng")))
        .unwrap();
    project.rendering.grain = GrainSettings {
        enabled: true,
        amount: 0.3,
        colour: -0.5,
        ..Default::default()
    };
    project.save(&path, Save::New).unwrap();

    editor_harness(|mut h, _| {
        open_project(&mut h, path);
        wait_opened_photo(&mut h);
        h.read(|editor| assert!(!editor.dialogs.is_open(), "{}", editor.status));
        if h.read(|editor| editor.document.source) {
            h.get_by_label("View source").click();
            h.step();
        }
        painted(&mut h);
        stage(&mut h, "Rendering");
        h.read(|editor| {
            assert_eq!(
                editor.document.project.rendering.grain,
                project.rendering.grain
            );
            assert!(!editor.document.dirty());
            assert!(editor.preview_failure_status().is_none());
        });

        enter_numeric(&mut h, "Amount", "0.07");
        h.read(|editor| assert_eq!(editor.document.project.rendering.grain.colour, -0.5));
        enter_numeric(&mut h, "Colour", "0.7");
        painted(&mut h);
        h.read(|editor| {
            let grain = editor.document.project.rendering.grain;
            assert_eq!(
                grain,
                GrainSettings {
                    amount: 0.07,
                    colour: 0.7,
                    ..project.rendering.grain
                }
            );
            assert!(editor.document.dirty());
            assert!(editor.preview_failure_status().is_none());
        });
    });
}

fn select_preset(h: &mut Harness<'_, Editor>, label: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Preset")
        .scroll_to_me();
    h.try_run_realtime().unwrap();
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Preset")
        .click();
    h.run();
    h.get_by_label(label).click();
    h.step();
    h.try_run_realtime().unwrap();
}

#[test]
fn fixed_scale_presets_preserve_enablement_edits_and_history_without_saving_preset_identity_at_both_display_scales()
 {
    for scale in [1., 2.] {
        editor_harness_with_gpu(true, |mut h, _, _, _| {
            h.enter(|e, cx| e.add_raws(vec![fixture("roll-0.dng")], cx));
            wait_for(&mut h, |e| {
                !e.interaction_blocked() && e.document.visit.canvas.ready.is_some()
            });
            stage(&mut h, "Rendering");
            assert!(
                h.query_by_label("Film texture").is_none(),
                "visibility is Digital-only"
            );
            h.enter(|e, cx| e.apply_input(crate::processing::InputSettings::Digital {}, cx));
            wait_for(&mut h, |e| {
                !e.interaction_blocked()
                    && e.document.project.input == crate::processing::InputSettings::Digital {}
            });
            let directory = tempfile::tempdir().unwrap();
            h.input_mut()
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            h.update(|e| {
                e.document.source = false;
                e.document.set_target(OutputTarget::Srgb);
                e.document.project.rendering.grain = GrainSettings::default();
                e.document.project.rendering.halation =
                    crate::photographic::stages::halation::HalationSettings {
                        enabled: true,
                        ..Default::default()
                    };
            });
            stage(&mut h, "Rendering");
            painted(&mut h);
            let before_collapse = h.read(|e| e.document.project.clone());
            h.get_by_label("Film texture").scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_label("Film texture").click();
            h.run();
            assert!(h.query_by_label("Preset").is_none());
            assert!(h.query_by_label("Grain").is_none());
            assert!(h.query_by_label("Enable halation").is_none());
            assert!(
                h.query_by_role_and_label(egui::accesskit::Role::ComboBox, "LUT")
                    .is_some(),
                "Film grouping must not encompass the creative look"
            );
            assert!(
                h.query_by_role_and_label(egui::accesskit::Role::ComboBox, "Target")
                    .is_some(),
                "output target remains outside Film"
            );
            h.read(|e| {
                assert_eq!(
                    e.document.project, before_collapse,
                    "collapsing Film must not bypass or reset its effects"
                )
            });
            h.get_by_label("Film texture").click();
            h.run();
            let texture = h.get_by_label("Film texture").rect();
            let preset = h
                .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Preset")
                .rect();
            assert!(preset.left() > texture.left());
            for (heading, label) in [("Grain", "Enable"), ("Halation", "Enable halation")] {
                let header = h.get_by_role_and_label(egui::accesskit::Role::Button, heading);
                let toggle = h.get_by_role_and_label(egui::accesskit::Role::CheckBox, label);
                assert!(toggle.rect().left() > header.rect().left());
            }
            select_preset(&mut h, "Medium format");
            h.read(|e| {
                assert!(
                    !e.document.project.rendering.grain.enabled,
                    "choosing a format is not a master enable"
                );
                assert!(e.document.project.rendering.halation.enabled);
                assert!(
                    (e.document.project.rendering.grain.size - 0.017142857142857144).abs() < 1e-14
                );
                assert!(
                    (e.document.project.rendering.grain.image_sigma - 0.017142857142857144).abs()
                        < 1e-14
                );
                assert!(
                    (e.document.project.rendering.halation.size - 0.046714285714285715).abs()
                        < 1e-14
                );
                assert_eq!(e.document.project.rendering.grain.amount, 0.065);
                assert_eq!(e.document.project.rendering.halation.strength, 0.54);
            });
            h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Enable")
                .scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_role_and_label(egui::accesskit::Role::CheckBox, "Enable")
                .click();
            h.step();
            h.update(|e| {
                e.document.project.rendering.grain.image_sigma *= 0.5;
            });
            enter_numeric(&mut h, "Size", "0.090");
            h.try_run_realtime().unwrap();
            enter_numeric(&mut h, "Amount", "0.071");
            h.try_run_realtime().unwrap();
            painted(&mut h);
            h.read(|e| {
                assert_eq!(
                    e.document.project.rendering.grain.size, 0.090,
                    "fixed units, not a format multiplier"
                );
                assert!((e.document.project.rendering.grain.image_sigma - 0.045).abs() < 1e-14);
                assert_eq!(e.document.project.rendering.grain.amount, 0.071);
                assert!(!GrainPreset::MediumFormat.matches(
                    e.document.project.rendering.grain,
                    e.document.project.rendering.halation
                ));
                assert!(e.document.dirty());
                let reopened: crate::project::Project = serde_json::from_str(
                    &serde_json::to_string(&e.document.state.project).unwrap(),
                )
                .unwrap();
                assert_eq!(reopened.rendering.grain, e.document.project.rendering.grain);
                assert_eq!(
                    reopened.rendering.halation,
                    e.document.project.rendering.halation
                );
                assert_eq!(e.document.target(), OutputTarget::Srgb);
            });
            if scale == 1. {
                save_capture(
                    &h.render().unwrap(),
                    "film-medium-format-modified-offscreen",
                );
            }
            assert_eq!(
                h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Preset")
                    .accesskit_node()
                    .value()
                    .as_deref(),
                Some("Custom")
            );
            let saved_values = h.read(|e| {
                (
                    e.document.project.rendering.grain,
                    e.document.project.rendering.halation,
                )
            });
            let path = directory.path().join(format!("film-{scale}.antitone"));
            h.update(|e| e.document.path = Some(path.clone()));
            native_file_action(&mut h, crate::platform::menu::Action::Save);
            wait_for(&mut h, |e| !e.interaction_blocked());
            h.read(|e| assert!(!e.document.dirty(), "{}", e.status));
            let saved = crate::project::Project::load(&path).unwrap();
            assert_eq!(
                (saved.rendering.grain, saved.rendering.halation),
                saved_values
            );
            native_file_action(&mut h, crate::platform::menu::Action::New);
            wait_for(&mut h, |e| !e.interaction_blocked());
            open_project(&mut h, path);
            wait_for(&mut h, |e| {
                !e.interaction_blocked() && e.document.visit.canvas.ready.is_some()
            });
            stage(&mut h, "Rendering");
            painted(&mut h);
            h.read(|e| {
                assert_eq!(
                    (
                        e.document.project.rendering.grain,
                        e.document.project.rendering.halation
                    ),
                    saved_values
                );
            });
            assert_eq!(
                h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Preset")
                    .accesskit_node()
                    .value()
                    .as_deref(),
                Some("Custom")
            );
            let label = h.get_by_role_and_label(egui::accesskit::Role::Label, "Size");
            label.scroll_to_me();
            h.try_run_realtime().unwrap();
            let point = h
                .get_by_role_and_label(egui::accesskit::Role::Label, "Size")
                .rect()
                .center();
            h.event(egui::Event::ModifiersChanged(egui::Modifiers::ALT));
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::ALT,
                });
            }
            h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
            h.step();
            h.try_run_realtime().unwrap();
            h.read(|e| {
                assert_eq!(e.document.project.rendering.grain.size, 0.040);
                assert!(
                    (e.document.project.rendering.grain.image_sigma - 0.020).abs() < 1e-14,
                    "reset Size preserves the saved relationship rather than guessing a preset"
                );
                assert_eq!(e.document.project.rendering.halation, saved_values.1);
            });
            let previous = h.read(|e| {
                (
                    e.document.project.rendering.grain,
                    e.document.project.rendering.halation,
                )
            });
            select_preset(&mut h, "35mm");
            h.enter(|e, cx| e.restore_history(super::super::history::Direction::Undo, cx));
            wait_for(&mut h, |e| !e.interaction_blocked());
            h.read(|e| {
                assert_eq!(
                    (
                        e.document.project.rendering.grain,
                        e.document.project.rendering.halation
                    ),
                    previous
                );
            });
            h.enter(|e, cx| e.restore_history(super::super::history::Direction::Redo, cx));
            wait_for(&mut h, |e| !e.interaction_blocked());
            h.read(|e| {
                assert!(
                    e.document.project.rendering.grain.enabled
                        && e.document.project.rendering.halation.enabled
                );
                assert!(GrainPreset::ThirtyFiveMm.matches(
                    e.document.project.rendering.grain,
                    e.document.project.rendering.halation
                ));
            });
            select_preset(&mut h, "Medium format");
            enter_numeric(&mut h, "Amount", "0.071");
            h.try_run_realtime().unwrap();
            select_preset(&mut h, "Medium format");
            h.read(|e| {
                assert_eq!(
                    e.document.project.rendering.grain.amount, 0.065,
                    "reapplying the selected preset restores actual starting values"
                )
            });
            painted(&mut h);
            if scale == 1. {
                save_capture(&h.render().unwrap(), "film-medium-format-offscreen");
            }
        });
    }
}
