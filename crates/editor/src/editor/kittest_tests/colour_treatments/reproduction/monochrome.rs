use super::*;
use crate::colour_treatments::{
    monochrome::{Negative as BwNegative, Paper as MonochromePaper, Selection as BwSelection},
    reproduction::Selection as ReproductionSelection,
};

fn open_component(h: &mut Harness<'_, Editor>, label: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, label)
        .scroll_to_me();
    h.try_run_realtime().unwrap();
    h.get_by_role_and_label(egui::accesskit::Role::ComboBox, label)
        .click();
    h.step();
    h.step();
}

fn selected_bw(editor: &Editor) -> Option<BwSelection> {
    match selected_reproduction(editor)? {
        ReproductionSelection::BlackAndWhitePrint(selection) => Some(selection),
        _ => None,
    }
}

#[test]
fn named_bw_paper_persists_exports_and_only_admits_supported_material_choices() {
    fixture_editor(|mut h, _| {
        let paper = MonochromePaper::default();
        let before = h.read(|e| e.document.accepted().project.clone());
        let input = h.read(|e| e.document.accepted().project.input.clone());
        choose_component(&mut h, "Process", "Black & white print");
        let selected = h.read(|e| {
            let document = e.document.accepted();
            let asset = document.project.rendering.reproduction.as_ref().unwrap();
            assert_eq!(
                asset.resolve().unwrap(),
                ReproductionSelection::BlackAndWhitePrint(paper.into())
            );
            assert_eq!(document.project.rendering.grain, before.rendering.grain);
            assert_eq!(document.project.input, input);
            assert_eq!(document.project.rendering.lut, before.rendering.lut);
            asset.clone()
        });
        open_component(&mut h, "Simulated negative");
        assert!(h.query_by_label("Kodak Portra 400").is_none());
        assert!(
            h.query_by_label(BwNegative::all().next().unwrap().name())
                .is_some()
        );
        h.key_press(egui::Key::Escape);
        h.step();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ilford-paper.antitone");
        h.enter(|e, cx| e.save_project(path.clone(), crate::project::Save::New, None, cx));
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|e| assert!(!e.dialogs.is_open() && !e.document.dirty()));
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .rendering
                .reproduction,
            Some(selected.clone())
        );
        let export = |h: &mut Harness<'_, Editor>, path: PathBuf| {
            h.enter(|e, cx| {
                e.export(
                    path,
                    OutputFormat::Tiff(OutputTarget::Srgb),
                    Overwrite::Refuse,
                    cx,
                )
            });
            acknowledge_export(h);
        };
        let treated = directory.path().join("paper.tif");
        export(&mut h, treated.clone());
        choose_component(&mut h, "Process", "None");
        h.read(|e| {
            assert!(
                e.document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .is_none()
            )
        });
        let bypassed = directory.path().join("bypassed.tif");
        export(&mut h, bypassed.clone());
        assert_ne!(
            tiff_codes(&treated),
            tiff_codes(&bypassed),
            "fixture must distinguish paper from bypass"
        );
        open_project(&mut h, path);
        h.get_by_label("Discard changes").click();
        h.step();
        wait_for(&mut h, |e| {
            !e.interaction_blocked() && e.document.visit.source.ready.is_some()
        });
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .as_ref(),
                Some(&selected)
            )
        });
        if let Some(output) = std::env::var_os("ANTITONE_UI_CAPTURE") {
            let folder = PathBuf::from(output);
            std::fs::create_dir_all(&folder).unwrap();
            h.render()
                .unwrap()
                .save(folder.join("ilford-paper.png"))
                .unwrap();
        }
        choose_component(&mut h, "Process", "Colour print");
        choose_component(&mut h, "Simulated negative", "Kodak Portra 400");
        open_component(&mut h, "Paper");
        assert!(h.query_by_label(paper.medium_name()).is_none());
        assert!(h.query_by_label(Paper::default().name()).is_some());
        h.key_press(egui::Key::Escape);
        h.step();
        h.read(|e| {
            assert_eq!(
                selected_colour(e).unwrap().negative,
                Negative::from_id("kodak_portra_400")
            )
        });
    });
}

fn drag_filter(h: &mut Harness<'_, Editor>, steps: &[usize]) {
    let role = egui::accesskit::Role::Slider;
    h.get_by_role_and_label(role, "Filter").scroll_to_me();
    h.try_run_realtime().unwrap();
    let rect = h.get_by_role_and_label(role, "Filter").rect();
    let choices: Vec<_> = h.read(|e| selected_bw(e).unwrap().paper.responses().collect());
    let last = (choices.len() - 1) as f32;
    let point = |step: usize| {
        rect.left_center() + egui::vec2(6. + (rect.width() - 12.) * step as f32 / last, 0.)
    };
    let press = |pressed, pos| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.hover_at(point(steps[0]));
    h.event(press(true, point(steps[0])));
    h.step();
    for &step in &steps[1..] {
        h.hover_at(point(step));
        h.step();
    }
    h.event(press(false, point(*steps.last().unwrap())));
    h.step();
    paint_until(h, positive_ready);
    assert_eq!(
        h.read(|e| selected_bw(e).unwrap().paper),
        choices[*steps.last().unwrap()]
    );
}

#[test]
fn contrast_steps_group_drag_and_follow_the_paper() {
    fixture_editor(|mut h, _| {
        choose_component(&mut h, "Process", "Black & white print");
        drag_filter(&mut h, &[3, 2, 1, 0]);
        assert_eq!(
            h.read(|e| selected_bw(e).unwrap().paper.id()),
            "ilford_multigrade_rc_deluxe_filter_00"
        );
        if let Some(folder) = std::env::var_os("ANTITONE_UI_CAPTURE") {
            h.render()
                .unwrap()
                .save(PathBuf::from(folder).join("grades.png"))
                .unwrap();
        }
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        paint_until(&mut h, positive_ready);
        assert_eq!(
            h.read(|e| selected_bw(e).unwrap().paper),
            MonochromePaper::default()
        );
        drag_filter(&mut h, &[6]);
        choose_component(&mut h, "Paper", "Ilford FB Classic");
        assert_eq!(
            h.read(|e| selected_bw(e).unwrap().paper.id()),
            "ilford_multigrade_fb_classic_filter_5"
        );
        choose_component(&mut h, "Paper", "Fomaspeed Variant glossy");
        assert_eq!(h.read(|e| selected_bw(e).unwrap().paper.filter()), "5");
        drag_filter(&mut h, &[5, 4, 3, 2]);
        choose_component(&mut h, "Paper", "Ilford RC Deluxe");
        assert_eq!(h.read(|e| selected_bw(e).unwrap().paper.filter()), "2");
        drag_filter(&mut h, &[0]);
        choose_component(&mut h, "Paper", "Fomabrom Variant glossy");
        assert_eq!(h.read(|e| selected_bw(e).unwrap().paper.filter()), "0");
        if let Some(folder) = std::env::var_os("ANTITONE_UI_CAPTURE") {
            h.render()
                .unwrap()
                .save(PathBuf::from(folder).join("brom.png"))
                .unwrap();
        }
        choose_component(&mut h, "Process", "Colour print");
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Slider, "Filter")
                .is_none()
        );
    });
}

#[test]
fn bw_negative_and_paper_select_independently_and_other_families_stay_reachable() {
    fixture_editor(|mut h, _| {
        let before = h.read(|e| e.document.accepted().project.clone());
        let input = h.read(|e| e.document.accepted().project.input.clone());
        let first = BwNegative::from_id("kodak_tmax_100_d76_7m30s").unwrap();
        choose_component(&mut h, "Process", "Black & white print");
        choose_component(&mut h, "Simulated negative", first.name());
        h.read(|e| {
            assert_eq!(
                selected_bw(e),
                Some(BwSelection {
                    negative: Some(first),
                    paper: MonochromePaper::default(),
                })
            );
        });
        open_component(&mut h, "Paper");
        assert!(h.query_by_label("None").is_none());
        assert!(h.query_by_label(Paper::default().name()).is_none());
        assert!(
            h.query_by_label(MonochromePaper::default().medium_name())
                .is_some()
        );
        h.key_press(egui::Key::Escape);
        h.step();
        let mut selections = Vec::new();
        for family in MonochromePaper::media() {
            if h.read(|e| selected_bw(e).unwrap().paper.default_response()) != family {
                choose_component(&mut h, "Paper", family.medium_name());
            }
            for (step, paper) in family.responses().enumerate() {
                drag_filter(&mut h, &[step]);
                for negative in BwNegative::all() {
                    choose_component(&mut h, "Simulated negative", negative.name());
                    h.read(|e| {
                        assert!(!e.dialogs.is_open());

                        let selection = BwSelection {
                            negative: Some(negative),
                            paper,
                        };
                        assert_eq!(selected_bw(e), Some(selection));

                        assert_eq!(e.document.accepted().project.input, input);
                        assert_eq!(
                            e.document.accepted().project.rendering.lut,
                            before.rendering.lut
                        );
                        assert_eq!(
                            e.document.accepted().project.rendering.grain,
                            before.rendering.grain
                        );
                        selections.push(selection);
                    });
                }
            }
        }
        assert_eq!(
            selections.len(),
            MonochromePaper::all().len() * BwNegative::all().len()
        );
        let persisted = BwSelection {
            negative: BwNegative::from_id("ilford_delta_400_id11_8m_24c"),
            paper: MonochromePaper::from_id("foma_fomabrom_variant_glossy_filter_4").unwrap(),
        };
        choose_component(&mut h, "Paper", persisted.paper.medium_name());
        drag_filter(&mut h, &[4]);
        choose_component(
            &mut h,
            "Simulated negative",
            persisted.negative.unwrap().name(),
        );
        h.read(|e| {
            assert_eq!(selected_bw(e), Some(persisted));
        });
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bw-negative-and-paper.antitone");
        let selected = h.read(|e| {
            e.document
                .accepted()
                .project
                .rendering
                .reproduction
                .clone()
                .unwrap()
        });
        h.enter(|e, cx| e.save_project(path.clone(), crate::project::Save::New, None, cx));
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|e| assert!(!e.dialogs.is_open() && !e.document.dirty()));
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .rendering
                .reproduction,
            Some(selected)
        );
        choose_component(&mut h, "Simulated negative", "None");
        h.read(|e| {
            assert_eq!(selected_bw(e).unwrap().negative, None);
        });
        choose_component(&mut h, "Process", "None");
        h.read(|e| {
            assert!(
                e.document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .is_none()
            )
        });
        choose_component(&mut h, "Process", "Colour print");
        open_component(&mut h, "Simulated negative");
        assert!(h.query_by_label(first.name()).is_none());
        assert!(h.query_by_label("Kodak Portra 400").is_some());
        h.key_press(egui::Key::Escape);
        h.step();
    });
}

#[test]
fn process_switch_replaces_incompatible_stock_and_paper_in_one_undoable_edit() {
    fixture_editor(|mut h, _| {
        let imported = constant_asset(0.4);
        h.enter(|e, cx| {
            e.select_treatment(
                crate::editor::treatments::Source::Loaded(imported.clone()),
                cx,
            )
        });
        paint_until(&mut h, positive_ready);
        let negative = BwNegative::from_id("kodak_tmax_100_d76_7m30s").unwrap();
        choose_component(&mut h, "Process", "Black & white print");
        choose_component(&mut h, "Simulated negative", negative.name());
        let before = h.read(|e| e.document.accepted().project.rendering.clone());
        choose_component(&mut h, "Process", "Colour print");
        let after = h.read(|e| {
            assert!(!e.dialogs.is_open());
            let output = &e.document.accepted().project.rendering;
            assert_eq!(output.lut.as_ref(), Some(&imported));
            assert_eq!(
                selected_colour(e),
                Some(Selection {
                    negative: None,
                    paper: Paper::default()
                })
            );
            output.clone()
        });
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        paint_until(&mut h, positive_ready);
        h.read(|e| assert_eq!(e.document.accepted().project.rendering, before));
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Redo, cx));
        paint_until(&mut h, positive_ready);
        h.read(|e| assert_eq!(e.document.accepted().project.rendering, after));
        choose_component(&mut h, "Simulated negative", "Kodak Portra 400");
        choose_component(&mut h, "Process", "Black & white print");
        h.read(|e| {
            assert!(!e.dialogs.is_open());
            assert_eq!(selected_bw(e), Some(MonochromePaper::default().into()));
            assert_eq!(
                e.document.accepted().project.rendering.lut.as_ref(),
                Some(&imported)
            );
        });
    });
}
