use super::{workflow::enter_numeric, *};
use crate::{
    photographic::stages::denoise::DenoiseSettings, processing::InputSettings, project::SourceId,
};
use egui::accesskit::Role;

#[test]
fn roll_detail_edits_follow_browsing_and_undo_in_both_input_modes() {
    editor_harness_with_gpu(true, |mut h, _, _, _| {
        h.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx);
        });
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked()
                && editor.document.visit.canvas.ready.is_some()
                && editor.document.project.order.len() == 2
        });
        let (first, second, second_label) = h.read(|e| {
            assert!(e.document.project.input.is_negative());
            let project = &e.document.state.project;
            let first = e.document.visit.current_source.unwrap();
            let second = *project
                .order
                .iter()
                .find(|&&source| source != first)
                .unwrap();
            let label = project.source(second).unwrap().path.file_name().unwrap();
            (first, second, label.to_string_lossy().into_owned())
        });
        stage(&mut h, "Photo");
        assert!(h.query_by_role_and_label(Role::Button, "Detail").is_none());

        stage(&mut h, "Roll");
        scroll_to_control(&mut h, Role::Button, "Detail");
        h.get_by_role_and_label(Role::Button, "Detail").click();
        h.step();
        enter_numeric(&mut h, "Scale", "23.65");
        enter_numeric(&mut h, "Chroma", "55");
        let negative = DenoiseSettings {
            scale: 23.65,
            chroma: 0.55,
            luminance: 0.,
        };
        h.read(|e| {
            assert_eq!(e.document.state.project.roll_detail, negative);
            for source in [first, second] {
                assert_eq!(
                    e.document.project.image_recipe(source).unwrap().denoise,
                    negative
                );
            }
        });

        scroll_to_control(&mut h, Role::RadioButton, "Digital");
        h.get_by_role_and_label(Role::RadioButton, "Digital")
            .click();
        h.step();
        wait_for(&mut h, |e| {
            !e.interaction_blocked()
                && e.document.project.input == InputSettings::Digital
                && e.document.visit.canvas.ready.is_some()
        });
        h.get_by_label(&second_label).click();
        h.step();
        wait_for(&mut h, |e| shows_detail(e, second, negative));

        enter_numeric(&mut h, "Luminance", "28");
        let digital = DenoiseSettings {
            luminance: 0.28,
            ..negative
        };
        wait_for(&mut h, |e| shows_detail(e, second, digital));
        h.read(|e| {
            let project = &e.document.state.project;
            assert_eq!(project.image_recipe(first).unwrap().denoise, digital);
        });
        h.enter(|e, cx| e.restore_history(super::super::history::Direction::Undo, cx));
        wait_for(&mut h, |e| shows_detail(e, second, negative));
        h.read(|e| assert_eq!(e.document.visit.current_source, Some(second)));
    });
}

fn shows_detail(editor: &Editor, source: SourceId, settings: DenoiseSettings) -> bool {
    editor
        .document
        .visit
        .working_view
        .displayed
        .as_ref()
        .and_then(|view| view.capture.recipe())
        .is_some_and(|recipe| recipe.neutral.source == source && recipe.denoise == settings)
}
