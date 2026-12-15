use super::*;
use crate::colour_treatments::spektrafilm::{Negative, Paper, Selection};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};

mod frontier;
mod monochrome;

fn click_component(harness: &mut Harness<'_, Editor>, label: &str, value: &str) {
    scroll_to_control(harness, egui::accesskit::Role::ComboBox, label);
    harness
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, label)
        .click();
    harness.step();
    harness.step();
    harness.get_by_label(value).scroll_to_me();
    settle_controls(harness);
    harness.get_by_label(value).click();
    harness.step();
}

pub(super) fn choose_component(harness: &mut Harness<'_, Editor>, label: &str, value: &str) {
    click_component(harness, label, value);
    paint_until(harness, positive_ready);
}

fn acknowledge_export(harness: &mut Harness<'_, Editor>) {
    wait_for(harness, |editor| editor.document.export.operation.is_none());
    harness.read(|editor| {
        assert!(editor.dialogs.message().is_none());
        assert_eq!(
            editor.document.export.summary.as_ref().unwrap().exported(),
            1
        );
    });
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Done")
        .click();
    harness.step();
}

fn prepared_colour(editor: &Editor) -> Option<Selection> {
    match editor.document.project.resolved_reproduction()? {
        crate::colour_treatments::reproduction::Selection::ColourPrint(selection) => {
            Some(selection)
        }
        _ => None,
    }
}

#[test]
fn rapid_process_and_parameter_edits_refine_the_pending_selection() {
    use crate::{colour_treatments::frontier, editor::history::Direction};
    fixture_editor(|mut h, _| {
        let hold = crate::background::testing::pause();
        click_component(&mut h, "Process", "Colour print");
        click_component(&mut h, "Simulated negative", "Kodak Portra 400");
        click_component(&mut h, "Process", "Frontier");
        click_component(&mut h, "Variant", "Soft");
        h.read(|editor| {
            assert!(editor.document.reproduction.pending.is_some());
            assert!(editor.document.project.rendering.reproduction.is_none());
        });
        drop(hold);
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert_eq!(
                e.document.project.resolved_reproduction(),
                Some(
                    frontier::Selection {
                        negative: Negative::from_id("kodak_portra_400"),
                        variant: frontier::Variant::Soft,
                    }
                    .into()
                )
            )
        });
        h.enter(|e, cx| e.restore_history(Direction::Undo, cx));
        paint_until(&mut h, positive_ready);
        h.read(|e| assert!(e.document.project.rendering.reproduction.is_none()));
    });
}

#[test]
fn unavailable_medium_keeps_the_stock_when_switching_process_or_replacing_the_medium() {
    use crate::{colour_treatments::frontier, editor::history::Direction, project::Reproduction};
    fixture_editor(|mut h, _| {
        let stock = Negative::from_id("kodak_portra_400").unwrap();
        let print = Selection {
            negative: Some(stock),
            paper: Paper::default(),
        };
        let frontier = frontier::Selection {
            negative: Some(stock),
            variant: frontier::Variant::Standard,
        };
        for (record, field, replacement, destination, switched, repaired) in [
            (
                Reproduction::ColourPrint {
                    negative: Some(stock.id().into()),
                    paper: "retired_paper".into(),
                },
                "Paper",
                print.paper.name(),
                "Frontier",
                frontier.into(),
                print.into(),
            ),
            (
                Reproduction::Frontier {
                    negative: Some(stock.id().into()),
                    variant: "retired_variant".into(),
                },
                "Variant",
                "Standard",
                "Colour print",
                print.into(),
                frontier.into(),
            ),
        ] {
            h.update(|editor| {
                let project = &mut editor.document.state.project;
                project.rendering.reproduction = Some(record.clone());
                project.record_reproduction(Err(record.resolve().unwrap_err().to_string()));
            });
            h.step();
            let combo = egui::accesskit::Role::ComboBox;
            assert_eq!(
                h.get_by_role_and_label(combo, "Simulated negative")
                    .value()
                    .as_deref(),
                Some(stock.name())
            );
            assert_eq!(
                h.get_by_role_and_label(combo, field).value().as_deref(),
                Some("Unavailable")
            );
            choose_component(&mut h, "Process", destination);
            h.read(|e| assert_eq!(e.document.project.resolved_reproduction(), Some(switched)));
            h.enter(|e, cx| e.restore_history(Direction::Undo, cx));
            paint_until(&mut h, positive_ready);
            h.read(|e| {
                assert_eq!(
                    e.document.project.rendering.reproduction.as_ref(),
                    Some(&record)
                );
                assert!(e.document.project.unavailable_reproduction().is_some());
            });
            choose_component(&mut h, field, replacement);
            h.read(|e| {
                assert!(e.document.project.unavailable_reproduction().is_none());
                assert_eq!(e.document.project.resolved_reproduction(), Some(repaired));
            });
        }
    });
}

#[test]
fn colour_print_starts_paper_only_and_bypasses_as_a_whole() {
    fixture_editor(|mut h, _| {
        let input = h.read(|e| e.document.project.input.clone());
        let texture = h.read(|e| e.document.project.rendering.grain);
        let original = h.read(|e| e.document.state.project.clone());
        assert!(original.rendering.reproduction.is_none());
        assert!(h.query_by_label("Paper").is_none());
        assert!(h.query_by_label("Simulated negative").is_none());
        choose_component(&mut h, "Process", "Colour print");
        h.read(|e| {
            assert_eq!(
                prepared_colour(e),
                Some(Selection {
                    negative: None,
                    paper: Paper::default()
                })
            )
        });
        choose_component(&mut h, "Simulated negative", "Kodak Portra 400");
        h.read(|e| {
            let selected = prepared_colour(e).unwrap();
            assert_eq!(selected.negative, Negative::from_id("kodak_portra_400"));
            assert_eq!(selected.paper, Paper::default());
            assert_eq!(e.document.project.input, input);
        });
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Paper")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Paper")
            .click();
        h.step();
        h.step();
        assert!(h.query_by_label("None").is_none());
        let print_film = Paper::from_id("kodak_2383").unwrap().name();
        h.get_by_label(print_film).scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_label(print_film).click();
        h.step();
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            let s = prepared_colour(e).unwrap();
            assert_eq!(s.negative, Negative::from_id("kodak_portra_400"));
            assert_eq!(s.paper, Paper::from_id("kodak_2383").unwrap());
        });
        choose_component(&mut h, "Simulated negative", "None");
        h.read(|e| {
            let s = prepared_colour(e).unwrap();
            assert_eq!(s.negative, None);
            assert_eq!(s.paper, Paper::from_id("kodak_2383").unwrap());
            assert_eq!(e.document.project.rendering.grain, texture);
        });
        for paper in Paper::all() {
            choose_component(&mut h, "Paper", paper.name());
            h.read(|e| {
                let asset = e.document.project.reproduction_asset().unwrap();
                let selection = prepared_colour(e).unwrap();
                assert_eq!(selection.negative, None);
                assert_eq!(selection.paper, paper);
                assert_eq!(asset.lut().size(), DEFAULT_GRID);
            });
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("paper-only.antitone");
        let accepted = h.read(|e| e.document.state.project.clone());
        h.enter(|e, cx| e.save_project(path.clone(), crate::project::Save::New, None, cx));
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|e| assert!(!e.document.dirty() && !e.dialogs.is_open()));
        let reopened = crate::project::Project::load(&path).unwrap();
        assert_eq!(
            reopened.rendering.reproduction,
            accepted.rendering.reproduction
        );
        let treated = directory.path().join("treated.tif");
        h.enter(|e, cx| {
            e.export(
                treated.clone(),
                OutputFormat::Tiff(OutputTarget::Srgb),
                Overwrite::Refuse,
                cx,
            )
        });
        acknowledge_export(&mut h);
        choose_component(&mut h, "Process", "None");
        h.read(|e| assert!(e.document.project.rendering.reproduction.is_none()));
        let bypassed = directory.path().join("bypassed.tif");
        h.enter(|e, cx| {
            e.export(
                bypassed.clone(),
                OutputFormat::Tiff(OutputTarget::Srgb),
                Overwrite::Refuse,
                cx,
            )
        });
        acknowledge_export(&mut h);
        assert_ne!(tiff_codes(&treated), tiff_codes(&bypassed));
        open_project(&mut h, path);
        h.get_by_label("Discard changes").click();
        h.step();
        wait_for(&mut h, |e| {
            !e.interaction_blocked() && e.document.visit.canvas.ready.is_some()
        });
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert_eq!(
                e.document.project.rendering.reproduction,
                accepted.rendering.reproduction
            )
        });
        // Switching interpretation uses production redevelop/admission, not a test-only input mutation.
        h.enter(|e, cx| e.apply_input(crate::processing::InputSettings::Digital {}, cx));
        wait_for(&mut h, |e| {
            !e.interaction_blocked()
                && e.document.project.input == crate::processing::InputSettings::Digital {}
        });
        paint_until(&mut h, positive_ready);
        choose_component(&mut h, "Paper", Paper::default().name());
        h.read(|e| {
            let s = prepared_colour(e).unwrap();
            assert_eq!(s.negative, None);
            assert_eq!(s.paper, Paper::default());
        });
        if let Some(output) = std::env::var_os("ANTITONE_UI_CAPTURE") {
            let folder = PathBuf::from(output);
            std::fs::create_dir_all(&folder).unwrap();
            h.render()
                .unwrap()
                .save(folder.join("photochemical-selectors.png"))
                .unwrap();
        }
    });
}

#[test]
fn pending_material_preparation_allows_lut_acceptance_and_cancel_only_retires_materials() {
    fixture_editor(|mut h, _| {
        let accepted = constant_asset(0.4);
        h.enter(|e, cx| e.select_treatment(treatments::Source::Loaded(accepted.clone()), cx));
        paint_until(&mut h, positive_ready);
        let before = h.read(|e| e.document.project.clone());
        let selected = constant_asset(0.7);
        h.update(|e| e.treatments.loaded.push(selected.clone()));
        let (send, receive) = mpsc::channel();
        let (finished, done) = mpsc::channel();
        let fired = Arc::new(AtomicBool::new(false));
        let prepared = Arc::new(AtomicBool::new(false));
        let observed = prepared.clone();
        h.update(|e| {
            e.treatments
                .services
                .as_mut()
                .unwrap()
                .observe_prepared(Arc::new(move |valid, stop| {
                    if fired.swap(true, Ordering::AcqRel) {
                        return;
                    }
                    assert!(valid);
                    send.send(stop.clone()).unwrap();
                    observed.store(true, Ordering::Release);
                    let deadline = Instant::now() + Duration::from_secs(90);
                    while !stop.is_cancelled() {
                        assert!(
                            Instant::now() < deadline,
                            "paused selection was not retired"
                        );
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    let _ = finished.send(());
                }))
        });
        h.enter(|e, cx| {
            e.select_treatment(
                treatments::Source::Reproduction(
                    Selection {
                        negative: Negative::from_id("kodak_portra_400"),
                        paper: Paper::default(),
                    }
                    .into(),
                ),
                cx,
            )
        });
        wait_for_with_timeout(&mut h, Duration::from_secs(90), |_| {
            prepared.load(Ordering::Acquire)
        });
        let stop = receive.recv_timeout(Duration::from_secs(5)).unwrap();
        h.read(|e| assert_eq!(e.document.project, before));
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "LUT")
            .scroll_to_me();
        h.run_steps(12);
        assert!(
            !h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "LUT")
                .accesskit_node()
                .is_disabled()
        );
        let request = h.read(|e| {
            e.document
                .reproduction
                .pending
                .as_ref()
                .unwrap()
                .activity
                .clone()
        });
        choose(&mut h, selected.name());
        wait_for(&mut h, |e| {
            e.document.lut.pending.is_none()
                && e.document.project.rendering.lut.as_ref() == Some(&selected)
        });
        let mut expected = before.clone();
        expected.rendering.lut = Some(selected.clone());
        h.read(|e| {
            assert_eq!(
                e.document.reproduction.pending.as_ref().unwrap().activity,
                request
            );
            assert_eq!(e.document.project, expected);
        });
        h.get_by_label("Cancel Reproduction preparation").click();
        h.step();
        paint_until(&mut h, positive_ready);
        assert!(stop.is_cancelled());
        done.recv_timeout(Duration::from_secs(5)).unwrap();
        h.read(|e| assert_eq!(e.document.project, expected));
        choose_component(&mut h, "Process", "Colour print");
        h.read(|e| {
            assert_eq!(e.document.project.rendering.lut.as_ref(), Some(&selected));
            assert!(e.document.project.rendering.reproduction.is_some());
        });
        choose(&mut h, "None");
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert!(e.document.project.rendering.lut.is_none());
            assert!(e.document.project.rendering.reproduction.is_some());
        });
    });
}
