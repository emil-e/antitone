use super::*;
use crate::looks::{
    material,
    monochrome::{Negative as BwNegative, Paper as MonochromePaper, Selection as BwSelection},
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

#[test]
fn named_bw_paper_prepares_persists_exports_and_only_admits_supported_material_choices() {
    fixture_editor(|mut h, _| {
        let paper = MonochromePaper::default();
        let before = h.read(|e| e.document.project.clone());
        let input = h.read(|e| e.document.project.input);
        choose_component(&mut h, "Paper", paper.name());
        let selected = h.read(|e| {
            let asset = e
                .document
                .project
                .rendering
                .film_and_paper
                .as_ref()
                .unwrap();
            assert_eq!(MonochromePaper::from_origin(asset.origin()), Some(paper));
            assert_eq!(e.document.project.rendering.grain, before.rendering.grain);
            assert_eq!(e.document.project.input, input);
            assert_eq!(e.document.project.rendering.lut, before.rendering.lut);
            asset.clone()
        });
        open_component(&mut h, "Negative");
        assert!(
            !h.get_by_label("Kodak Portra 400")
                .accesskit_node()
                .is_disabled()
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
                .film_and_paper,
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
        choose_component(&mut h, "Paper", "None");
        h.read(|e| assert!(e.document.project.rendering.film_and_paper.is_none()));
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
            !e.interaction_blocked() && e.document.visit.canvas.ready.is_some()
        });
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert_eq!(
                e.document.project.rendering.film_and_paper.as_ref(),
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
        // Positive control: colour media enable negative stock selection. This
        // rules out a universally disabled Negative menu as an apparent success.
        choose_component(&mut h, "Paper", Paper::default().name());
        choose_component(&mut h, "Negative", "Kodak Portra 400");
        open_component(&mut h, "Paper");
        h.get_by_label(paper.name()).scroll_to_me();
        h.try_run_realtime().unwrap();
        assert!(!h.get_by_label(paper.name()).accesskit_node().is_disabled());
        h.key_press(egui::Key::Escape);
        h.step();
        h.read(|e| {
            let s = material::Selection::from_origin(
                e.document
                    .project
                    .rendering
                    .film_and_paper
                    .as_ref()
                    .unwrap()
                    .origin(),
            )
            .unwrap();
            assert_eq!(
                s.negative(),
                Negative::from_id("kodak_portra_400").map(Into::into)
            );
        });
    });
}

#[test]
fn bw_negative_and_paper_select_independently_and_other_families_stay_reachable() {
    fixture_editor(|mut h, _| {
        let before = h.read(|e| e.document.project.clone());
        let input = h.read(|e| e.document.project.input);
        let first = BwNegative::from_id("kodak_tmax_100_d76_7m30s").unwrap();
        choose_component(&mut h, "Negative", first.name());
        h.read(|e| {
            let asset = e
                .document
                .project
                .rendering
                .film_and_paper
                .as_ref()
                .unwrap();
            assert_eq!(
                BwSelection::from_origin(asset.origin()),
                Some(BwSelection {
                    negative: Some(first),
                    paper: MonochromePaper::default(),
                })
            );
        });
        open_component(&mut h, "Paper");
        assert!(h.get_by_label("None").accesskit_node().is_disabled());
        h.get_by_label(Paper::default().name()).scroll_to_me();
        h.try_run_realtime().unwrap();
        assert!(
            !h.get_by_label(Paper::default().name())
                .accesskit_node()
                .is_disabled()
        );
        h.key_press(egui::Key::Escape);
        h.step();
        let mut selections = Vec::new();
        for paper in MonochromePaper::all() {
            choose_component(&mut h, "Paper", paper.name());
            for negative in BwNegative::all() {
                choose_component(&mut h, "Negative", negative.name());
                h.read(|e| {
                    assert!(!e.dialogs.is_open());
                    let asset = e
                        .document
                        .project
                        .rendering
                        .film_and_paper
                        .as_ref()
                        .unwrap();
                    let selection = BwSelection {
                        negative: Some(negative),
                        paper,
                    };
                    assert_eq!(BwSelection::from_origin(asset.origin()), Some(selection));
                    assert_eq!(asset.origin(), &selection.origin());
                    assert_eq!(e.document.project.input, input);
                    assert_eq!(e.document.project.rendering.lut, before.rendering.lut);
                    assert_eq!(e.document.project.rendering.grain, before.rendering.grain);
                    selections.push(selection);
                });
            }
        }
        assert_eq!(
            selections.len(),
            MonochromePaper::all().len() * BwNegative::all().len()
        );
        let persisted = BwSelection {
            negative: BwNegative::from_id("ilford_delta_400_id11_8m_24c"),
            paper: MonochromePaper::from_id("ilford_multigrade_fb_classic_filter_2").unwrap(),
        };
        choose_component(&mut h, "Paper", persisted.paper.name());
        choose_component(&mut h, "Negative", persisted.negative.unwrap().name());
        h.read(|e| {
            let asset = e
                .document
                .project
                .rendering
                .film_and_paper
                .as_ref()
                .unwrap();
            assert_eq!(BwSelection::from_origin(asset.origin()), Some(persisted));
        });
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bw-negative-and-paper.antitone");
        let selected = h.read(|e| e.document.project.rendering.film_and_paper.clone().unwrap());
        h.enter(|e, cx| e.save_project(path.clone(), crate::project::Save::New, None, cx));
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|e| assert!(!e.dialogs.is_open() && !e.document.dirty()));
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .rendering
                .film_and_paper,
            Some(selected)
        );
        choose_component(&mut h, "Negative", "None");
        h.read(|e| {
            let asset = e
                .document
                .project
                .rendering
                .film_and_paper
                .as_ref()
                .unwrap();
            assert_eq!(
                BwSelection::from_origin(asset.origin()).unwrap().negative,
                None
            );
        });
        choose_component(&mut h, "Paper", "None");
        h.read(|e| assert!(e.document.project.rendering.film_and_paper.is_none()));
        // A positive colour control rules out a universally disabled catalogue.
        choose_component(&mut h, "Negative", "Kodak Portra 400");
        open_component(&mut h, "Negative");
        h.get_by_label(first.name()).scroll_to_me();
        h.try_run_realtime().unwrap();
        assert!(!h.get_by_label(first.name()).accesskit_node().is_disabled());
        h.key_press(egui::Key::Escape);
        h.step();
    });
}

fn capture_switch(h: &mut Harness<'_, Editor>, name: &str) {
    if let Some(folder) = std::env::var_os("ANTITONE_UI_CAPTURE") {
        let folder = PathBuf::from(folder);
        std::fs::create_dir_all(&folder).unwrap();
        h.render().unwrap().save(folder.join(name)).unwrap();
    }
}

fn confirm_switch(h: &mut Harness<'_, Editor>) {
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Switch materials")
        .click();
    h.step();
    paint_until(h, positive_ready);
    h.read(|e| assert!(!e.dialogs.is_open() && !e.dialogs.is_open()));
}

#[test]
fn negative_family_switch_confirms_default_paper_as_one_undoable_edit_and_cancel_keeps_both_slots()
{
    fixture_editor(|mut h, _| {
        let imported = constant_asset(0.4);
        h.enter(|e, cx| e.select_look(crate::editor::look::Source::Loaded(imported.clone()), cx));
        paint_until(&mut h, positive_ready);
        let negative = BwNegative::from_id("kodak_tmax_100_d76_7m30s").unwrap();
        choose_component(&mut h, "Negative", negative.name());
        let before = h.read(|e| e.document.project.rendering.clone());
        choose_component(&mut h, "Negative", "Kodak Portra 400");
        h.read(|e| {
            assert!(e.dialogs.is_open());
            assert!(e.document.film_and_paper.pending.is_none());
            assert_eq!(e.document.project.rendering, before);
            assert!(!e.history_available());
            assert!(!e.tool_start_available());
            let menu = e.application_menu_state();
            for action in [
                crate::platform::menu::Action::Save,
                crate::platform::menu::Action::New,
                crate::platform::menu::Action::Undo,
            ] {
                assert!(!menu.enabled.contains(&action));
            }
        });
        capture_switch(&mut h, "negative-family-switch.png");
        let (selected, other) = h.read(|e| {
            assert!(e.document.project.sources.len() >= 2);
            (
                e.document.active_index().unwrap(),
                (e.document.active_index().unwrap() + 1) % e.document.project.sources.len(),
            )
        });
        h.key_press(if other > selected {
            egui::Key::ArrowRight
        } else {
            egui::Key::ArrowLeft
        });
        h.step();
        h.read(|e| assert_eq!(e.document.active_index(), Some(selected)));
        h.key_press(egui::Key::Escape);
        h.step();
        h.read(|e| {
            assert!(!e.dialogs.is_open() && e.document.film_and_paper.pending.is_none());
            assert_eq!(e.document.project.rendering, before);
        });
        choose_component(&mut h, "Negative", "Kodak Portra 400");
        confirm_switch(&mut h);
        let after = h.read(|e| {
            let output = &e.document.project.rendering;
            assert_eq!(output.lut.as_ref(), Some(&imported));
            assert_eq!(
                Selection::from_origin(output.film_and_paper.as_ref().unwrap().origin()),
                Some(Selection {
                    negative: Negative::from_id("kodak_portra_400"),
                    paper: Paper::default()
                })
            );
            output.clone()
        });
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        paint_until(&mut h, positive_ready);
        h.read(|e| assert_eq!(e.document.project.rendering, before));
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Redo, cx));
        paint_until(&mut h, positive_ready);
        h.read(|e| assert_eq!(e.document.project.rendering, after));
        // Exercise the reverse direction through the same negative selector.
        choose_component(&mut h, "Negative", negative.name());
        confirm_switch(&mut h);
        h.read(|e| {
            assert_eq!(
                BwSelection::from_origin(
                    e.document
                        .project
                        .rendering
                        .film_and_paper
                        .as_ref()
                        .unwrap()
                        .origin()
                ),
                Some(BwSelection {
                    negative: Some(negative),
                    paper: MonochromePaper::default()
                })
            );
            assert_eq!(e.document.project.rendering.lut.as_ref(), Some(&imported));
        });
    });
}

#[test]
fn paper_family_switch_clears_the_negative_only_after_confirmation_and_keeps_the_requested_paper() {
    fixture_editor(|mut h, _| {
        choose_component(&mut h, "Negative", "Kodak Portra 400");
        let before = h.read(|e| e.document.project.rendering.clone());
        let bw_paper = MonochromePaper::from_id("foma_fomabrom_variant_glossy_filter_2").unwrap();
        choose_component(&mut h, "Paper", bw_paper.name());
        h.read(|e| {
            assert!(e.dialogs.is_open());
            assert_eq!(e.document.project.rendering, before);
        });
        capture_switch(&mut h, "paper-family-switch.png");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
            .click();
        h.step();
        h.read(|e| {
            assert!(!e.dialogs.is_open());
            assert_eq!(e.document.project.rendering, before);
        });
        choose_component(&mut h, "Paper", bw_paper.name());
        confirm_switch(&mut h);
        h.read(|e| {
            assert_eq!(
                BwSelection::from_origin(
                    e.document
                        .project
                        .rendering
                        .film_and_paper
                        .as_ref()
                        .unwrap()
                        .origin()
                ),
                Some(bw_paper.into())
            )
        });
        let negative = BwNegative::from_id("kodak_trix_400_d76_8m").unwrap();
        choose_component(&mut h, "Negative", negative.name());
        let colour_paper = Paper::from_id("kodak_2383").unwrap();
        choose_component(&mut h, "Paper", colour_paper.name());
        confirm_switch(&mut h);
        h.read(|e| {
            assert_eq!(
                Selection::from_origin(
                    e.document
                        .project
                        .rendering
                        .film_and_paper
                        .as_ref()
                        .unwrap()
                        .origin()
                ),
                Some(Selection {
                    negative: None,
                    paper: colour_paper
                })
            );
        });
    });
}
