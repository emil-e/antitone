use super::{workflow::enter_numeric, *};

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
                && e.document.project.input == crate::processing::InputSettings::Digital {}
        });

        let checkbox = egui::accesskit::Role::CheckBox;
        scroll_to_control(&mut h, checkbox, "Enable halation");
        h.get_by_role_and_label(checkbox, "Enable halation").click();
        h.step();
        enter_numeric(&mut h, "Core size", "0.400");
        enter_numeric(&mut h, "Strength", "0.37");
        let accepted = h.read(|e| {
            let halation = e.document.project.rendering.halation;
            assert!(halation.enabled && !e.document.project.rendering.grain.enabled);
            assert_eq!(halation.size, 0.4);
            assert_eq!(halation.strength, 0.37);

            let recipe = e
                .positive_recipe(e.input(), e.document.project.roll, e.photo_settings())
                .unwrap();
            assert_eq!(recipe.halation, halation);
            let reopened: crate::project::Project =
                serde_json::from_str(&serde_json::to_string(&e.document.state.project).unwrap())
                    .unwrap();
            assert_eq!(reopened.rendering.halation, halation);
            halation
        });

        scroll_to_control(&mut h, checkbox, "Enable halation");
        h.get_by_role_and_label(checkbox, "Enable halation").click();
        h.step();
        h.read(|e| {
            assert!(!e.document.project.rendering.halation.enabled);
            assert_eq!(
                e.document.project.rendering.halation.strength,
                accepted.strength
            );
        });
        h.enter(|e, cx| e.restore_history(super::super::history::Direction::Undo, cx));
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|e| assert_eq!(e.document.project.rendering.halation, accepted));
    });
}
