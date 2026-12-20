use super::*;
use crate::colour_treatments::frontier::{Selection as FrontierSelection, Variant};

#[test]
fn frontier_density_choices_render_export_and_reopen_without_regrading() {
    fixture_editor(|mut h, _| {
        h.enter(|e, _| {
            let mut edit = e.edit_project("Authored grade fixture").unwrap();
            edit.update(|project| {
                project.input.film_baseline_mut().unwrap().exposure = 0.35;
                project.input.film_baseline_mut().unwrap().wb = crate::color::Balance {
                    warmth: 0.04,
                    tint: -0.02,
                };
                for (index, source) in project.sources.iter_mut().enumerate() {
                    let layers = source.adjustment_layers.as_mut().unwrap();
                    layers
                        .edit(layers.records()[0].id, |layer| {
                            layer.grade.exposure = -0.17 + 0.05 * index as f64;
                            layer.grade.wb = crate::color::Balance {
                                warmth: -0.03,
                                tint: 0.02,
                            };
                            layer.grade.tone.contrast = 1.12;
                            layer.grade.saturation.amount = 0.89;
                        })
                        .unwrap();
                }
            })
            .unwrap();
            e.commit_project(edit).unwrap();
        });
        paint_until(&mut h, positive_ready);
        let before = h.read(|e| crate::editor::tests::project_for_save(&e.document.capture()));
        let assert_grade = |e: &Editor| {
            assert_eq!(
                e.document.accepted().project.input.film_baseline(),
                before.input.film_baseline()
            );
            assert_eq!(
                crate::editor::tests::project_for_save(&e.document.capture()).sources,
                before.sources
            );
        };
        let directory = tempfile::tempdir().unwrap();
        let mut choices = Vec::new();
        let mut ids = Vec::new();
        for variant in Variant::all() {
            match variant {
                Variant::Standard => choose_component(&mut h, "Process", "Frontier"),
                Variant::Soft => choose_component(&mut h, "Variant", "Soft"),
            }
            assert!(h.query_by_label("Paper").is_none());
            h.read(|e| {
                assert!(!e.dialogs.is_open());
                assert_eq!(
                    selected_reproduction(e),
                    Some(crate::colour_treatments::reproduction::Selection::Frontier(
                        FrontierSelection {
                            negative: None,
                            variant
                        }
                    ))
                );
                let project = &e.document.accepted().project;
                assert_eq!(project.input, before.input);
                assert_eq!(project.rendering.lut, before.rendering.lut);
                assert_eq!(project.rendering.grain, before.rendering.grain);
                assert_grade(e);
                ids.push(applied_reproduction(e));
                choices.push(project.rendering.reproduction.clone().unwrap());
            });
            h.event(egui::Event::PointerGone);
            h.step();
            save_capture(
                &h.render().unwrap(),
                match variant {
                    Variant::Standard => "frontier-standard",
                    Variant::Soft => "frontier-soft",
                },
            );
        }
        assert_ne!(ids[0], ids[1]);
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert_eq!(
                e.document.accepted().project.rendering.reproduction,
                Some(choices[0].clone())
            );
            assert_grade(e);
        });
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Redo, cx));
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert_eq!(
                e.document.accepted().project.rendering.reproduction,
                Some(choices[1].clone())
            );
            assert_grade(e);
        });
        let path = directory.path().join("frontier.antitone");
        h.enter(|e, cx| e.save_project(path.clone(), crate::project::Save::New, None, cx));
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|e| assert!(!e.dialogs.is_open() && !e.document.dirty()));
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .rendering
                .reproduction,
            Some(choices[1].clone())
        );

        let export = |h: &mut Harness<'_, Editor>, name: &str| {
            let output = directory.path().join(name);
            h.enter(|e, cx| {
                e.export(
                    output.clone(),
                    OutputFormat::Tiff(OutputTarget::DisplayP3),
                    Overwrite::Refuse,
                    cx,
                )
            });
            acknowledge_export(h);
            tiff_codes(&output)
        };
        let treated = export(&mut h, "frontier.tif");
        choose_component(&mut h, "Process", "None");
        let bypassed = export(&mut h, "bypassed.tif");
        assert_eq!(treated.len(), bypassed.len());
        assert_ne!(
            treated, bypassed,
            "the native choice must change actual exported pixels"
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
                e.document.accepted().project.rendering.reproduction,
                Some(choices[1].clone())
            );
            assert_grade(e);
        });
        assert_eq!(export(&mut h, "reopened.tif"), treated);
        choose_component(&mut h, "Process", "Frontier");
        h.read(|e| {
            assert_eq!(
                e.document.accepted().project.rendering.reproduction,
                Some(choices[1].clone())
            );
            assert!(!e.document.dirty());
            assert!(
                e.history_label(crate::editor::history::Direction::Undo)
                    .is_none()
            );
        });
    });
}

#[test]
fn frontier_colour_stock_controls_preserve_pairs_history_other_slots_and_saved_pixels() {
    fixture_editor(|mut h, _| {
        let mut nodes = Vec::new();
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    nodes.push([r, g, b].map(|v| -0.5 + 1.6 * v as f32));
                }
            }
        }
        let imported = Arc::new(crate::colour_treatments::LutAsset::new(
            "Authored identity".into(),
            Arc::new(crate::colour_treatments::Lut3D::new(2, [-0.5; 3], [1.1; 3], nodes).unwrap()),
        ));
        h.enter(|e, _| {
            let mut edit = e.edit_project("Authored grade and LUT").unwrap();
            edit.update(|project| {
                project.rendering.lut = Some(imported.clone());
                project.input.film_baseline_mut().unwrap().exposure = 0.35;
                let layers = project.sources[0].adjustment_layers.as_mut().unwrap();
                layers
                    .edit(layers.records()[0].id, |layer| {
                        layer.grade.saturation.amount = 0.89
                    })
                    .unwrap();
            })
            .unwrap();
            e.commit_project(edit).unwrap();
        });
        paint_until(&mut h, positive_ready);
        let before = h.read(|e| crate::editor::tests::project_for_save(&e.document.capture()));
        let portra = Negative::from_id("kodak_portra_400").unwrap();
        let assert_state = |e: &Editor, negative, variant| {
            assert!(!e.dialogs.is_open());
            let project = &e.document.accepted().project;
            assert_eq!(project.input, before.input);
            assert_eq!(project.input.film_baseline(), before.input.film_baseline());
            assert_eq!(
                crate::editor::tests::project_for_save(&e.document.capture()).sources,
                before.sources
            );
            assert_eq!(project.rendering.lut, before.rendering.lut);
            assert_eq!(project.rendering.grain, before.rendering.grain);
            assert_eq!(
                selected_reproduction(e),
                Some(crate::colour_treatments::reproduction::Selection::Frontier(
                    FrontierSelection { negative, variant }
                ))
            );
        };
        choose_component(&mut h, "Process", "Colour print");
        choose_component(&mut h, "Simulated negative", portra.name());
        choose_component(&mut h, "Process", "Frontier");
        h.read(|e| assert_state(e, Some(portra), Variant::Standard));
        h.event(egui::Event::PointerGone);
        h.step();
        save_capture(&h.render().unwrap(), "frontier-negative-standard");
        let (standard, standard_id) = h.read(|e| {
            (
                e.document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .clone()
                    .unwrap(),
                applied_reproduction(e),
            )
        });
        choose_component(&mut h, "Variant", "Soft");
        h.read(|e| assert_state(e, Some(portra), Variant::Soft));
        h.event(egui::Event::PointerGone);
        h.step();
        save_capture(&h.render().unwrap(), "frontier-negative-soft");
        let (soft, soft_id) = h.read(|e| {
            (
                e.document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .clone()
                    .unwrap(),
                applied_reproduction(e),
            )
        });
        assert_ne!(standard_id, soft_id);
        let ektar = Negative::from_id("kodak_ektar_100").unwrap();
        choose_component(&mut h, "Simulated negative", ektar.name());
        h.read(|e| assert_state(e, Some(ektar), Variant::Soft));
        assert_ne!(h.read(applied_reproduction), soft_id);
        choose_component(&mut h, "Simulated negative", "None");
        let positive: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../tests/fixtures/frontier/positive-controls.json"
        )))
        .unwrap();
        h.read(|e| {
            assert_state(e, None, Variant::Soft);
            assert_eq!(
                applied_reproduction(e).to_string(),
                positive["outputs"]["frontier_soft"]["lut_identity"]
                    .as_str()
                    .unwrap()
            );
        });
        let none = h.read(|e| e.document.accepted().project.rendering.reproduction.clone());
        choose_component(&mut h, "Simulated negative", portra.name());
        h.read(|e| {
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .as_ref(),
                Some(&soft)
            )
        });
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        paint_until(&mut h, positive_ready);
        h.read(|e| assert_eq!(e.document.accepted().project.rendering.reproduction, none));
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Redo, cx));
        paint_until(&mut h, positive_ready);
        h.read(|e| assert_state(e, Some(portra), Variant::Soft));

        choose_component(&mut h, "Process", "Colour print");
        h.read(|e| {
            assert_eq!(
                selected_colour(e),
                Some(Selection {
                    negative: Some(portra),
                    paper: Paper::default(),
                })
            )
        });
        choose_component(&mut h, "Process", "Frontier");
        h.read(|e| assert_state(e, Some(portra), Variant::Standard));

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("frontier-negative.antitone");
        h.enter(|e, cx| e.save_project(path.clone(), crate::project::Save::New, None, cx));
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|e| assert!(!e.dialogs.is_open() && !e.document.dirty()));
        let saved = crate::project::Project::load(&path).unwrap();
        assert_eq!(saved.rendering.reproduction.as_ref(), Some(&standard));
        assert_eq!(saved.rendering.lut, before.rendering.lut);
        let export = |h: &mut Harness<'_, Editor>, name: &str| {
            let output = directory.path().join(name);
            h.enter(|e, cx| {
                e.export(
                    output.clone(),
                    OutputFormat::Tiff(OutputTarget::DisplayP3),
                    Overwrite::Refuse,
                    cx,
                )
            });
            acknowledge_export(h);
            tiff_codes(&output)
        };
        let treated = export(&mut h, "treated.tif");
        h.get_by_label("Reset Reproduction").scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_label("Reset Reproduction").click();
        h.step();
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert!(
                e.document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .is_none()
            );
            assert_eq!(
                e.document.accepted().project.rendering.lut,
                before.rendering.lut
            );
        });
        assert_ne!(export(&mut h, "bypassed.tif"), treated);
        open_project(&mut h, path);
        h.get_by_label("Discard changes").click();
        h.step();
        wait_for(&mut h, |e| {
            !e.interaction_blocked() && e.document.visit.source.ready.is_some()
        });
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert_state(e, Some(portra), Variant::Standard);
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .as_ref(),
                Some(&standard)
            );
            assert_eq!(applied_reproduction(e), standard_id);
        });
        assert_eq!(export(&mut h, "reopened.tif"), treated);
    });
}
