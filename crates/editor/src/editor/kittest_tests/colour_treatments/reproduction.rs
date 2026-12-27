use super::*;
use crate::colour_treatments::colour_film::{Negative, Paper, Selection};

mod frontier;
mod monochrome;

fn click_component(harness: &mut Harness<'_, Editor>, label: &str, value: &str) {
    scroll_to_control(harness, egui::accesskit::Role::ComboBox, label);
    harness
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, label)
        .click();
    scroll_to_control(harness, egui::accesskit::Role::Button, value);
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, value)
        .click();
    harness.step();
}

pub(super) fn choose_component(harness: &mut Harness<'_, Editor>, label: &str, value: &str) {
    click_component(harness, label, value);
    paint_until(harness, positive_ready);
    harness.read(|editor| {
        assert!(editor.project_display_issue().is_none());
        if editor
            .document
            .accepted()
            .project
            .rendering
            .reproduction
            .is_some()
        {
            applied_reproduction(editor);
        }
    });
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

fn selected_colour(editor: &Editor) -> Option<Selection> {
    match selected_reproduction(editor)? {
        crate::colour_treatments::reproduction::Selection::ColourPrint(selection) => {
            Some(selection)
        }
        _ => None,
    }
}

#[test]
fn rapid_process_and_parameter_edits_are_individually_undoable_before_preview() {
    use crate::{colour_treatments::frontier, editor::history::Direction};
    fixture_editor(|mut h, _| {
        // Hold editor preview dispatch; thumbnail rendering can still request repaints.
        let hold = crate::background::testing::pause();
        let negative = Some(Negative::from_id("kodak_portra_400").unwrap());
        let frontier = |variant| frontier::Selection { negative, variant }.into();
        let print = |negative| {
            Selection {
                negative,
                paper: Paper::default(),
            }
            .into()
        };
        for (field, value, selection) in [
            ("Process", "Colour print", print(None)),
            ("Simulated negative", "Kodak Portra 400", print(negative)),
            ("Process", "Frontier", frontier(frontier::Variant::Standard)),
            ("Variant", "Soft", frontier(frontier::Variant::Soft)),
        ] {
            click_component(&mut h, field, value);
            h.read(|editor| assert_eq!(selected_reproduction(editor), Some(selection)));
        }
        for previous in [
            Some(frontier(frontier::Variant::Standard)),
            Some(print(negative)),
            Some(print(None)),
            None,
        ] {
            h.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
            h.read(|editor| assert_eq!(selected_reproduction(editor), previous));
        }
        drop(hold);
        paint_until(&mut h, positive_ready);
        h.read(|editor| {
            let photo_view = editor.document.view();
            let working = &photo_view.preview().working;
            let frame = working.displayed.as_ref().unwrap();
            assert!(frame.look_resources().is_empty());
        });
    });
}

#[test]
fn unavailable_medium_keeps_the_stock_when_switching_process_or_replacing_the_medium() {
    use crate::{
        colour_treatments::{frontier, reproduction::Reproduction},
        editor::history::Direction,
    };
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
                let project = &mut editor.document.fixture().project;
                project.rendering.reproduction = Some(record.clone());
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
            h.read(|e| assert_eq!(selected_reproduction(e), Some(switched)));
            h.enter(|e, cx| e.restore_history(Direction::Undo, cx));
            paint_until(&mut h, positive_ready);
            h.read(|e| {
                assert_eq!(
                    e.document
                        .accepted()
                        .project
                        .rendering
                        .reproduction
                        .as_ref(),
                    Some(&record)
                );
                let (status, error) = e
                    .preview_status()
                    .expect("displayed fallback must be explained");
                assert_eq!(status.level, ui::StatusLevel::Warning);
                assert!(error.to_string().contains("catalogue"));
                let photo_view = e.document.view();
                let working = &photo_view.preview().working;
                let view = working.displayed.as_ref().unwrap();
                assert!(view.look_resources().is_empty());
            });
            assert!(
                h.query_by_label_contains("Reproduction unavailable")
                    .is_some()
            );
            // The footer describes the painted capture while the inspector already
            // reflects an edit that will replace those pixels.
            h.update(|e| {
                e.document.fixture().project.rendering.reproduction = None;
                assert!(e.project_display_issue().is_none());
                assert!(e.preview_status().is_some());
                e.document.fixture().project.rendering.reproduction = Some(record.clone());
            });
            choose_component(&mut h, field, replacement);
            h.read(|e| {
                assert!(e.project_display_issue().is_none());
                assert!(e.preview_status().is_none());
                assert_eq!(selected_reproduction(e), Some(repaired));
            });
        }
    });
}

#[test]
fn colour_print_starts_paper_only_and_bypasses_as_a_whole() {
    fixture_editor(|mut h, _| {
        let input = h.read(|e| e.document.accepted().project.input.clone());
        let texture = h.read(|e| e.document.accepted().project.rendering.grain);
        let original = h.read(|e| e.document.accepted().project.clone());
        assert!(original.rendering.reproduction.is_none());
        assert!(h.query_by_label("Paper").is_none());
        assert!(h.query_by_label("Simulated negative").is_none());
        choose_component(&mut h, "Process", "Colour print");
        h.read(|e| {
            assert_eq!(
                selected_colour(e),
                Some(Selection {
                    negative: None,
                    paper: Paper::default()
                })
            )
        });
        choose_component(&mut h, "Simulated negative", "Kodak Portra 400");
        h.read(|e| {
            let selected = selected_colour(e).unwrap();
            assert_eq!(selected.negative, Negative::from_id("kodak_portra_400"));
            assert_eq!(selected.paper, Paper::default());
            assert_eq!(e.document.accepted().project.input, input);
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
            let s = selected_colour(e).unwrap();
            assert_eq!(s.negative, Negative::from_id("kodak_portra_400"));
            assert_eq!(s.paper, Paper::from_id("kodak_2383").unwrap());
        });
        choose_component(&mut h, "Simulated negative", "None");
        h.read(|e| {
            let s = selected_colour(e).unwrap();
            assert_eq!(s.negative, None);
            assert_eq!(s.paper, Paper::from_id("kodak_2383").unwrap());
            assert_eq!(e.document.accepted().project.rendering.grain, texture);
        });
        for paper in Paper::all() {
            choose_component(&mut h, "Paper", paper.name());
            h.read(|e| {
                let selection = selected_colour(e).unwrap();
                assert_eq!(selection.negative, None);
                assert_eq!(selection.paper, paper);
            });
        }
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("paper-only.antitone");
        let accepted = h.read(|e| e.document.accepted().project.clone());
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
            !e.interaction_blocked() && e.document.view().loaded().is_some()
        });
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert_eq!(
                e.document.accepted().project.rendering.reproduction,
                accepted.rendering.reproduction
            )
        });
        // Switching interpretation uses production redevelop/admission, not a test-only input mutation.
        h.enter(|e, cx| e.apply_input(crate::processing::InputSettings::Digital {}, cx));
        wait_for(&mut h, |e| {
            !e.interaction_blocked()
                && e.document.accepted().project.input
                    == crate::processing::InputSettings::Digital {}
        });
        paint_until(&mut h, positive_ready);
        choose_component(&mut h, "Paper", Paper::default().name());
        h.read(|e| {
            let s = selected_colour(e).unwrap();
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
fn cancelling_a_held_lut_import_keeps_the_reproduction_edited_during_it() {
    fixture_editor(|mut h, _| {
        let accepted = constant_asset(0.4);
        h.enter(|e, cx| e.select_treatment(treatments::Source::Loaded(accepted.clone()), cx));
        paint_until(&mut h, positive_ready);

        let selected = constant_asset(0.7);
        h.update(|e| {
            e.document
                .rendering
                .session
                .library
                .remember(selected.clone())
        });
        let gate = h.update(Gate::install);
        choose(&mut h, selected.name());
        let call = gate.next(&mut h.application);
        assert!(call.valid);

        click_component(&mut h, "Process", "Colour print");
        let print = Selection {
            negative: None,
            paper: Paper::default(),
        };
        h.read(|e| {
            assert_eq!(selected_colour(e), Some(print));
            assert_eq!(
                e.document.accepted().project.rendering.lut.as_ref(),
                Some(&accepted)
            );
            assert!(e.document.rendering.pending_lut().is_some());
        });
        h.get_by_label("Cancel LUT preparation").click();
        h.step();
        wait_for(&mut h, |e| e.document.rendering.pending_lut().is_none());
        assert!(call.cancelled.is_cancelled());
        call.finish();
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert_eq!(selected_colour(e), Some(print));
            assert_eq!(
                e.document.accepted().project.rendering.lut.as_ref(),
                Some(&accepted)
            );
            applied_reproduction(e);
        });
        choose(&mut h, "None");
        paint_until(&mut h, positive_ready);
        h.read(|e| {
            assert!(e.document.accepted().project.rendering.lut.is_none());
            assert_eq!(selected_colour(e), Some(print));
            applied_reproduction(e);
        });
    });
}
