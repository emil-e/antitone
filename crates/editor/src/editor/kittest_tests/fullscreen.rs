use super::*;

mod interactions;

fn native(harness: &mut Harness<'_, Editor>, fullscreen: bool) {
    harness
        .input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .fullscreen = Some(fullscreen);
}

fn window_size(harness: &mut Harness<'_, Editor>, size: egui::Vec2) {
    harness.set_size(size);
    harness
        .input_mut()
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .inner_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size));
}

fn reveal(harness: &mut Harness<'_, Editor>) {
    let canvas = harness.ctx.content_rect();
    harness.event(egui::Event::PointerMoved(egui::pos2(
        canvas.center().x,
        canvas.bottom() - 30.,
    )));
    harness.step();
}

pub(super) fn elapse(harness: &mut Harness<'_, Editor>, seconds: f64) {
    harness.input_mut().time = Some(harness.ctx.input(|input| input.time) + seconds);
    harness.step();
    harness.input_mut().time = None;
    for _ in 0..12 {
        harness.step();
    }
}

fn key(harness: &mut Harness<'_, Editor>, key: egui::Key) {
    harness.event(egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    harness.event(egui::Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
}

#[test]
fn fullscreen_widgets_fill_the_canvas_and_restore_the_workspace_at_both_densities() {
    for (layout, size, width) in [
        ("normal", egui::vec2(1100., 800.), 315.),
        ("narrow", egui::vec2(800., 600.), 270.),
    ] {
        for density in [1., 2.] {
            tools::calibrated_harness(|mut harness| {
                let windowed_size = size - egui::vec2(0., 32.);
                set_layout(&mut harness, windowed_size, width);
                harness
                    .input_mut()
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(density);
                window_size(&mut harness, windowed_size);
                native(&mut harness, false);
                harness.step();
                harness.step();
                let preferences = harness.read(|editor| editor.preferences.clone());
                let project = harness.read(|editor| editor.document.accepted().project.clone());
                let viewport = harness.read(|editor| editor.document.view().viewport());
                let workspace = harness.read(|editor| editor.canvas_frame.layout.unwrap().0.canvas);
                harness.get_by_label("Fullscreen viewing").click();
                harness.step();
                harness.read(|editor| assert!(editor.fullscreen.is_some()));
                window_size(&mut harness, size);
                // Acquisition/refinement settle on real workers and wall time, not virtual UI steps.
                harness.try_run_realtime().unwrap();
                reveal(&mut harness);
                for label in [
                    "Export",
                    "Scopes",
                    "Conversion",
                    "Photo",
                    "Rendering",
                    "patches.dng",
                ] {
                    assert!(
                        harness.query_by_label(label).is_none(),
                        "fullscreen hides {label}"
                    );
                }
                let canvas = harness.read(|editor| editor.canvas_frame.layout.unwrap().0.canvas);
                assert_eq!(canvas, egui::Rect::from_min_size(egui::Pos2::ZERO, size));
                assert!(canvas.width() > workspace.width() && canvas.height() > workspace.height());
                let exit = harness.get_by_label("Exit fullscreen").rect();
                let fit = harness.get_by_label("Fit").rect();
                assert!(canvas.contains_rect(exit));
                assert_eq!(fit.y_range(), exit.y_range());
                assert_eq!(fit.size(), exit.size());
                harness.get_by_label("View source").click();
                harness.step();
                harness.read(|editor| assert!(editor.document.view().showing_source()));
                harness.get_by_label("Source inspection").click();
                harness.step();
                workflow::enter_numeric(&mut harness, "Exposure", "1.234567");
                harness
                    .read(|editor| assert_eq!(editor.document.view().viewing().exposure, 1.234567));
                key(&mut harness, egui::Key::Escape);
                harness.read(|editor| {
                    assert!(editor.fullscreen.is_some(), "popover owns first Escape")
                });
                let fitted = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
                assert_ne!(fitted.scale * density, 1.);
                key(&mut harness, egui::Key::Z);
                harness.read(|editor| {
                    let (layout, density) = editor.canvas_frame.layout.unwrap();
                    assert_eq!(layout.scale * density, 1.);
                    assert_eq!(layout.image.center(), layout.canvas.center());
                });
                key(&mut harness, egui::Key::Z);
                harness.read(|editor| {
                    assert_eq!(editor.canvas_frame.layout.unwrap().0.image, fitted.image);
                });
                let png = harness.render().unwrap();
                save_capture(&png, &format!("fullscreen-{layout}-{density}x-offscreen"));
                harness.get_by_label("Exit fullscreen").click();
                harness.step();
                harness.read(|editor| {
                    assert!(
                        editor.fullscreen.is_some(),
                        "window restoration is asynchronous"
                    )
                });
                window_size(&mut harness, windowed_size);
                harness.update(|editor| editor.fullscreen_changed(false));
                harness.try_run_realtime().unwrap();
                harness.read(|editor| assert!(editor.fullscreen.is_none()));
                assert!(harness.query_by_label("Scopes").is_some());
                assert!(harness.query_by_label("patches.dng").is_some());
                harness.read(|editor| assert_eq!(editor.document.view().viewport(), viewport));
                harness.read(|editor| assert_eq!(editor.preferences, preferences));
                harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
                harness.read(|editor| {
                    assert_eq!(
                        (
                            editor.document.view().showing_source(),
                            editor.document.view().viewing().exposure
                        ),
                        (true, 1.234567)
                    )
                });
                harness.read(|editor| {
                    assert_eq!(editor.canvas_frame.layout.unwrap().0.canvas, workspace)
                });
            });
        }
    }
}

#[test]
fn fullscreen_shortcuts_respect_numeric_popup_and_tool_ownership() {
    tools::calibrated_harness(|mut harness| {
        native(&mut harness, false);
        stage(&mut harness, "Photo");
        harness
            .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness
            .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .click();
        harness.step();
        assert!(
            harness
                .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .accesskit_node()
                .is_focused()
        );
        key(&mut harness, egui::Key::F);
        harness.read(|editor| assert!(editor.fullscreen.is_none()));
        key(&mut harness, egui::Key::Escape);
        let draft = tools::crop_draft(&mut harness);
        let project = harness.read(|editor| editor.document.accepted().project.clone());
        key(&mut harness, egui::Key::F);
        // The same Crop view acquires real GPU work, not virtual UI time.
        harness.try_run_realtime().unwrap();
        reveal(&mut harness);
        harness.read(|editor| assert!(editor.fullscreen.is_some()));
        assert!(harness.query_by_label("Apply").is_some());
        assert!(harness.query_by_label("Cancel").is_some());
        harness.read(|editor| assert_eq!(editor.document.crop_edit().unwrap().draft, draft));
        harness.get_by_label("Viewer help").click();
        harness.step();
        key(&mut harness, egui::Key::F);
        harness.read(|editor| assert!(editor.fullscreen.is_some()));
        key(&mut harness, egui::Key::Escape);
        harness.read(|editor| assert!(editor.fullscreen.is_some()));
        key(&mut harness, egui::Key::Escape);
        native(&mut harness, false);
        harness.update(|editor| editor.fullscreen_changed(false));
        harness.try_run_realtime().unwrap();
        harness.read(|editor| assert!(editor.fullscreen.is_none()));
        harness.read(|editor| assert_eq!(editor.document.crop_edit().unwrap().draft, draft));
        harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
    });
}

#[test]
fn fullscreen_overlay_autohides_reveals_and_retains_editing_and_keyboard_access() {
    tools::calibrated_harness(|mut harness| {
        native(&mut harness, false);
        harness.step();
        let zoom = harness.get_by_label("Zoom in").rect();
        let fullscreen = harness.get_by_label("Fullscreen viewing").rect();
        let source = harness.get_by_label("View source").rect();
        assert!(zoom.right() <= fullscreen.left() && fullscreen.right() <= source.left());
        let project = harness.read(|editor| editor.document.accepted().project.clone());
        key(&mut harness, egui::Key::F);
        reveal(&mut harness);
        harness.event(egui::Event::PointerMoved(egui::pos2(400., 250.)));
        harness.step();
        elapse(&mut harness, 3.);
        assert!(harness.query_by_label("Exit fullscreen").is_none());
        harness.read(|editor| assert!(editor.fullscreen.is_some()));
        let png = harness.render().unwrap();
        save_capture(&png, "fullscreen-hidden-offscreen");
        harness.event(egui::Event::PointerMoved(egui::pos2(420., 270.)));
        harness.step();
        assert!(
            harness.query_by_label("Exit fullscreen").is_none(),
            "panning-area movement does not reveal chrome"
        );
        reveal(&mut harness);
        harness.get_by_label("View source").click();
        harness.step();
        harness.get_by_label("Source inspection").click();
        harness.step();
        harness.event(egui::Event::PointerMoved(egui::pos2(400., 250.)));
        harness.step();
        elapse(&mut harness, 3.);
        assert!(
            harness.query_by_label("Exit fullscreen").is_some(),
            "an open inspector keeps its anchor visible"
        );
        workflow::enter_numeric(&mut harness, "Exposure", "2.123456789");
        elapse(&mut harness, 3.);
        assert!(harness.query_by_label("Exit fullscreen").is_some());
        harness.read(|editor| assert_eq!(editor.document.view().viewing().exposure, 2.123456789));
        key(&mut harness, egui::Key::Escape);
        elapse(&mut harness, 3.);
        assert!(harness.query_by_label("Exit fullscreen").is_none());
        key(&mut harness, egui::Key::Tab);
        assert!(
            harness.query_by_label("Exit fullscreen").is_some(),
            "Tab reveals keyboard controls"
        );
        harness.get_by_label("Fit").focus();
        harness.step();
        elapse(&mut harness, 3.);
        assert!(harness.get_by_label("Fit").is_focused());
        key(&mut harness, egui::Key::F);
        harness.update(|editor| editor.fullscreen_changed(false));
        harness.step();
        harness.read(|editor| assert!(editor.fullscreen.is_none()));
        harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
    });
}
