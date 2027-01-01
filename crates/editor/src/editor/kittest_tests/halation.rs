use super::{workflow::enter_numeric, *};

#[test]
fn reopened_inactive_texture_is_usable_and_can_be_repaired_before_enabling() {
    use crate::{
        halation::HalationSettings,
        processing::InputSettings,
        project::{Photo, Project},
    };

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("texture.antitone");
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project
        .add_photo(Photo::from_capture(fixture("roll-0.dng")))
        .unwrap();
    project.rendering.grain = GrainSettings {
        size: 0.12,
        ..Default::default()
    };
    project.rendering.halation = HalationSettings {
        size: 0.,
        strength: 1.25,
        ..Default::default()
    };
    std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();

    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.open_project(path, cx));
        wait_opened_photo(&mut h);
        grain::painted(&mut h);
        stage(&mut h, "Rendering");
        h.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.rendering,
                project.rendering
            );
            assert!(!editor.document.dirty());
        });

        let checkbox = egui::accesskit::Role::CheckBox;
        for (toggle, reason, field, value) in [
            ("Enable", "film emulation size", "Size", "0.05"),
            ("Enable halation", "halation size", "Core size", "0.100"),
        ] {
            let before = h.read(|editor| editor.document.accepted().project.rendering.clone());
            let spin = egui::accesskit::Role::SpinButton;
            scroll_to_control(&mut h, spin, field);
            h.get_by_role_and_label(spin, field).click();
            h.step();
            assert!(h.ctx.text_edit_focused());
            scroll_to_control(&mut h, checkbox, toggle);
            h.get_by_role_and_label(checkbox, toggle).click();
            h.step();
            h.read(|editor| {
                assert_eq!(editor.document.accepted().project.rendering, before);
                assert!(editor.status.get().contains(reason), "{}", editor.status);
            });

            enter_numeric(&mut h, field, value);
            scroll_to_control(&mut h, checkbox, toggle);
            h.get_by_role_and_label(checkbox, toggle).click();
            h.step();
        }
        grain::painted(&mut h);
        h.read(|editor| {
            let rendering = &editor.document.accepted().project.rendering;
            assert!(rendering.grain.enabled && rendering.halation.enabled);
            assert_eq!(rendering.grain.size, 0.05);
            assert_eq!(rendering.halation.size, 0.1);
            assert_eq!(rendering.halation.strength, 1.25);
            assert!(editor.preview_failure_status().is_none());
        });
        enter_numeric(&mut h, "Strength", "0.6");
        grain::painted(&mut h);
        h.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .halation
                    .strength,
                0.6
            );
            assert!(editor.preview_failure_status().is_none());
        });
    });
}

#[test]
fn digital_halation_controls_route_and_persist_independently_of_grain() {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.add_raws(vec![fixture("roll-0.dng")], cx));
        wait_opened_photo(&mut h);
        stage(&mut h, "Rendering");
        assert!(h.query_by_label("Enable halation").is_none());
        h.enter(|e, cx| e.apply_input(crate::processing::InputSettings::Digital {}, cx));
        wait_for(&mut h, |e| {
            !e.interaction_blocked()
                && e.document.accepted().project.input
                    == crate::processing::InputSettings::Digital {}
        });

        let checkbox = egui::accesskit::Role::CheckBox;
        scroll_to_control(&mut h, checkbox, "Enable halation");
        h.get_by_role_and_label(checkbox, "Enable halation").click();
        h.step();
        enter_numeric(&mut h, "Core size", "0.400");
        enter_numeric(&mut h, "Strength", "0.37");
        let accepted = h.read(|e| {
            let halation = e.document.accepted().project.rendering.halation;
            assert!(halation.enabled && !e.document.accepted().project.rendering.grain.enabled);
            assert_eq!(halation.size, 0.4);
            assert_eq!(halation.strength, 0.37);

            let recipe = e.document.view().photograph().unwrap();
            assert_eq!(recipe.halation, halation);
            let reopened: crate::project::Project = serde_json::from_str(
                &serde_json::to_string(&e.document.accepted().project).unwrap(),
            )
            .unwrap();
            assert_eq!(reopened.rendering.halation, halation);
            halation
        });

        scroll_to_control(&mut h, checkbox, "Enable halation");
        h.get_by_role_and_label(checkbox, "Enable halation").click();
        h.step();
        h.read(|e| {
            assert!(!e.document.accepted().project.rendering.halation.enabled);
            assert_eq!(
                e.document.accepted().project.rendering.halation.strength,
                accepted.strength
            );
        });
        h.enter(|e, cx| e.restore_history(super::super::history::Direction::Undo, cx));
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|e| assert_eq!(e.document.accepted().project.rendering.halation, accepted));
    });
}
