use super::*;

fn frame(
    editor: &mut impl crate::editor::tests::UiFixture,
    context: &egui::Context,
    native: Option<bool>,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    frame_with_size(editor, context, native, egui::vec2(1100., 800.), events)
}

fn frame_with_size(
    editor: &mut impl crate::editor::tests::UiFixture,
    context: &egui::Context,
    native: Option<bool>,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    context.enable_accesskit();
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
    let mut input = egui::RawInput {
        screen_rect: Some(rect),
        events,
        ..Default::default()
    };
    let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    viewport.fullscreen = native;
    viewport.inner_rect = Some(rect);
    let mut output = context.run_ui(input, |ui| editor.ui(ui));
    output.textures_delta.clear();
    output
}

fn key(key: egui::Key) -> Vec<egui::Event> {
    vec![egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]
}

fn ready() -> Editor {
    let mut editor = super::super::tests::fixture();
    super::super::tests::add_ready_fixture(&mut editor);
    editor
}

#[test]
fn fullscreen_hides_workspace_and_keeps_view_edits_after_window_return() {
    let mut editor = ready();
    let context = egui::Context::default();
    frame(&mut editor, &context, Some(false), vec![]);
    frame(&mut editor, &context, Some(false), vec![]);
    let viewport = editor.document.view().viewport();
    let preferences = editor.preferences.clone();
    let project = editor.document.accepted().project.clone();
    let before = (
        editor.document.view().showing_source(),
        editor.document.view().viewing().exposure,
        editor.document.view().viewing().white_balance,
        editor.inspector_tab,
    );
    let output = frame(&mut editor, &context, Some(false), key(egui::Key::F));
    assert!(editor.fullscreen_requested());
    assert!(
        !output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|command| matches!(command, egui::ViewportCommand::Fullscreen(_)))
    );
    assert!(editor.fullscreen.is_some());
    let output = frame(&mut editor, &context, Some(false), vec![]);
    assert!(
        editor.fullscreen.is_some(),
        "a windowed native flag does not end photo-only viewing"
    );
    let labels = super::super::tests::ui_labels(output);
    assert!(!labels.iter().any(|(label, _)| matches!(
        label.as_str(),
        "Export" | "Conversion" | "Photo" | "Rendering" | "Scopes"
    )));
    assert!(labels.iter().any(|(label, _)| label == "Exit fullscreen"));
    let fullscreen_size = egui::vec2(1920., 1080.);
    frame_with_size(&mut editor, &context, Some(false), fullscreen_size, vec![]);
    editor.document.view().fit();
    editor
        .document
        .view()
        .set_source(!editor.document.view().showing_source());
    editor.document.view().set_source_exposure(2.);
    editor
        .document
        .view()
        .set_source_white_balance(crate::raw::SourceWhiteBalance::AsShot);
    crate::application::test_support::with_application(editor, |app| {
        frame_with_size(
            app,
            &context,
            Some(false),
            fullscreen_size,
            key(egui::Key::Escape),
        );
        app.update(|editor| {
            assert!(!editor.fullscreen_requested());
            assert!(
                editor.fullscreen.is_some(),
                "retain the fullscreen view until window restoration"
            );
            editor.fullscreen_changed(false);
        });
        frame(app, &context, Some(false), vec![]);
        app.read(|editor| {
            assert!(editor.fullscreen.is_none());
            assert_eq!(editor.document.view().viewport(), viewport);
            assert_eq!(
                (
                    editor.document.view().showing_source(),
                    editor.document.view().viewing().exposure,
                    editor.document.view().viewing().white_balance,
                    editor.inspector_tab
                ),
                (
                    !before.0,
                    2.,
                    crate::raw::SourceWhiteBalance::AsShot,
                    before.3
                )
            );
            assert_eq!(editor.preferences, preferences);
            assert_eq!(editor.document.accepted().project, project);
        });
    });
}

#[test]
fn requested_exit_waits_for_host_acknowledgement_and_accepts_os_adjusted_bounds() {
    let mut editor = ready();
    let context = egui::Context::default();
    frame(&mut editor, &context, Some(false), vec![]);
    let viewport = editor.document.view().viewport();
    frame(&mut editor, &context, Some(false), key(egui::Key::F));
    let fullscreen_size = egui::vec2(1920., 1080.);
    frame_with_size(&mut editor, &context, Some(true), fullscreen_size, vec![]);
    editor.document.view().set_source_exposure(3.);
    crate::application::test_support::with_application(editor, |app| {
        frame_with_size(
            app,
            &context,
            Some(false),
            fullscreen_size,
            key(egui::Key::Escape),
        );
        frame_with_size(app, &context, Some(false), fullscreen_size, vec![]);
        app.read(|editor| {
            assert!(
                editor.fullscreen.is_some(),
                "a windowed native flag is not geometry restoration"
            );
            assert_eq!(editor.document.view().viewing().exposure, 3.);
        });
        frame(app, &context, Some(false), vec![]);
        app.update(|editor| {
            assert!(
                editor.fullscreen.is_some(),
                "geometry alone cannot acknowledge restoration"
            );
            editor.fullscreen_changed(false);
        });
        frame_with_size(app, &context, Some(false), egui::vec2(1000., 700.), vec![]);
        app.read(|editor| {
            assert!(editor.fullscreen.is_none());
            assert_eq!(editor.document.view().viewport(), viewport);
            assert_eq!(editor.document.view().viewing().exposure, 3.);
        });
    });
}

#[test]
fn fullscreen_entry_and_escape_keep_crop_and_picker_drafts() {
    for crop in [false, true] {
        let mut editor = ready();
        let context = egui::Context::default();
        frame(&mut editor, &context, Some(false), vec![]);
        if crop {
            editor.begin_crop();
        } else {
            editor.preview_picker(PickerCase::Dmin);
        }
        frame(&mut editor, &context, Some(false), vec![]);
        let viewport = editor.document.view().viewport();
        let project = editor.document.accepted().project.clone();
        let draft = editor.document.crop_edit().map(|edit| edit.draft);
        let pick = editor.test_pick();
        frame(&mut editor, &context, Some(false), key(egui::Key::F));
        frame(&mut editor, &context, Some(true), vec![]);
        assert_eq!(editor.document.crop_edit().map(|edit| edit.draft), draft);
        assert_eq!(editor.test_pick(), pick);
        frame(&mut editor, &context, Some(true), key(egui::Key::Escape));
        editor.fullscreen_changed(false);
        frame(&mut editor, &context, Some(false), vec![]);
        assert!(editor.fullscreen.is_none());
        assert_eq!(editor.document.view().viewport(), viewport);
        assert_eq!(editor.document.crop_edit().map(|edit| edit.draft), draft);
        assert_eq!(editor.test_pick(), pick);
        assert_eq!(editor.document.accepted().project, project);
    }
}

#[test]
fn fullscreen_keeps_magnification_and_constrains_pan_with_or_without_repair() {
    for repairing in [false, true] {
        let mut editor = ready();
        editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
        let context = egui::Context::default();
        if repairing {
            editor.begin_repair();
            assert!(editor.repairing());
        }
        frame(&mut editor, &context, Some(false), vec![]);
        editor.document.view().viewport_mut().zoom = Some(2.);
        frame(&mut editor, &context, Some(false), vec![]);
        let layout = editor.canvas_layout().unwrap().0;
        editor
            .document
            .view()
            .viewport_mut()
            .pan(layout, 1., egui::vec2(80., -20.));
        frame(&mut editor, &context, Some(false), vec![]);
        let before = editor.canvas_layout().unwrap().0;
        assert!(before.image.width() > before.canvas.width());
        assert!(before.image.center().x > before.canvas.center().x);
        frame(&mut editor, &context, Some(false), key(egui::Key::F));
        frame_with_size(
            &mut editor,
            &context,
            Some(true),
            egui::vec2(1920., 1080.),
            vec![],
        );
        let after = editor.canvas_layout().unwrap().0;
        assert_eq!(after.scale, before.scale);
        assert!(after.image.width() < after.canvas.width());
        assert_eq!(after.image.center().x, after.canvas.center().x);
        assert_eq!(after.image.center().y - after.canvas.center().y, -20.);
        frame(&mut editor, &context, Some(true), key(egui::Key::Escape));
        editor.fullscreen_changed(false);
        frame(&mut editor, &context, Some(false), vec![]);
        let returned = editor.canvas_layout().unwrap().0;
        assert_eq!(returned.scale, before.scale);
        assert!(
            returned
                .source_point(returned.canvas.center())
                .distance(after.source_point(after.canvas.center()))
                < 1e-3
        );
        assert_eq!(editor.repairing(), repairing);
    }
}

#[test]
fn fullscreen_navigation_uses_the_same_crop_view_without_touching_normal_navigation() {
    let mut editor = ready();
    let context = egui::Context::default();
    frame(&mut editor, &context, Some(false), vec![]);
    editor.document.view().viewport_mut().zoom = Some(2.);
    frame(&mut editor, &context, Some(false), vec![]);
    let normal = editor.document.view().viewport();
    editor.begin_crop();
    editor
        .document
        .crop_state()
        .unwrap()
        .borrow_mut()
        .install_proposal(Crop::from_region(Rect {
            x: 100,
            y: 90,
            width: 400,
            height: 300,
        }));
    frame(&mut editor, &context, Some(false), vec![]);
    let draft = editor.document.crop_edit().unwrap().draft;
    let crop_view = editor.document.crop_viewport();
    assert_ne!(crop_view, normal);
    let project = editor.document.accepted().project.clone();
    frame(&mut editor, &context, Some(false), key(egui::Key::F));
    frame(&mut editor, &context, Some(true), vec![]);
    let composition = editor.canvas_layout().unwrap().0.composition;
    assert_eq!(composition.crop(), draft);
    let layout = editor.canvas_layout().unwrap().0;
    let center = layout.canvas.center();
    frame(
        &mut editor,
        &context,
        Some(true),
        vec![egui::Event::PointerMoved(center), egui::Event::Zoom(1.25)],
    );
    let zoomed = editor.document.crop_viewport();
    assert!(zoomed.zoom.unwrap() > crop_view.zoom.unwrap());
    frame(&mut editor, &context, Some(true), vec![]);
    assert_eq!(
        editor.document.crop_viewport(),
        zoomed,
        "next layout must not discard fullscreen zoom"
    );
    for (point, pressed) in [
        (center, true),
        (center + egui::vec2(40., 25.), true),
        (center + egui::vec2(40., 25.), false),
    ] {
        let mut events = vec![egui::Event::PointerMoved(point)];
        if point == center || !pressed {
            events.push(egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Middle,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        frame(&mut editor, &context, Some(true), events);
    }
    let panned = editor.document.crop_viewport();
    assert_ne!(panned, zoomed);
    frame(&mut editor, &context, Some(true), vec![]);
    assert_eq!(editor.document.crop_viewport(), panned);
    let output = frame(&mut editor, &context, Some(true), vec![]);
    let fit = super::super::tests::ui_labels(output)
        .into_iter()
        .find(|(name, _)| name == "Fit crop")
        .unwrap()
        .1
        .center();
    for pressed in [true, false] {
        frame(
            &mut editor,
            &context,
            Some(true),
            vec![
                egui::Event::PointerMoved(fit),
                egui::Event::PointerButton {
                    pos: fit,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let fitted = editor.document.crop_viewport();
    let fitted_layout = editor.canvas_layout().unwrap().0;
    let size = fitted_layout.composition.size();
    let expected = ((fitted_layout.canvas.width() - 40.) / size[0] as f32)
        .min((fitted_layout.canvas.height() - 40.) / size[1] as f32);
    assert_eq!(fitted_layout.scale, expected);
    frame(
        &mut editor,
        &context,
        Some(true),
        vec![egui::Event::PointerMoved(center), egui::Event::Zoom(2.)],
    );
    assert!(editor.canvas_layout().unwrap().0.scale > expected);
    let tap_z = || {
        let mut events = key(egui::Key::Z);
        events.push(egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        events
    };
    frame(&mut editor, &context, Some(true), tap_z());
    assert_eq!(editor.document.crop_viewport(), fitted);

    let (layout, density) = editor.canvas_layout().unwrap();
    editor
        .document
        .with_crop_viewport(|viewport| viewport.pan(layout, density, egui::vec2(20., 10.)));
    frame(&mut editor, &context, Some(true), vec![]);
    let shifted = editor.canvas_layout().unwrap().0;
    assert_eq!(shifted.scale, fitted_layout.scale);
    assert_ne!(shifted.image.center(), fitted_layout.image.center());
    frame(&mut editor, &context, Some(true), tap_z());
    assert_eq!(editor.canvas_layout().unwrap().0.image, fitted_layout.image);

    frame(&mut editor, &context, Some(true), tap_z());
    let (actual_size, density) = editor.canvas_layout().unwrap();
    assert_eq!(actual_size.scale * density, 1.);
    assert_ne!(actual_size.scale, expected);
    frame(&mut editor, &context, Some(true), tap_z());
    assert_eq!(editor.document.crop_viewport(), fitted);
    frame(&mut editor, &context, Some(true), key(egui::Key::Escape));
    editor.fullscreen_changed(false);
    frame(&mut editor, &context, Some(false), vec![]);
    assert!(editor.fullscreen.is_none());
    assert_eq!(editor.document.view().viewport(), normal);
    assert_eq!(editor.document.crop_viewport(), fitted);
    assert_eq!(editor.document.crop_edit().unwrap().draft, draft);
    assert_eq!(editor.document.accepted().project, project);
}

#[test]
fn host_fullscreen_return_consumes_escape_before_it_can_cancel_the_active_draft() {
    for (crop, native_exit) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut editor = ready();
        let context = egui::Context::default();
        frame(&mut editor, &context, Some(native_exit), vec![]);
        if crop {
            editor.begin_crop();
        } else {
            editor.preview_picker(PickerCase::Dmin);
        }
        frame(&mut editor, &context, Some(native_exit), vec![]);
        let draft = editor.document.crop_edit().map(|edit| edit.draft);
        let pick = editor.test_pick();
        let project = editor.document.accepted().project.clone();
        frame(&mut editor, &context, Some(native_exit), key(egui::Key::F));
        assert!(editor.fullscreen_requested());
        if !native_exit {
            frame(&mut editor, &context, Some(true), key(egui::Key::F));
            editor.fullscreen_changed(false);
        }
        frame(&mut editor, &context, Some(false), key(egui::Key::Escape));
        assert!(editor.fullscreen.is_none());
        assert!(editor.has_hosted_tool());
        assert_eq!(editor.document.crop_edit().map(|edit| edit.draft), draft);
        assert_eq!(editor.test_pick(), pick);
        assert_eq!(editor.document.accepted().project, project);
    }
}

#[test]
fn preexisting_native_fullscreen_is_not_changed_by_photo_only_viewing() {
    for native_before in [false, true] {
        let mut editor = ready();
        let context = egui::Context::default();
        frame(&mut editor, &context, Some(native_before), vec![]);
        let viewport = editor.document.view().viewport();
        frame(
            &mut editor,
            &context,
            Some(native_before),
            key(egui::Key::F),
        );
        frame(&mut editor, &context, Some(true), vec![]);
        let output = frame(
            &mut editor,
            &context,
            Some(native_before),
            key(egui::Key::F),
        );
        assert!(
            !output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::Fullscreen(_)))
        );
        editor.fullscreen_changed(false);
        frame(&mut editor, &context, Some(native_before), vec![]);
        assert!(editor.fullscreen.is_none());
        assert_eq!(editor.document.view().viewport(), viewport);
    }
}

#[test]
fn ending_reference_fullscreen_does_not_restore_its_view_over_the_working_photo() {
    let mut editor = ready();
    let context = egui::Context::default();
    frame(&mut editor, &context, Some(false), vec![]);
    frame(&mut editor, &context, Some(false), vec![]);
    let working = editor.document.view().viewport();
    let reference = editor.document.view().loaded().unwrap();
    super::super::tests::paused_reference_fixture(&mut editor, reference, None);
    editor.document.set_flat_zoom(3.);
    crate::application::test_support::with_application(editor, |app| {
        frame(app, &context, Some(false), key(egui::Key::F));
        app.update(|editor| {
            assert!(editor.fullscreen.is_some());
            editor.finish_flat_edit();
        });
        frame(app, &context, Some(false), vec![]);
        app.read(|editor| {
            assert!(editor.fullscreen.is_some());
            assert_eq!(editor.document.view().viewport(), working);
        });
    });
}

#[test]
fn fullscreen_source_replacement_retires_the_departed_image_not_window_presentation() {
    let editor = super::super::tests::authored_fixture(&["patches.dng", "roll-0.dng"]);
    crate::application::test_support::with_application(editor, |app| {
        let hold = crate::background::testing::pause();
        let context = egui::Context::default();
        frame(app, &context, Some(false), vec![]);
        let before = app.read(|editor| editor.document.view().id());
        app.update(|editor| editor.preview_picker(PickerCase::Dmin));
        frame(app, &context, Some(false), vec![]);
        frame(app, &context, Some(false), key(egui::Key::F));
        app.enter(|editor, cx| editor.select_roll_photo(1, egui::Modifiers::NONE, cx));
        app.read(|editor| {
            assert!(editor.fullscreen_requested());
            assert_ne!(editor.document.view().id(), before);
            assert!(!editor.has_hosted_tool());
            assert!(editor.canvas_layout().is_none() && editor.displayed_frame().is_none());
            assert!(editor.document.view().loaded().is_none());
            assert!(editor.document.view().drawable_area().is_none());
            assert!(editor.document.view().preview().working.displayed.is_none());
            assert!(
                editor
                    .document
                    .view()
                    .preview()
                    .working
                    .current_frame()
                    .is_none()
            );
        });
        drop(hold);
        app.run_until(Duration::from_secs(20), |editor| {
            editor.document.view().loaded().is_some()
        });
        app.update(|editor| {
            editor.document.view().viewport_mut().zoom = Some(3.);
            editor.document.view().set_source_exposure(5.);
        });
        frame(app, &context, Some(true), vec![]);
        frame(app, &context, Some(true), key(egui::Key::Escape));
        app.update(|editor| editor.fullscreen_changed(false));
        frame(app, &context, Some(false), vec![]);
        app.read(|editor| {
            assert!(editor.fullscreen.is_none());
            assert_ne!(editor.document.view().id(), before);
            assert_eq!(editor.document.view().viewport().zoom, Some(3.));
            assert_eq!(editor.document.view().viewing().exposure, 5.);
        });
    });
}

#[test]
fn new_project_clears_the_previous_paint_and_allows_fullscreen_before_repainting() {
    let editor = super::super::tests::authored_fixture(&["patches.dng"]);
    crate::application::test_support::with_application(editor, |app| {
        let context = egui::Context::default();
        frame(app, &context, Some(false), vec![]);
        app.read(|editor| {
            assert!(editor.canvas_layout().is_some());
            assert!(editor.fullscreen_available());
        });
        app.enter(|editor, _| editor.new_project());
        app.run_until(Duration::from_secs(20), |editor| {
            !editor.document.write.pending()
        });
        app.update(|editor| {
            assert!(
                !editor.interaction_blocked()
                    && editor.document.accepted().project.sources.is_empty()
            );
            assert!(editor.document.view().drawable_area().is_none());
            assert!(editor.canvas_layout().is_none() && editor.displayed_frame().is_none());
            editor.toggle_fullscreen(&context);
            assert!(editor.fullscreen_requested());
        });
    });
}

#[test]
fn fullscreen_can_start_during_a_cold_switch_and_stays_open_as_the_photo_loads() {
    let editor = super::super::tests::authored_fixture(&["patches.dng", "roll-0.dng"]);
    crate::application::test_support::with_application(editor, |app| {
        let hold = crate::background::testing::pause();
        let context = egui::Context::default();
        frame(app, &context, Some(false), vec![]);
        let before = app.read(|editor| {
            assert!(editor.canvas_layout().is_some());
            assert!(editor.fullscreen_available());
            editor.document.view().id()
        });
        app.enter(|editor, cx| editor.select_roll_photo(1, egui::Modifiers::NONE, cx));
        app.update(|editor| {
            assert_ne!(editor.document.view().id(), before);
            assert!(editor.document.view().loaded().is_none());
            assert!(
                editor.document.view().drawable_area().is_none(),
                "fixture must exercise a cold switch without a usable placeholder"
            );
            assert!(editor.canvas_layout().is_none() && editor.displayed_frame().is_none());
            editor.toggle_fullscreen(&context);
            assert!(editor.fullscreen_requested());
        });
        drop(hold);
        app.run_until(Duration::from_secs(20), |editor| {
            editor.document.view().loaded().is_some()
        });
        frame(app, &context, Some(true), vec![]);
        app.read(|editor| {
            assert!(editor.fullscreen_requested());
            assert!(editor.canvas_layout().is_some());
        });
    });
}

#[test]
fn fullscreen_enlarges_the_empty_viewer_but_not_welcome_or_a_blocked_workspace() {
    let mut editor = super::super::tests::fixture();
    let context = egui::Context::default();
    editor.show_startup_welcome();
    assert!(!editor.fullscreen_available());
    editor.new_project();
    frame(&mut editor, &context, Some(false), vec![]);
    let output = frame(&mut editor, &context, Some(false), key(egui::Key::F));
    assert!(editor.fullscreen_requested());
    assert!(
        super::super::tests::ui_labels(output)
            .iter()
            .any(|(label, _)| label == "Add Scans…")
    );
    frame(&mut editor, &context, Some(true), key(egui::Key::Escape));
    editor.fullscreen_changed(false);
    frame(&mut editor, &context, Some(false), vec![]);
    assert!(editor.fullscreen.is_none());
    editor.block_with_decision();
    frame(&mut editor, &context, Some(false), key(egui::Key::F));
    assert!(editor.fullscreen.is_none());
}
