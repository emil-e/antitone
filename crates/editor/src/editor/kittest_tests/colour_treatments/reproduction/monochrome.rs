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

fn prepared_bw(editor: &Editor) -> Option<BwSelection> {
    match editor.document.project.resolved_reproduction()? {
        ReproductionSelection::BlackAndWhitePrint(selection) => Some(selection),
        _ => None,
    }
}

#[test]
fn named_bw_paper_prepares_persists_exports_and_only_admits_supported_material_choices() {
    fixture_editor(|mut h, _| {
        let paper = MonochromePaper::default();
        let before = h.read(|e| e.document.project.clone());
        let input = h.read(|e| e.document.project.input.clone());
        choose_component(&mut h, "Process", "Black & white print");
        let selected = h.read(|e| {
            let asset = e.document.project.rendering.reproduction.as_ref().unwrap();
            assert_eq!(
                asset.resolve().unwrap(),
                ReproductionSelection::BlackAndWhitePrint(paper.into())
            );
            assert_eq!(e.document.project.rendering.grain, before.rendering.grain);
            assert_eq!(e.document.project.input, input);
            assert_eq!(e.document.project.rendering.lut, before.rendering.lut);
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
        h.read(|e| assert!(e.document.project.rendering.reproduction.is_none()));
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
                e.document.project.rendering.reproduction.as_ref(),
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
        assert!(h.query_by_label(paper.name()).is_none());
        assert!(h.query_by_label(Paper::default().name()).is_some());
        h.key_press(egui::Key::Escape);
        h.step();
        h.read(|e| {
            assert_eq!(
                prepared_colour(e).unwrap().negative,
                Negative::from_id("kodak_portra_400")
            )
        });
    });
}

#[test]
fn bw_negative_and_paper_select_independently_and_other_families_stay_reachable() {
    fixture_editor(|mut h, _| {
        let before = h.read(|e| e.document.project.clone());
        let input = h.read(|e| e.document.project.input.clone());
        let first = BwNegative::from_id("kodak_tmax_100_d76_7m30s").unwrap();
        choose_component(&mut h, "Process", "Black & white print");
        choose_component(&mut h, "Simulated negative", first.name());
        h.read(|e| {
            assert_eq!(
                prepared_bw(e),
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
            h.query_by_label(MonochromePaper::default().name())
                .is_some()
        );
        h.key_press(egui::Key::Escape);
        h.step();
        let mut selections = Vec::new();
        for paper in MonochromePaper::all() {
            choose_component(&mut h, "Paper", paper.name());
            for negative in BwNegative::all() {
                choose_component(&mut h, "Simulated negative", negative.name());
                h.read(|e| {
                    assert!(!e.dialogs.is_open());

                    let selection = BwSelection {
                        negative: Some(negative),
                        paper,
                    };
                    assert_eq!(prepared_bw(e), Some(selection));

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
        choose_component(
            &mut h,
            "Simulated negative",
            persisted.negative.unwrap().name(),
        );
        h.read(|e| {
            assert_eq!(prepared_bw(e), Some(persisted));
        });
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bw-negative-and-paper.antitone");
        let selected = h.read(|e| e.document.project.rendering.reproduction.clone().unwrap());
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
            assert_eq!(prepared_bw(e).unwrap().negative, None);
        });
        choose_component(&mut h, "Process", "None");
        h.read(|e| assert!(e.document.project.rendering.reproduction.is_none()));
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
        let before = h.read(|e| e.document.project.rendering.clone());
        choose_component(&mut h, "Process", "Colour print");
        let after = h.read(|e| {
            assert!(!e.dialogs.is_open());
            let output = &e.document.project.rendering;
            assert_eq!(output.lut.as_ref(), Some(&imported));
            assert_eq!(
                prepared_colour(e),
                Some(Selection {
                    negative: None,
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
        choose_component(&mut h, "Simulated negative", "Kodak Portra 400");
        choose_component(&mut h, "Process", "Black & white print");
        h.read(|e| {
            assert!(!e.dialogs.is_open());
            assert_eq!(prepared_bw(e), Some(MonochromePaper::default().into()));
            assert_eq!(e.document.project.rendering.lut.as_ref(), Some(&imported));
        });
    });
}
