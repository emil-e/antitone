use super::workflow::enter_numeric;
use super::*;

fn set_relative_slopes(editor: &mut Editor) {
    editor.set_balance(Balance {
        warmth: 0.1,
        tint: -0.05,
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
        h.update(set_relative_slopes);
        let mut project = h.read(|editor| editor.document.accepted().project.clone());
        assert_eq!(project.input.film_baseline().wb, Balance::default());

        // Establish the delta with no initial WB offset.
        enter_numeric(&mut h, "Gamma", "0.9");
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
        h.read(|editor| {
            assert!(editor.document.negative.hold_midtone_colour);
            assert_eq!(editor.input().gamma(), 0.9);
            let accepted = editor.input().film_baseline().wb;
            assert!((accepted.warmth - expected.warmth).abs() < 1e-6);
            assert!((accepted.tint - expected.tint).abs() < 1e-6);
        });
    });
}

#[test]
fn the_balance_wheel_previews_both_settings_and_each_edit_undoes_as_a_pair() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        let before = h.read(|editor| editor.document.accepted().project.clone());

        h.get_by_label("Gamma balance wheel").scroll_to_me();
        h.try_run_realtime().unwrap();
        let start = h.get_by_label("Gamma balance wheel").rect().center();
        let end = start + egui::vec2(9., -4.);
        h.hover_at(start);
        h.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.hover_at(end);
        h.step();
        let preview = h.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            let preview = editor.document.project_snapshot();
            assert_ne!(preview.input.gamma_balance(), before.input.gamma_balance());
            assert_ne!(
                preview.input.film_baseline().wb,
                before.input.film_baseline().wb
            );
            preview
        });
        h.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        h.read(|editor| assert_eq!(editor.document.accepted().project, preview));

        enter_numeric(&mut h, "Gamma", "0.9");
        h.read(|editor| {
            assert_eq!(editor.input().gamma(), 0.9);
            assert_ne!(
                editor.input().film_baseline().wb,
                preview.input.film_baseline().wb
            );
        });
        for expected in [preview, before] {
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
            h.step();
            wait_for(&mut h, |editor| !editor.interaction_blocked());
            h.read(|editor| assert_eq!(editor.document.accepted().project, expected));
        }
    });
}

#[test]
fn gamma_pivot_is_on_by_default_and_can_be_bypassed_without_a_project_edit() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        h.update(set_relative_slopes);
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
        let adjusted = h.read(|editor| {
            assert!(editor.document.negative.hold_midtone_colour);
            assert!(editor.document.viewer.visit.picker.display().is_none());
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
            assert!(!editor.document.negative.hold_midtone_colour);
            assert_eq!(editor.document.accepted().project, adjusted);
        });
        enter_numeric(&mut h, "Gamma", "0.8");
        h.read(|editor| {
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
        let photo = editor
            .document
            .accepted()
            .find_photo(ready.key().path())
            .unwrap();
        let capture = &ready;
        let recipe = editor.document.photograph_for(photo).unwrap();
        let source = &recipe.neutral.source;
        let samples = crate::editor::measurement::query::Samples::new(
            editor.gpu.as_ref().unwrap(),
            source,
            coverage,
            &|| false,
        )
        .unwrap();
        let field = editor.correction().gpu().unwrap();
        let light = source.original(capture, field.clone()).unwrap();
        let roll = crate::photographic::graph::measured_baseline(light, field, &recipe).unwrap();
        let mean = samples.mean(roll, &|| false).unwrap();
        let cones = crate::color::ap1_to_cones() * mean;
        cones / cones.y
    })
}

#[test]
fn gamma_and_save_need_no_pixels_from_the_loading_photo() {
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
                .is_some_and(|ready| ready.key().path().file_name().unwrap() == "patches.dng")
        });
        stage(&mut h, "Conversion");

        let backend = h.read(|editor| editor.capture_backend.clone().unwrap());
        let file = capture_loading::FileKey::new(&second);
        let (provider, held) = ProviderFixture::holding(backend, move |key, priority| {
            key.file() == &file && priority == capture_loading::Priority::Foreground
        });
        h.update(|editor| {
            editor.document.fixture().path = Some(destination.clone());
            editor.document.cache = Arc::new(crate::capture::PixelCache::new(0));
            editor.set_capture_backend(Some(provider), None);
            set_relative_slopes(editor);
        });
        h.get_by_label("cold-source.dng").click();
        h.step();
        let request = held.wait_in(&mut h.application, Duration::from_secs(15));
        h.read(|editor| {
            assert!(!editor.interaction_blocked() && editor.document.view().loaded().is_none())
        });
        enter_numeric(&mut h, "Gamma", "0.9");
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

            editor.document.accepted().project.input.clone()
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
        assert_eq!(saved.input, accepted);
        h.read(|editor| assert!(!editor.editing()));
    });
}

#[test]
fn manual_wb_becomes_the_new_pivot_colour_and_reopen_restores_the_saved_pair() {
    let directory = tempfile::tempdir().unwrap();
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        save_capture(&h.render().unwrap(), "gamma-midtone-lock-on");
        h.get_by_label("Gamma balance wheel").scroll_to_me();
        h.try_run_realtime().unwrap();
        let center = h.get_by_label("Gamma balance wheel").rect().center();
        drag(&mut h, center, center + egui::vec2(9., -4.));
        let wheel = h.read(|editor| editor.document.accepted().project.clone());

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
        let manually_adjusted =
            h.read(|editor| editor.document.accepted().project.input.film_baseline().wb);
        enter_numeric(&mut h, "Gamma", "0.8");
        h.read(|editor| {
            assert_ne!(
                editor.document.accepted().project.input.film_baseline().wb,
                manually_adjusted
            )
        });

        // A round trip in gamma must return to the manual WB, not the pre-edit value.
        let balance = h.read(|editor| editor.gamma_balance());
        enter_numeric(&mut h, "Gamma", &wheel.input.gamma().to_string());
        let final_grade = h.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input.gamma(),
                wheel.input.gamma()
            );
            assert_eq!(editor.gamma_balance(), balance);
            let wb = editor.input().film_baseline().wb;
            assert!((wb.warmth - manually_adjusted.warmth).abs() < 1e-12);
            assert!((wb.tint - manually_adjusted.tint).abs() < 1e-12);
            editor.document.accepted().project.clone()
        });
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
        h.read(|editor| assert!(!editor.document.negative.hold_midtone_colour));
        open_project(&mut h, path);
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.read(|editor| {
            assert!(editor.document.negative.hold_midtone_colour);
            assert_eq!(editor.document.accepted().project.input, final_grade.input);
            assert_eq!(
                editor.document.accepted().project.input.film_baseline(),
                final_grade.input.film_baseline()
            );
        });
    });
}

fn hold_gamma_slider(h: &mut Harness<'_, Editor>) -> egui::Pos2 {
    h.get_by_role_and_label(egui::accesskit::Role::Slider, "Gamma")
        .scroll_to_me();
    h.try_run_realtime().unwrap();
    let track = h
        .get_by_role_and_label(egui::accesskit::Role::Slider, "Gamma")
        .rect();
    let point = egui::pos2(track.left() + track.width() * 0.75, track.center().y);
    h.event(egui::Event::PointerMoved(point));
    h.event(egui::Event::PointerButton {
        pos: point,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    point
}

#[test]
fn hiding_the_gamma_slider_in_the_release_pass_discards_the_preview() {
    for release_before_hiding in [false, true] {
        tools::calibrated_harness(|mut h| {
            stage(&mut h, "Conversion");
            h.update(set_relative_slopes);
            let before = h.read(|editor| editor.document.accepted().project.clone());
            let point = hold_gamma_slider(&mut h);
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
            h.input_mut().events.push(egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            if release_before_hiding {
                h.step();
            }
            h.key_press(egui::Key::F);
            h.step();
            h.read(|editor| {
                assert!(editor.fullscreen.is_some());
                assert!(!editor.editing());
                let expected = if release_before_hiding {
                    preview
                } else {
                    before
                };
                assert_eq!(editor.document.accepted().project, expected);
                assert_eq!(editor.document.project_snapshot(), expected);
            });
        });
    }
}
