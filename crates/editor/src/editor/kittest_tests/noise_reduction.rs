use super::{workflow::enter_numeric, *};
use crate::{
    processing::{FilmNoiseReduction, InputSettings},
    project::SourceId,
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
                && editor.document.view().loaded().is_some()
                && editor.document.accepted().project.sources.len() == 2
        });
        h.enter(|editor, cx| {
            editor.apply_input(
                InputSettings::negative(crate::processing::Calibration {
                    dmin: glam::DVec3::splat(0.8),
                }),
                cx,
            );
        });
        let (first, second, second_label) = h.read(|e| {
            assert!(e.document.accepted().project.input.is_negative());
            let project = &e.document.accepted().project;
            let first = e.document.view().id().unwrap();
            let second = project
                .source_ids()
                .find(|&source| source != first)
                .unwrap();
            let label = project.source(second).unwrap().path.file_name().unwrap();
            (first, second, label.to_string_lossy().into_owned())
        });
        stage(&mut h, "Photo");
        assert!(h.query_by_role_and_label(Role::Button, LABEL).is_none());

        stage(&mut h, "Conversion");
        scroll_to_control(&mut h, Role::Button, LABEL);
        h.get_by_role_and_label(Role::Button, LABEL).click();
        h.step();
        enter_numeric(&mut h, "Scale", "1.33");
        enter_numeric(&mut h, "Chroma", "55");
        let settings = FilmNoiseReduction {
            scale: 1.33,
            chroma: 0.55,
            luminance: 0.,
        };
        wait_for(&mut h, |e| shows_settings(e, first, Some(settings)));
        if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
            save_capture(&h.render().unwrap(), "noise-reduction-compiled-view");
        }
        h.read(|e| {
            assert_eq!(
                e.document.accepted().project.input.noise_reduction(),
                Some(settings)
            );
            for source in [first, second] {
                assert_eq!(
                    e.document.accepted().image_recipe(source).unwrap().denoise,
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
                e.document.accepted().project.input.noise_reduction(),
                Some(settings)
            );
        });
        wait_dialog_layout(&mut h);
        h.get_by_label("Switch stage").click();
        h.step();
        wait_for(&mut h, |e| {
            e.document.accepted().project.input == InputSettings::Digital {}
        });
        wait_for(&mut h, |e| shows_settings(e, second, None));
        assert!(h.query_by_role_and_label(Role::Button, LABEL).is_none());
        assert!(
            h.query_by_role_and_label(Role::Button, "Scan light")
                .is_none()
        );
        for choice in ["Colour", "B&W"] {
            assert!(
                h.query_by_role_and_label(Role::RadioButton, choice)
                    .is_none()
            );
        }

        use super::super::history::Direction;
        h.enter(|e, cx| e.restore_history(Direction::Undo, cx));
        wait_for(&mut h, |e| shows_settings(e, second, Some(settings)));
        h.read(|e| assert_eq!(e.document.view().id(), Some(second)));
        h.enter(|e, cx| e.restore_history(Direction::Redo, cx));
        wait_for(&mut h, |e| shows_settings(e, second, None));

        scroll_to_control(&mut h, Role::RadioButton, "Film negative");
        h.get_by_role_and_label(Role::RadioButton, "Film negative")
            .click();
        h.step();
        wait_for(&mut h, |e| {
            e.document.accepted().project.input.is_negative() && !e.document.view().loading()
        });
        h.read(|e| {
            assert_eq!(
                e.document.accepted().project.input.noise_reduction(),
                Some(Default::default())
            )
        });
    });
}

#[test]
fn out_of_range_roll_and_noise_controls_reopen_render_and_remain_editable() {
    use crate::{
        color::Balance,
        processing::Calibration,
        project::{Project, Source},
    };

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let mut project = Project {
        input: InputSettings::negative(Calibration {
            dmin: glam::DVec3::splat(0.8),
        }),
        ..Default::default()
    };
    project
        .add_source(Source::new(fixture("roll-0.dng")))
        .unwrap();
    project.input.film_baseline_mut().unwrap().exposure = -17.;
    project.input.film_baseline_mut().unwrap().wb = Balance {
        warmth: 1e40,
        tint: -2.,
    };
    let InputSettings::Film {
        noise_reduction, ..
    } = &mut project.input
    else {
        unreachable!("film fixture");
    };
    noise_reduction.luminance = -0.4;
    noise_reduction.chroma = 1.2;
    project.rendering.halation.enabled = true;
    project.rendering.halation.strength = 1.2;
    std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();

    editor_harness(|mut h, _| {
        open_project(&mut h, path);
        wait_opened_photo(&mut h);
        h.read(|editor| assert!(!editor.dialogs.is_open(), "{}", editor.status));
        if h.read(|editor| editor.document.view().showing_source()) {
            h.get_by_label("View source").click();
            h.step();
        }
        grain::painted(&mut h);
        h.read(|editor| {
            assert_eq!(
                editor.document.presentation.inspector_tab.get(),
                ui::InspectorTab::Conversion
            );
            assert_eq!(
                editor.input().film_baseline(),
                project.input.film_baseline()
            );
            assert_eq!(
                editor.document.accepted().project.rendering.halation,
                project.rendering.halation
            );
            assert_eq!(
                editor.input().noise_reduction(),
                project.input.noise_reduction()
            );
            assert!(editor.preview_failure_status().is_none());
            assert!(!editor.document.dirty());
        });

        // Collapse the separate gamma balance so Warmth targets Film white balance.
        for section in ["Calibration", "Exposure", "Noise Reduction"] {
            scroll_to_control(&mut h, Role::Button, section);
            h.get_by_role_and_label(Role::Button, section).click();
            h.step();
        }
        enter_numeric(&mut h, "Exposure", "0.5");
        enter_numeric(&mut h, "Warmth", "0.2");
        enter_numeric(&mut h, "Chroma", "30");
        grain::painted(&mut h);
        h.read(|editor| {
            assert_eq!(editor.input().film_baseline().exposure, 0.5);
            assert_eq!(
                editor.input().film_baseline().wb,
                Balance {
                    warmth: 0.2,
                    tint: -2.
                }
            );
            let noise = editor.input().noise_reduction().unwrap();
            assert_eq!((noise.luminance, noise.chroma), (-0.4, 0.3));
            assert!(editor.preview_failure_status().is_none());
            assert!(editor.document.dirty());
        });
    });
}

fn shows_settings(editor: &Editor, source: SourceId, settings: Option<FilmNoiseReduction>) -> bool {
    let Ok(path) = editor.document.accepted().source_path(source) else {
        return false;
    };
    let file = editor.document.accepted().file_key(&path);
    editor.document.view().id() == Some(source)
        && editor
            .document
            .view()
            .preview()
            .working
            .displayed
            .as_ref()
            .and_then(|view| view.capture().recipe())
            .is_some_and(|recipe| {
                recipe.neutral.binding.matches_file(file.path()) && recipe.denoise == settings
            })
}
