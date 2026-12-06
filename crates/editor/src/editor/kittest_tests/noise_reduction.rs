use super::{workflow::enter_numeric, *};
use crate::{
    photographic::stages::denoise::DenoiseSettings, processing::InputSettings, project::SourceId,
};
use egui::accesskit::Role;

#[test]
fn noise_reduction_follows_the_negative_roll_and_input_history() {
    const LABEL: &str = "Noise Reduction";
    editor_harness_with_gpu(true, |mut h, _, _, _| {
        h.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx);
        });
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked()
                && editor.document.visit.canvas.ready.is_some()
                && editor.document.project.sources.len() == 2
        });
        h.enter(|editor, cx| {
            editor.apply_input(
                InputSettings::negative(crate::processing::Calibration {
                    dmin: glam::DVec3::splat(0.8),
                    dmax: glam::DVec3::splat(0.1),
                }),
                cx,
            );
        });
        let (first, second, second_label) = h.read(|e| {
            assert!(e.document.project.input.is_negative());
            let project = &e.document.state.project;
            let first = e.document.visit.current_source.unwrap();
            let second = project
                .source_ids()
                .find(|&source| source != first)
                .unwrap();
            let label = project.source(second).unwrap().path.file_name().unwrap();
            (first, second, label.to_string_lossy().into_owned())
        });
        stage(&mut h, "Photo");
        assert!(h.query_by_role_and_label(Role::Button, LABEL).is_none());

        stage(&mut h, "Roll");
        scroll_to_control(&mut h, Role::Button, LABEL);
        h.get_by_role_and_label(Role::Button, LABEL).click();
        h.step();
        enter_numeric(&mut h, "Scale", "23.65");
        enter_numeric(&mut h, "Chroma", "55");
        let settings = DenoiseSettings {
            scale: 23.65,
            chroma: 0.55,
            luminance: 0.,
        };
        wait_for(&mut h, |e| shows_settings(e, first, Some(settings)));
        if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
            save_capture(&h.render().unwrap(), "noise-reduction-compiled-view");
        }
        h.read(|e| {
            assert_eq!(
                e.document.state.project.input.noise_reduction(),
                Some(settings)
            );
            for source in [first, second] {
                assert_eq!(
                    e.document.image_recipe(source).unwrap().denoise,
                    Some(settings)
                );
            }
        });
        h.get_by_label(&second_label).click();
        h.step();
        wait_for(&mut h, |e| shows_settings(e, second, Some(settings)));

        scroll_to_control(&mut h, Role::RadioButton, "Digital");
        h.get_by_role_and_label(Role::RadioButton, "Digital")
            .click();
        h.step();
        h.read(|e| {
            assert!(e.dialogs.is_open());
            assert_eq!(
                e.document.state.project.input.noise_reduction(),
                Some(settings)
            );
        });
        wait_dialog_layout(&mut h);
        h.get_by_label("Switch stage").click();
        h.step();
        wait_for(&mut h, |e| {
            e.document.project.input == InputSettings::Digital {}
        });
        wait_for(&mut h, |e| shows_settings(e, second, None));
        assert!(h.query_by_role_and_label(Role::Button, LABEL).is_none());

        use super::super::history::Direction;
        h.enter(|e, cx| e.restore_history(Direction::Undo, cx));
        wait_for(&mut h, |e| shows_settings(e, second, Some(settings)));
        h.read(|e| assert_eq!(e.document.visit.current_source, Some(second)));
        h.enter(|e, cx| e.restore_history(Direction::Redo, cx));
        wait_for(&mut h, |e| shows_settings(e, second, None));

        scroll_to_control(&mut h, Role::RadioButton, "Film negative");
        h.get_by_role_and_label(Role::RadioButton, "Film negative")
            .click();
        h.step();
        wait_for(&mut h, |e| {
            e.document.project.input.is_negative() && !e.document.visit.source.pending()
        });
        h.read(|e| {
            assert_eq!(
                e.document.state.project.input.noise_reduction(),
                Some(Default::default())
            )
        });
    });
}

fn shows_settings(editor: &Editor, source: SourceId, settings: Option<DenoiseSettings>) -> bool {
    let Ok(path) = editor.document.source_path(source) else {
        return false;
    };
    let file = editor.document.file_key(&path);
    editor.document.visit.current_source == Some(source)
        && editor
            .document
            .visit
            .working_view
            .displayed
            .as_ref()
            .and_then(|view| view.capture().recipe())
            .is_some_and(|recipe| {
                recipe.neutral.binding.matches_file(file.path()) && recipe.denoise == settings
            })
}
