use super::workflow::enter_numeric;
use super::*;

#[test]
fn gamma_calculation_preserves_independent_control_updates_with_a_tiny_mask() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Exposure")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Exposure")
            .click();
        h.try_run_realtime().unwrap();
        let tiny_mask = h.update(|editor| {
            let source = editor.document.view().id().unwrap();
            let id = editor
                .document
                .fixture()
                .project
                .source_mut(source)
                .unwrap()
                .adjustment_layers
                .as_mut()
                .unwrap()
                .add(
                    "Tiny mask".into(),
                    crate::adjustment_layers::AdjustmentLayer {
                        mask: crate::adjustment_layers::AdjustmentLayerCoverage::Radial {
                            center: crate::geometry::SourcePoint([216., 88.]),
                            radii: [f64::MIN_POSITIVE, 1.],
                            angle: 0.,
                            feather: 0.5,
                        },
                        ..crate::adjustment_layers::AdjustmentLayer::global(GradeSettings {
                            exposure: 1.,
                            ..Default::default()
                        })
                    },
                )
                .unwrap();
            prepare_positive(editor).unwrap();
            id
        });
        let before = h.read(|editor| editor.document.accepted().project.clone());
        let gate = crate::editor::measurement::testing::Gate::default();
        h.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        enter_numeric(&mut h, "Gamma", "0.9");
        let solve = gate.next(&mut h.application);
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        assert!(
            !h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .accesskit_node()
                .is_disabled()
        );
        enter_numeric(&mut h, "Exposure", "0.75");
        let exposure = h.read(|editor| {
            assert!(editor.document.gamma_pivot.calculating());
            assert!(!editor.editing());
            let mut expected = before.input.clone();
            expected.film_baseline_mut().unwrap().exposure = 0.75;
            assert_eq!(editor.document.accepted().project.input, expected);
            editor.document.accepted().project.clone()
        });
        solve.run();
        wait_gamma(&mut h);
        h.try_run_realtime().unwrap();
        assert!(
            !h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .accesskit_node()
                .is_disabled()
        );
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.9);
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                before.input.film_baseline().wb
            );
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .exposure,
                0.75
            );
        });
        for expected in [exposure, before] {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
            h.step();
            wait_for(&mut h, |editor| !editor.interaction_blocked());
            h.read(|editor| assert_eq!(editor.document.accepted().project, expected));
        }
        h.update(|editor| {
            editor
                .edit_adjustment_layers(|layers| layers.remove(tiny_mask))
                .unwrap()
        });
        workflow::wait_settled(&mut h);
    });
}

#[test]
fn gamma_calculation_preserves_a_newer_noise_reduction_edit() {
    use egui::accesskit::Role;

    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        let gate = crate::editor::measurement::testing::Gate::default();
        h.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        enter_numeric(&mut h, "Gamma", "0.9");
        let solve = gate.next(&mut h.application);

        scroll_to_control(&mut h, Role::Button, "Noise Reduction");
        h.get_by_role_and_label(Role::Button, "Noise Reduction")
            .click();
        h.step();
        enter_numeric(&mut h, "Chroma", "55");
        h.read(|editor| {
            assert!(editor.document.gamma_pivot.calculating());
            assert_eq!(editor.input().noise_reduction().unwrap().chroma, 0.55);
        });
        solve.run();
        wait_gamma(&mut h);
        h.read(|editor| {
            let input = editor.document.accepted().project.input.clone();
            assert_eq!(input.gamma(), 0.9);
            assert_eq!(input.noise_reduction().unwrap().chroma, 0.55);
        });
    });
}

fn click_pin(h: &mut Harness<'_, Editor>) {
    let role = egui::accesskit::Role::Button;
    scroll_to_control(h, role, "Hold midtone colour");
    let button = h.get_by_role_and_label(role, "Hold midtone colour");
    assert!(!button.accesskit_node().is_disabled());
    button.click();
    h.step();
}

#[test]
fn extended_film_wb_edit_changes_the_measured_baseline_prefix() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        let patch = Rect {
            x: 216,
            y: 88,
            width: 16,
            height: 16,
        };
        let before = roll_colour(&h, patch);
        h.get_by_label("White balance wheel").scroll_to_me();
        h.try_run_realtime().unwrap();
        let role = egui::accesskit::Role::SpinButton;
        let number = h
            .get_all_by_role_and_label(role, "Warmth")
            .find(|node| node.accesskit_node().min_numeric_value() == Some(-1.5))
            .expect("expanded Roll Warmth editor");
        number.click();
        h.step();
        h.event(egui::Event::Text("-1.25".into()));
        h.key_press(egui::Key::Enter);
        h.step();
        h.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .wb
                    .warmth,
                -1.25,
                "{}",
                editor.status
            );
            assert_eq!(editor.gamma_balance(), Balance::default());
        });
        let after = roll_colour(&h, patch);
        assert!((after.x / before.x - (-1.25_f64 / 2_f64.sqrt()).exp()).abs() < 1e-5);
        assert!((after.z / before.z - (1.25_f64 / 2_f64.sqrt()).exp()).abs() < 1e-5);
    });
}

#[test]
fn gamma_pivot_compensates_from_the_rendered_baseline_after_reopen() {
    use crate::{color::FILM_WB_LIMIT, project::Save};

    tools::calibrated_harness(|mut h| {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("extended-roll.antitone");
        stage(&mut h, "Conversion");
        let mut project = h.read(|editor| editor.document.accepted().project.clone());
        assert_eq!(project.input.film_baseline().wb, Balance::default());

        // Measure the required correction on the same negative from a neutral Film baseline.
        enter_numeric(&mut h, "Gamma", "0.9");
        wait_gamma(&mut h);
        let correction = h.read(|editor| {
            assert_eq!(editor.input().gamma(), 0.9);
            editor.input().film_baseline().wb
        });
        let (axis, correction_at_edge) = if correction.warmth.abs() >= correction.tint.abs() {
            (
                &mut project.input.film_baseline_mut().unwrap().wb.warmth,
                correction.warmth,
            )
        } else {
            (
                &mut project.input.film_baseline_mut().unwrap().wb.tint,
                correction.tint,
            )
        };
        assert!(correction_at_edge.abs() > 0.001 && correction_at_edge.abs() < FILM_WB_LIMIT);
        let edge = -correction_at_edge.signum() * FILM_WB_LIMIT;
        *axis = edge * 100.;
        let expected = if correction.warmth.abs() >= correction.tint.abs() {
            Balance {
                warmth: edge + correction.warmth,
                ..correction
            }
        } else {
            Balance {
                tint: edge + correction.tint,
                ..correction
            }
        };
        project.save(&path, Save::New).unwrap();
        open_project(&mut h, path);
        if h.read(|editor| editor.dialogs.is_open()) {
            h.get_by_label("Discard changes").click();
            h.step();
        }
        wait_opened_photo(&mut h);
        stage(&mut h, "Conversion");
        h.read(|editor| {
            assert_eq!(
                editor.input().film_baseline().wb,
                project.input.film_baseline().wb
            )
        });

        enter_numeric(&mut h, "Gamma", "0.9");
        wait_gamma(&mut h);
        h.read(|editor| {
            assert!(editor.document.gamma_pivot.enabled());
            assert_eq!(editor.input().gamma(), 0.9);
            let accepted = editor.input().film_baseline().wb;
            assert!((accepted.warmth - expected.warmth).abs() < 1e-6);
            assert!((accepted.tint - expected.tint).abs() < 1e-6);
        });
    });
}

#[test]
fn gamma_pivot_is_on_by_default_and_can_be_bypassed_without_a_project_edit() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        let before = h.read(|editor| editor.document.accepted().project.clone());
        h.update(|editor| editor.set_dmin(None));
        h.step();
        assert!(
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Hold midtone colour")
                .accesskit_node()
                .is_disabled()
        );
        h.update(|editor| editor.set_dmin(before.dmin().map(DVec3::from_array)));

        enter_numeric(&mut h, "Gamma", "0.9");
        wait_gamma(&mut h);
        let adjusted = h.read(|editor| {
            assert!(editor.document.gamma_pivot.enabled());
            assert!(editor.document.visit.picker.display().is_none());
            let after = &editor.document.accepted().project;
            assert_eq!(after.input.gamma(), 0.9);
            assert_ne!(
                after.input.film_baseline().wb,
                before.input.film_baseline().wb
            );
            after.clone()
        });
        click_pin(&mut h);
        h.read(|editor| {
            assert!(!editor.document.gamma_pivot.enabled());
            assert_eq!(editor.document.accepted().project, adjusted);
        });
        enter_numeric(&mut h, "Gamma", "0.8");
        h.read(|editor| {
            assert!(!editor.document.gamma_pivot.calculating());
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.8);
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                adjusted.input.film_baseline().wb
            );
        });
    });
}

fn roll_colour(h: &Harness<'_, Editor>, patch: Rect) -> DVec3 {
    h.read(|editor| {
        let ready = editor.document.view().loaded().unwrap();
        let coverage = crate::coverage::Coverage::rectangle(patch);
        let source = editor
            .document
            .accepted()
            .find_source(ready.key.path())
            .unwrap();
        let developed = &ready.developed;
        let recipe = editor.document.photograph_for(source).unwrap();
        let samples = crate::editor::measurement::query::Samples::new(
            editor.gpu.as_ref().unwrap(),
            developed,
            editor.correction().gpu().unwrap(),
            coverage,
            &|| false,
        )
        .unwrap();
        let roll = samples.baseline(&recipe).unwrap();
        let mean = samples.mean(roll, &|| false).unwrap();
        let cones = crate::color::ap1_to_cones() * mean;
        cones / cones.y
    })
}

fn wait_gamma(h: &mut Harness<'_, Editor>) {
    wait_for(h, |editor| !editor.document.gamma_pivot.calculating());
    h.read(|editor| {
        assert!(
            !editor.status.get().starts_with("Edit rejected:"),
            "{}",
            editor.status
        )
    });
}

#[test]
fn save_captures_accepted_values_during_gamma_calculation_and_source_preparation() {
    use crate::editor::source::provider_fixture::ProviderFixture;
    let directory = tempfile::tempdir().unwrap();
    let second = directory.path().join("cold-source.dng");
    std::fs::copy(fixture("illuminated-patches.dng"), &second).unwrap();
    let destination = directory.path().join("deferred.antitone");
    tools::calibrated_harness(|mut h| {
        h.enter(|editor, cx| editor.add_raws(vec![second.clone()], cx));
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.get_by_label("patches.dng").click();
        h.step();
        wait_for(&mut h, |editor| {
            editor
                .document
                .view()
                .loaded()
                .is_some_and(|ready| ready.key.path().file_name().unwrap() == "patches.dng")
        });
        stage(&mut h, "Conversion");

        let backend = h.read(|editor| editor.source_backend.clone().unwrap());
        let path = second.clone();
        let (provider, held) = ProviderFixture::holding(backend, move |key, priority| {
            key.path() == path && priority == source_loading::Priority::Foreground
        });
        let gamma = crate::editor::measurement::testing::Gate::default();
        h.update(|editor| {
            editor.document.fixture().path = Some(destination.clone());
            editor.document.cache = Arc::new(crate::source::PixelCache::new(0));
            editor.set_source_backend(Some(provider), None);
            editor.document.gamma_pivot.edit_gate = Some(gamma.clone());
        });
        let before = h.read(|editor| {
            (
                editor.document.accepted().project.input.clone(),
                editor.document.accepted().project.input.film_baseline(),
            )
        });
        enter_numeric(&mut h, "Gamma", "0.9");
        let solve = gamma.next(&mut h.application);
        native_file_action(&mut h, crate::platform::menu::Action::Save);
        wait_for(&mut h, |editor| {
            destination.exists()
                && !editor.document.write.pending()
                && !editor.document.files.pending()
        });
        let first_saved = crate::project::Project::load(&destination).unwrap();
        assert_eq!(
            (first_saved.input.clone(), first_saved.input.film_baseline()),
            before,
            "a private calculation does not alter the snapshot"
        );
        h.read(|editor| {
            assert!(editor.document.gamma_pivot.calculating());
            assert!(!editor.editing());
            assert!(
                editor
                    .application_menu_state()
                    .enabled(crate::platform::menu::Action::Save)
            );
        });
        h.get_by_label("cold-source.dng").click();
        h.step();
        let request = held.wait_in(&mut h.application, Duration::from_secs(15));
        h.read(|editor| {
            assert!(!editor.interaction_blocked() && editor.document.view().loaded().is_none())
        });
        solve.run();
        wait_gamma(&mut h);
        h.run_steps(3);
        let accepted = h.read(|editor| {
            assert!(
                editor.document.view().loading(),
                "source preparation is still parked after gamma accepts"
            );
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.9);
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                Balance::default()
            );

            (
                editor.document.accepted().project.input.clone(),
                editor.document.accepted().project.input.film_baseline(),
            )
        });
        native_file_action(&mut h, crate::platform::menu::Action::Save);
        wait_for(&mut h, |editor| {
            destination.exists() && !editor.document.write.pending()
        });
        h.read(|editor| {
            assert!(
                editor.document.view().loading(),
                "Save completes while independent source preparation stays parked"
            )
        });
        held.allow_future();
        assert!(
            request.resume(),
            "source request must remain live after Save"
        );
        wait_for(&mut h, |editor| {
            destination.exists()
                && !editor.interaction_blocked()
                && !editor.document.dirty()
                && !editor.document.view().loading()
        });
        let saved = crate::project::Project::load(&destination).unwrap();
        assert_eq!((saved.input.clone(), saved.input.film_baseline()), accepted);
        h.read(|editor| assert!(!editor.editing()));
    });
}

#[test]
fn a_committed_gamma_solve_survives_browsing_tabs_and_hidden_controls() {
    let directory = tempfile::tempdir().unwrap();
    let second = directory.path().join("second.dng");
    std::fs::copy(fixture("illuminated-patches.dng"), &second).unwrap();
    tools::calibrated_harness(|mut h| {
        h.enter(|editor, cx| editor.add_raws(vec![second.clone()], cx));
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.get_by_label("patches.dng").click();
        h.step();
        wait_for(&mut h, |editor| {
            editor
                .document
                .view()
                .loaded()
                .is_some_and(|ready| ready.key.path().file_name().unwrap() == "patches.dng")
        });
        h.update(|editor| {
            let id = editor.document.accepted().project.sources[1].id;
            let mut document = editor.document.fixture();
            let source = document.project.source_mut(id).unwrap();
            let layers = source.adjustment_layers.as_mut().unwrap();
            layers
                .edit(layers.records()[0].id, |layer| layer.grade.exposure = -1.75)
                .unwrap();
        });
        let photos = h.read(|editor| editor.document.accepted().project.sources.clone());
        assert_ne!(photos[0].adjustment_layers, photos[1].adjustment_layers);
        stage(&mut h, "Conversion");
        let gate = crate::editor::measurement::testing::Gate::default();
        h.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        enter_numeric(&mut h, "Gamma", "0.9");
        let solve = gate.next(&mut h.application);
        h.get_by_label("second.dng").click();
        h.step();
        wait_for(&mut h, |editor| {
            editor
                .document
                .view()
                .loaded()
                .is_some_and(|ready| ready.key.path() == second)
        });
        h.read(|editor| {
            assert!(editor.document.gamma_pivot.calculating());
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.75);
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                Balance::default()
            );
            assert_eq!(editor.document.accepted().project.sources, photos);
            assert_eq!(editor.photo_settings().exposure, -1.75);
        });
        for tab in ["Photo", "Rendering"] {
            stage(&mut h, tab);
            h.read(|editor| assert!(editor.document.gamma_pivot.calculating()));
        }
        h.key_press(egui::Key::F);
        h.step();
        h.read(|editor| {
            assert!(editor.fullscreen.is_some());
            assert!(editor.document.gamma_pivot.calculating());
        });
        solve.run();
        wait_gamma(&mut h);
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.9);
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                Balance::default()
            );
            assert_eq!(editor.document.accepted().project.sources, photos);
            assert!(editor.document.gamma_pivot.enabled());
        });
    });
}

#[test]
fn a_gamma_balance_wheel_can_continue_its_own_drag_while_compensation_is_pending() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        h.get_by_label("Gamma balance wheel").scroll_to_me();
        h.try_run_realtime().unwrap();
        let before = h.read(|editor| editor.document.accepted().project.clone());
        let start = h.get_by_label("Gamma balance wheel").rect().center();
        let gate = crate::editor::measurement::testing::Gate::default();
        h.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        let middle = start + egui::vec2(7., -3.);
        h.input_mut().events.extend([
            egui::Event::PointerMoved(start),
            egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerMoved(middle),
        ]);
        h.step();
        h.step();
        let first = gate.next(&mut h.application);
        let first_request = h.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.document.project_snapshot().input, before.input);
            assert_eq!(
                editor.document.project_snapshot().input.film_baseline(),
                before.input.film_baseline()
            );
            editor.document.gamma_pivot.requested_gamma().unwrap()
        });
        assert!(
            !h.get_by_label("Gamma balance wheel")
                .accesskit_node()
                .is_disabled(),
            "the owning wheel stays usable"
        );
        let end = start + egui::vec2(6., -2.);
        h.event(egui::Event::PointerMoved(end));
        h.step();
        let second = gate.next(&mut h.application);
        h.read(|editor| {
            assert_ne!(
                editor.document.gamma_pivot.requested_gamma().unwrap(),
                first_request
            );
            assert_eq!(editor.document.accepted().project, before);
        });
        wait_for(&mut h, |_| first.cancelled.is_cancelled());
        let completed = first.completed.clone();
        first.run();
        completed.wait(&mut h.application);
        h.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.read(|editor| assert_eq!(editor.document.accepted().project, before));
        second.run();
        wait_gamma(&mut h);
        h.read(|editor| {
            assert_ne!(editor.document.accepted().project.input, before.input);
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                before.input.film_baseline().wb
            );
            assert!(!editor.editing());
        });
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.step();
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn gamma_pivot_numeric_wheel_history_and_reopen() {
    let directory = tempfile::tempdir().unwrap();
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        // The crop lies wholly inside one authored, flat-colour tile. Midtone selection
        // cannot change the tile's colour, so the measured Roll prefix should stay fixed.
        let patch = Rect {
            x: 216,
            y: 88,
            width: 16,
            height: 16,
        };
        h.update(|editor| *editor.photo_crop_mut() = Some(crate::crop::Crop::from_region(patch)));
        h.step();
        let mut held = roll_colour(&h, patch);
        assert!((held - DVec3::ONE).abs().max_element() > 0.1);
        let before = h.read(|editor| editor.document.accepted().project.clone());
        save_capture(&h.render().unwrap(), "gamma-midtone-lock-on");

        let path = directory.path().join("pivot.antitone");
        let gate = crate::editor::measurement::testing::Gate::default();
        h.update(|editor| {
            editor.document.fixture().path = Some(path.clone());
            editor.document.gamma_pivot.edit_gate = Some(gate.clone());
        });
        enter_numeric(&mut h, "Gamma", "0.9");
        let solve = gate.next(&mut h.application);
        native_file_action(&mut h, crate::platform::menu::Action::Save);
        h.read(|editor| {
            assert!(editor.document.gamma_pivot.calculating());
            assert_eq!(editor.document.accepted().project.input, before.input);
        });
        wait_for(&mut h, |editor| {
            path.exists() && !editor.document.write.pending() && !editor.document.files.pending()
        });
        let frozen = crate::project::Project::load(&path).unwrap();
        assert_eq!(
            (frozen.input.clone(), frozen.input.film_baseline()),
            (before.input.clone(), before.input.film_baseline()),
            "Save captures the accepted pair, not the pending proposal"
        );
        solve.run();
        wait_gamma(&mut h);
        native_file_action(&mut h, crate::platform::menu::Action::Save);
        wait_for(&mut h, |editor| {
            path.exists() && !editor.interaction_blocked() && !editor.document.dirty()
        });
        let saved = crate::project::Project::load(&path).unwrap();
        h.read(|editor| {
            assert_eq!(
                saved.input.clone(),
                editor.document.accepted().project.input
            );
            assert_eq!(
                saved.input.film_baseline(),
                editor.document.accepted().project.input.film_baseline()
            );
        });
        h.update(|editor| editor.document.gamma_pivot.edit_gate = None);
        let numeric = h.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.9);
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                before.input.film_baseline().wb
            );
            editor.document.accepted().project.clone()
        });
        assert!((roll_colour(&h, patch) - held).abs().max_element() < 1e-4);
        // The actual production wheel must change both accepted curve balance and Film WB.
        h.get_by_label("Gamma balance wheel").scroll_to_me();
        h.try_run_realtime().unwrap();
        let center = h.get_by_label("Gamma balance wheel").rect().center();
        drag(&mut h, center, center + egui::vec2(9., -4.));
        wait_gamma(&mut h);
        let wheel = h.read(|editor| {
            assert_ne!(editor.document.accepted().project.input, numeric.input);
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                numeric.input.film_baseline().wb
            );
            editor.document.accepted().project.clone()
        });
        assert!((roll_colour(&h, patch) - held).abs().max_element() < 1e-4);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.step();
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.read(|editor| assert_eq!(editor.document.accepted().project, numeric));
        h.key_press_modifiers(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::Z,
        );
        h.step();
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.read(|editor| assert_eq!(editor.document.accepted().project, wheel));

        h.get_by_label("White balance wheel").scroll_to_me();
        h.try_run_realtime().unwrap();
        let warmth = h.read(|editor| {
            editor
                .document
                .accepted()
                .project
                .input
                .film_baseline()
                .wb
                .warmth
        });
        let mut rows = h
            .get_all_by_role_and_label(egui::accesskit::Role::SpinButton, "Warmth")
            .filter(|node| node.accesskit_node().numeric_value() == Some(warmth));
        let row = rows.next().expect("visible Film WB warmth");
        assert!(
            rows.next().is_none(),
            "fixture must distinguish WB from gamma balance"
        );
        row.click();
        drop(rows);
        h.step();
        h.event(egui::Event::Text("0.25".into()));
        h.key_press(egui::Key::Enter);
        h.step();
        h.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .wb
                    .warmth,
                0.25
            )
        });
        let shifted = roll_colour(&h, patch);
        assert!((shifted - held).abs().max_element() > 0.01);
        held = shifted;
        let manually_adjusted =
            h.read(|editor| editor.document.accepted().project.input.film_baseline().wb);
        enter_numeric(&mut h, "Gamma", "0.8");
        wait_gamma(&mut h);
        h.read(|editor| {
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                manually_adjusted
            )
        });

        assert!((roll_colour(&h, patch) - held).abs().max_element() < 1e-4);
        let balance = h.read(|editor| editor.gamma_balance());
        enter_numeric(
            &mut h,
            "Gamma",
            &crate::processing::DEFAULT_GAMMA.to_string(),
        );
        wait_gamma(&mut h);
        let final_grade = h.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input.gamma(),
                crate::processing::DEFAULT_GAMMA
            );
            assert_eq!(editor.gamma_balance(), balance);
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                wheel.input.film_baseline().wb
            );
            editor.document.accepted().project.clone()
        });
        assert!((roll_colour(&h, patch) - held).abs().max_element() < 1e-4);
        h.update(|editor| {
            editor.document.fixture().path = Some(directory.path().join("pivot.antitone"))
        });
        save_existing_project(&mut h);
        let path = h.read(|editor| editor.document.accepted().path.clone().unwrap());
        let saved = crate::project::Project::load(&path).unwrap();
        assert_eq!(saved.input.clone(), final_grade.input);
        assert_eq!(
            saved.input.film_baseline(),
            final_grade.input.film_baseline()
        );
        click_pin(&mut h);
        h.read(|editor| assert!(!editor.document.gamma_pivot.enabled()));
        open_project(&mut h, path);
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.read(|editor| {
            assert!(editor.document.gamma_pivot.enabled());
            assert_eq!(editor.document.accepted().project.input, final_grade.input);
            assert_eq!(
                editor.document.accepted().project.input.film_baseline(),
                final_grade.input.film_baseline()
            );
        });
    });
}

#[test]
fn orientation_during_gamma_preparation_is_preserved_by_narrow_publication() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        show_scan_geometry(&mut h);
        let before = h.read(|editor| editor.document.accepted().project.clone());
        let gate = crate::editor::measurement::testing::Gate::default();
        h.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        enter_numeric(&mut h, "Gamma", "0.9");
        let solve = gate.next(&mut h.application);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Turn scans right")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Turn scans right")
            .click();
        h.step();
        let oriented = h.read(|editor| {
            assert_ne!(
                editor.document.accepted().project.input.scan_orientation(),
                before.input.scan_orientation()
            );
            let mut expected = before.input.clone();
            *expected.scan_orientation_mut().unwrap() =
                editor.document.accepted().project.input.scan_orientation();
            assert_eq!(editor.document.accepted().project.input, expected);
            assert!(editor.document.gamma_pivot.calculating());
            assert!(!editor.editing());
            editor.document.accepted().project.clone()
        });
        assert!(!solve.cancelled.is_cancelled());
        let completed = solve.completed.clone();
        solve.run();
        completed.wait(&mut h.application);
        wait_for(&mut h, |editor| !editor.document.gamma_pivot.calculating());
        for _ in 0..3 {
            h.step();
        }
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.9);
            assert_eq!(
                editor.document.accepted().project.input.scan_orientation(),
                oriented.input.scan_orientation()
            );
        });
        for expected in [oriented, before] {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
            h.step();
            wait_for(&mut h, |editor| !editor.interaction_blocked());
            h.read(|editor| assert_eq!(editor.document.accepted().project, expected));
        }
    });
}

fn hold_gamma_slider(
    h: &mut Harness<'_, Editor>,
) -> (egui::Pos2, crate::editor::measurement::testing::Call) {
    h.get_by_role_and_label(egui::accesskit::Role::Slider, "Gamma")
        .scroll_to_me();
    h.try_run_realtime().unwrap();
    let track = h
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Gamma")
        .rect();
    let point = egui::pos2(track.left() + track.width() * 0.75, track.center().y);
    let gate = crate::editor::measurement::testing::Gate::default();
    h.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
    h.event(egui::Event::PointerMoved(point));
    h.event(egui::Event::PointerButton {
        pos: point,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    (point, gate.next(&mut h.application))
}

#[test]
fn solved_gamma_previews_the_pair_until_the_slider_releases() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        let before = h.read(|editor| editor.document.accepted().project.clone());
        let (point, solve) = hold_gamma_slider(&mut h);
        solve.run();
        wait_gamma(&mut h);
        h.step();
        let preview = h.read(|editor| {
            assert!(editor.editing());
            assert_eq!(editor.document.accepted().project, before);
            let preview = editor.document.project_snapshot();
            assert_ne!(preview.input.gamma(), before.input.gamma());
            assert_ne!(
                preview.input.film_baseline().wb,
                before.input.film_baseline().wb
            );
            preview
        });
        h.event(egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.read(|editor| {
            assert!(!editor.editing());
            assert_eq!(editor.document.accepted().project, preview);
        });
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.step();
        h.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn only_a_release_received_by_the_gamma_control_submits_its_calculation() {
    for release_before_hiding in [false, true] {
        tools::calibrated_harness(|mut h| {
            stage(&mut h, "Conversion");
            let before = h.read(|editor| editor.document.accepted().project.clone());
            let (point, solve) = hold_gamma_slider(&mut h);
            h.read(|editor| {
                assert!(
                    !editor.editing(),
                    "waiting for the first solve does not reserve an edit"
                );
                assert!(editor.document.gamma_pivot.calculating());
                assert_ne!(
                    editor.document.gamma_pivot.requested_gamma().unwrap(),
                    (before.input.gamma(), before.input.gamma_balance())
                );
                assert_eq!(editor.document.project_snapshot().input, before.input);
                assert_eq!(
                    editor.document.project_snapshot().input.film_baseline(),
                    before.input.film_baseline()
                );
                assert_eq!(editor.document.accepted().project, before);
            });
            h.input_mut().events.push(egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            if release_before_hiding {
                h.step();
            }
            // Otherwise fullscreen hides the inspector in the release pass itself.
            h.input_mut().events.extend([
                egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
                egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ]);
            h.step();
            h.read(|editor| {
                assert!(
                    editor.fullscreen.is_some(),
                    "the real hide-controls action must run"
                );
                assert!(!editor.editing());
                assert_eq!(
                    editor.document.gamma_pivot.calculating(),
                    release_before_hiding
                );
                assert!(
                    editor
                        .application_menu_state()
                        .enabled(crate::platform::menu::Action::Save)
                );
                assert_eq!(editor.document.accepted().project, before);
            });
            if !release_before_hiding {
                wait_for(&mut h, |_| solve.cancelled.is_cancelled());
                let completed = solve.completed.clone();
                solve.run();
                completed.wait(&mut h.application);
                h.step();
                h.read(|editor| assert_eq!(editor.document.accepted().project, before));
                return;
            }
            assert!(!solve.cancelled.is_cancelled());
            solve.run();
            wait_gamma(&mut h);
            let accepted = h.read(|editor| {
                assert_ne!(editor.document.accepted().project.input, before.input);
                assert_ne!(
                    editor.document.accepted().project.input.film_baseline().wb,
                    before.input.film_baseline().wb
                );
                editor.document.accepted().project.clone()
            });
            h.key_press(egui::Key::F);
            h.step();
            h.read(|editor| assert!(!editor.fullscreen_requested()));
            h.update(|editor| editor.fullscreen_changed(false));
            h.try_run_realtime().unwrap();
            h.read(|editor| {
                assert!(editor.fullscreen.is_none());
                assert!(!editor.editing());
                assert_eq!(
                    editor.document.accepted().project,
                    accepted,
                    "showing the controls preserves the completed result"
                );
            });
        });
    }
}
