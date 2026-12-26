use super::workflow::{enter_numeric, wait_settled};
use super::*;

const BYPASS_PREVIEW: &str = "Bypass in preview";

fn show_bypass(harness: &mut Harness<'_, Editor>) {
    stage(harness, "Conversion");
    if harness.query_by_label(BYPASS_PREVIEW).is_none() {
        harness.get_by_label("Flat-field correction").click();
        harness.step();
    }
    harness.get_by_label(BYPASS_PREVIEW).scroll_to_me();
    harness.try_run_realtime().unwrap();
}

fn pick_patch(harness: &mut Harness<'_, Editor>, case: PickerCase, area: Rect) {
    let action = match case {
        PickerCase::Dmin => "Pick Dmin (film base)",
        PickerCase::Gamma => calibration::GAMMA_PICK_LABEL,
        PickerCase::FilmWb | PickerCase::Wb => "Pick neutral for white balance",
    };
    let role = egui::accesskit::Role::Button;
    scroll_to_control(harness, role, action);
    harness.get_by_role_and_label(role, action).click();
    harness.step();
    wait_for(harness, |editor| editor.test_pick().is_some());
    draw_region(harness, area);
    harness.get_by_label("Apply").click();
    harness.step();
    wait_pick(harness, case);
    harness.read(|editor| assert!(editor.test_pick().is_none(), "{}", editor.status));
}

#[test]
fn reopened_correction_resource_failure_shows_its_error_and_a_source_fallback() {
    super::tools::calibrated_harness(|mut harness| {
        let directory = tempfile::tempdir().unwrap();
        let other = directory.path().join("another.dng");
        std::fs::copy(fixture("patches.dng"), &other).unwrap();
        let saved = harness.read(|editor| {
            let mut document = editor.document.capture();
            document.import(&[other]).unwrap();
            let id = document.project.sources[0].id;
            let reference = document.project.source(id).unwrap();
            // Saved map coordinates can exceed the GPU's coordinate domain.
            let map = Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    [1 << 24, 0, 1, 1],
                    [2, 2],
                    vec![DVec3::ONE; 4],
                )
                .unwrap(),
            );
            let settings = crate::flat_field::FlatFieldSettings::new(reference.path.clone(), map);
            *document.project.input.flat_field_mut().unwrap() = Some(settings);
            document
                .save(
                    &directory.path().join("unavailable-correction.antitone"),
                    crate::project::Save::New,
                )
                .unwrap()
        });
        harness.enter(|editor, cx| editor.open_project(saved.path.clone().unwrap(), cx));
        wait_for(&mut harness, |editor| {
            !editor.document.files.opening()
                && !editor.correction().pending()
                && !editor.document.view().loading()
        });
        harness.update(|editor| {
            assert_eq!(
                editor.document.accepted().project,
                crate::editor::tests::project_for_save(&saved)
            );
            assert!(!editor.document.dirty());
            assert!(
                editor.correction().prepared().is_none() && editor.document.view().showing_source()
            );
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            );
            editor.scopes.visible = false;
            editor.inspector_tab = crate::editor::ui::InspectorTab::Conversion;
        });
        set_layout(&mut harness, egui::vec2(800., 600.), 270.);
        harness.get_by_label("Correction error").scroll_to_me();
        harness.try_run_realtime().unwrap();
        wait_settled(&mut harness);
        let error = harness.get_by_label("Correction error");
        assert!(
            error
                .accesskit_node()
                .description()
                .unwrap()
                .contains("source geometry exceeds the GPU coordinate domain")
        );
        assert!(
            !harness
                .get_by_label(BYPASS_PREVIEW)
                .accesskit_node()
                .is_disabled()
        );
        assert_eq!(
            harness
                .get_by_label(BYPASS_PREVIEW)
                .accesskit_node()
                .toggled(),
            Some(egui::accesskit::Toggled::False)
        );
        harness.read(|editor| {
            assert!(
                editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .capture()
                    .is_inspection()
            )
        });
        save_capture(
            &harness.render().unwrap(),
            "correction-resource-unavailable-offscreen",
        );
        harness.get_by_label("View source").click();
        harness.get_by_label("another.dng").click();
        harness.step();
        wait_opened_photo(&mut harness);
        wait_settled(&mut harness);
        harness.read(|editor| {
            assert_eq!(
                editor.document.view().id(),
                Some(saved.project.sources[1].id)
            );
            assert_eq!(
                editor.document.accepted().project,
                crate::editor::tests::project_for_save(&saved)
            );
            assert!(
                editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .capture()
                    .is_inspection()
            );
            let recipe = editor
                .document
                .photograph_for(saved.project.sources[1].id)
                .unwrap();
            assert_eq!(
                recipe.neutral.correction().cloned(),
                saved
                    .project
                    .input
                    .flat_field()
                    .map(|settings| settings.map.clone()),
                "resource failure must not erase accepted intent from a positive recipe"
            );
        });
        assert!(
            harness
                .get_by_label("View source")
                .accesskit_node()
                .is_disabled()
        );
        harness.get_by_label(BYPASS_PREVIEW).click();
        harness.step();
        assert!(harness.query_by_label("Correction error").is_some());
        assert!(
            !harness
                .get_by_label("View source")
                .accesskit_node()
                .is_disabled()
        );
        harness.get_by_label("View source").click();
        harness.step();
        wait_settled(&mut harness);
        harness.read(|editor| {
            assert!(editor.document.flat.preview_bypassed());
            let working = &editor.document.view().preview().working;
            assert!(
                working.error().is_none(),
                "bypassed correction: {:?}",
                working.error()
            );
            assert!(
                working.support_ready(),
                "bypass must reach working resolution"
            );
            let displayed = editor.canvas_frame.displayed.as_ref().unwrap();
            assert!(!displayed.view().capture().is_inspection());
            assert!(displayed.view().capture().correction_map().is_none());
            assert_eq!(
                editor.document.accepted().project,
                crate::editor::tests::project_for_save(&saved)
            );
            assert!(!editor.document.dirty());
            assert!(
                editor
                    .history_label(crate::editor::history::Direction::Undo)
                    .is_none()
            );
        });
    });
}

#[test]
fn reopened_photographic_overflow_allows_an_uncorrected_preview_without_changing_the_project() {
    super::tools::calibrated_harness(|mut harness| {
        let directory = tempfile::tempdir().unwrap();
        let saved = harness.read(|editor| {
            let mut document = editor.document.capture();
            let source = document
                .project
                .source(document.project.sources[0].id)
                .unwrap();
            let map = Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    editor.document.accepted().fixture_area(source.id),
                    [2, 2],
                    vec![DVec3::splat(1e37); 4],
                )
                .unwrap(),
            );
            let settings = crate::flat_field::FlatFieldSettings::new(source.path.clone(), map);
            *document.project.input.flat_field_mut().unwrap() = Some(settings);
            document
                .save(
                    &directory.path().join("overflowing-photo.antitone"),
                    crate::project::Save::New,
                )
                .unwrap()
        });
        harness.enter(|editor, cx| editor.open_project(saved.path.clone().unwrap(), cx));
        wait_for(&mut harness, |editor| {
            !editor.document.files.opening()
                && !editor.correction().pending()
                && !editor.document.view().loading()
                && editor.document.view().preview().working.error().is_some()
        });
        harness.read(|editor| {
            assert_eq!(
                editor.document.accepted().project,
                crate::editor::tests::project_for_save(&saved)
            );
            assert!(!editor.document.dirty());
            assert!(editor.correction().prepared().is_some());
            assert!(editor.correction().error().is_none());
            assert!(editor.document.view().loaded().is_some());
            assert!(!editor.dialogs.is_open());
            assert!(
                editor
                    .document
                    .view()
                    .preview()
                    .working
                    .error()
                    .unwrap()
                    .to_string()
                    .contains("corrected camera values exceed the f32 range")
            );
        });
        harness.render().unwrap();
        show_bypass(&mut harness);
        harness.get_by_label(BYPASS_PREVIEW).click();
        harness.step();
        wait_for(&mut harness, |editor| {
            let working = &editor.document.view().preview().working;
            !editor.editing()
                && !editor.interaction_blocked()
                && editor.document.flat.preview_bypassed()
                && working.error().is_none()
                && working.displayed.is_some()
        });
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .flat_field()
                    .unwrap()
                    .map,
                saved.project.input.flat_field().unwrap().map
            );
            assert!(editor.correction().prepared().is_some());
            assert_eq!(
                editor.document.accepted().project,
                crate::editor::tests::project_for_save(&saved)
            );
            assert!(!editor.document.dirty());
            assert!(
                editor
                    .history_label(crate::editor::history::Direction::Undo)
                    .is_none()
            );
        });
        harness.render().unwrap();
    });
}

#[test]
fn preview_bypass_does_not_change_picks_exports_or_saved_correction() {
    super::tools::calibrated_harness(|mut harness| {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preview-comparison.antitone");
        let (id, map) = harness.read(|editor| {
            let mut document = editor.document.capture();
            let source = &document.project.sources[0];
            let id = source.id;
            let map = Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    editor.document.accepted().fixture_area(source.id),
                    [2, 2],
                    vec![DVec3::splat(1.2); 4],
                )
                .unwrap(),
            );
            *document.project.input.flat_field_mut().unwrap() = Some(
                crate::flat_field::FlatFieldSettings::new("reference.dng", map.clone()),
            );
            document.save(&path, crate::project::Save::New).unwrap();
            (id, map)
        });
        harness.enter(|editor, cx| editor.open_project(path.clone(), cx));
        wait_opened_photo(&mut harness);
        show_bypass(&mut harness);
        wait_settled(&mut harness);
        let accepted = harness.read(|editor| {
            let display = editor.canvas_frame.displayed.as_ref().unwrap();
            assert_eq!(display.view().capture().correction_map(), Some(&map));
            assert!(!display.view().capture().is_inspection());
            editor.document.accepted().project.clone()
        });

        harness.get_by_label(BYPASS_PREVIEW).click();
        harness.step();
        wait_settled(&mut harness);
        harness.read(|editor| {
            let display = editor.canvas_frame.displayed.as_ref().unwrap();
            assert!(display.view().capture().correction_map().is_none());
            assert!(!display.view().capture().is_inspection());
            assert_eq!(editor.document.accepted().project, accepted);
            assert!(!editor.document.dirty());
            assert!(
                editor
                    .history_label(crate::editor::history::Direction::Undo)
                    .is_none()
            );
            assert_eq!(editor.correction().map(), Some(&map));
            let output = editor
                .capture_output_photo(id, directory.path().join("photo.tif"))
                .unwrap();
            assert_eq!(
                output.test_recipe().unwrap().neutral.correction(),
                Some(&map)
            );
        });
        save_capture(
            &harness.render().unwrap(),
            "correction-preview-bypass-offscreen",
        );

        harness.get_by_label("View source").click();
        harness.step();
        wait_settled(&mut harness);
        harness.read(|editor| {
            let frame = editor.canvas_frame.displayed.as_ref().unwrap();
            assert!(frame.view().capture().is_inspection());
            assert!(frame.view().capture().correction_map().is_none());
            let request = editor.document.view().handle().request().unwrap();
            assert!(request.is_inspection());
            assert_eq!(request.correction_map(), Some(&map));
        });
        harness.get_by_label("View source").click();
        harness.step();
        wait_settled(&mut harness);

        let pick = "Pick Dmin (film base)";
        harness.get_by_label(pick).scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_label(pick).click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.test_pick().is_some()
                && editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .is_some_and(|frame| frame.view().capture().correction_map() == Some(&map))
        });
        assert!(
            harness
                .get_by_label(BYPASS_PREVIEW)
                .accesskit_node()
                .is_disabled()
        );
        draw_region(&mut harness, [24, 24, 16, 16].into());
        harness.get_by_label("Apply").click();
        harness.step();
        wait_pick(&mut harness, PickerCase::Dmin);
        harness.read(|editor| {
            // The authored Dmin tile is 3000 above black at a 4031 white level.
            let expected = 1.2 * 3000. / 4031.;
            assert!(
                (editor.dmin().unwrap() - DVec3::splat(expected))
                    .abs()
                    .max_element()
                    < 3e-5
            );
            assert!(editor.document.flat.preview_bypassed());
        });

        save_existing_project(&mut harness);
        wait_for(&mut harness, |editor| !editor.document.dirty());
        open_project(&mut harness, path.clone());
        wait_opened_photo(&mut harness);
        wait_settled(&mut harness);
        harness.read(|editor| {
            assert!(!editor.document.flat.preview_bypassed());
            let display = editor.canvas_frame.displayed.as_ref().unwrap();
            assert_eq!(display.view().capture().correction_map(), Some(&map));
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .flat_field()
                    .unwrap()
                    .map,
                map
            );
            assert!(!editor.document.dirty());
        });
    });
}

#[test]
fn reference_view_zoom_pan_and_cancel_leave_the_working_view_and_render_products_untouched() {
    super::tools::calibrated_harness(|mut harness| {
        harness.update(|e| {
            e.scopes.visible = false;
            e.document.view().viewport_mut().zoom = Some(1.375);
        });
        wait_settled(&mut harness);
        let (photo, viewport, mode, displayed, visit) = harness.update(|e| {
            let viewer = e.document.view();
            (
                viewer.loaded().unwrap().developed,
                viewer.viewport(),
                e.document.view().showing_source(),
                viewer
                    .preview()
                    .working
                    .displayed
                    .as_ref()
                    .unwrap()
                    .texture()
                    .clone(),
                e.visit_lifetime(),
            )
        });
        assert!(!mode);
        harness.enter(|e, cx| e.begin_flat_edit(fixture("bare-light.dng"), None, cx));
        wait_for(&mut harness, |e| !e.interaction_blocked());
        wait_settled(&mut harness);
        let normal_unchanged = |e: &Editor| {
            let viewer = e.document.view();
            assert_eq!(viewer.viewport(), viewport);
            assert_eq!(e.document.view().showing_source(), mode);
            assert!(visit.is_live());
            assert!(Arc::ptr_eq(&photo, &viewer.loaded().unwrap().developed));
            assert!(Arc::ptr_eq(
                &displayed,
                viewer
                    .preview()
                    .working
                    .displayed
                    .as_ref()
                    .unwrap()
                    .texture()
            ));
        };
        harness.update(|e| {
            normal_unchanged(e);
            assert_eq!(
                e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .ready
                    .as_ref()
                    .unwrap()
                    .path,
                fixture("bare-light.dng")
            );
            let shown_area = e.canvas_frame.layout.unwrap().0.composition.area();
            assert_eq!(
                shown_area,
                e.document
                    .flat_edit()
                    .unwrap()
                    .borrow()
                    .view
                    .ready
                    .as_ref()
                    .unwrap()
                    .source
                    .area()
            );
            assert_ne!(shown_area, e.document.view().loaded().unwrap().area());
            assert!(e.document.flat_viewport().zoom.is_none());
            assert!(
                e.canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .capture()
                    .is_inspection()
            );
        });
        let center = harness.read(|e| e.canvas_frame.layout.unwrap().0.canvas.center());
        harness.hover_at(center);
        harness.event(egui::Event::Zoom(4.));
        harness.step();
        let before_pan = harness.update(|e| {
            normal_unchanged(e);
            let layout = e.canvas_frame.layout.unwrap().0;
            assert!(
                layout.image.width() > layout.canvas.width()
                    || layout.image.height() > layout.canvas.height()
            );
            let viewport = e.document.flat_viewport();
            assert!(viewport.zoom.is_some());
            viewport
        });
        harness.event(egui::Event::PointerButton {
            pos: center,
            button: egui::PointerButton::Middle,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        let end = center + egui::vec2(30., -20.);
        harness.hover_at(end);
        harness.step();
        harness.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Middle,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        wait_settled(&mut harness);
        harness.update(|e| {
            assert_ne!(e.document.flat_viewport(), before_pan);
            normal_unchanged(e);
        });
        harness.update(|e| {
            crate::platform::host::App::menu_action(e, crate::platform::menu::Action::Fit);
        });
        harness.step();
        wait_settled(&mut harness);
        harness.update(|e| {
            assert!(e.document.flat_viewport().zoom.is_none());
            normal_unchanged(e);
        });
        harness.get_by_label("100%").click();
        harness.step();
        harness.update(|e| assert_eq!(e.document.flat_viewport().zoom, Some(1.)));
        harness.get_by_label("Fullscreen viewing").click();
        harness.step();
        harness.read(|e| assert!(e.fullscreen.is_some()));
        harness.event(egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.event(egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.update(|e| {
            assert!(e.document.flat_viewport().zoom.is_none());
            normal_unchanged(e);
        });
        let layout = harness.read(|e| e.canvas_frame.layout.unwrap().0);
        drag(
            &mut harness,
            layout.image.min + layout.image.size() * 0.25,
            layout.image.min + layout.image.size() * 0.75,
        );
        let region = harness.read(|e| {
            e.document
                .flat_edit()
                .unwrap()
                .borrow()
                .region
                .expect("fullscreen reference selection")
        });
        harness.get_by_label("Exit fullscreen").click();
        harness.step();
        harness.update(|e| e.fullscreen_changed(false));
        harness.step();
        wait_settled(&mut harness);
        harness.update(|e| {
            assert!(e.fullscreen.is_none());
            assert!(e.document.flat_viewport().zoom.is_none());
            assert_eq!(
                e.document.flat_edit().unwrap().borrow().region,
                Some(region)
            );
            normal_unchanged(e);
        });
        harness.get_by_label("Cancel").click();
        harness.step();
        wait_settled(&mut harness);
        harness.update(|e| {
            assert!(e.document.flat_edit().is_none());
            normal_unchanged(e);
        });
    });
}

#[test]
fn reference_rendering_progresses_while_modal_input_is_reserved() {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.begin_flat_edit(fixture("bare-light.dng"), None, cx));
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        wait_for(&mut h, |editor| {
            editor
                .document
                .flat_edit()
                .unwrap()
                .borrow()
                .view
                .ready
                .is_some()
        });
        h.update(|editor| {
            editor
                .document
                .flat_edit()
                .unwrap()
                .borrow_mut()
                .view
                .test_original_mut()
                .leave();
            editor.set_test_busy(true);
        });
        h.step();
        wait_for(&mut h, |editor| {
            let state = editor.document.flat_edit().unwrap();
            let state = state.borrow();
            let original = state.view.test_original();
            original.request().is_some() || original.task.is_some()
        });
        h.step();
        h.read(|editor| {
            assert!(editor.interaction_blocked());
            let state = editor.document.flat_edit().unwrap();
            let state = state.borrow();
            let original = state.view.test_original();
            assert!(
                original.task.is_some() || original.settled().is_some(),
                "input reservation does not prevent reference rendering"
            );
        });
        wait_for(&mut h, |editor| {
            editor
                .document
                .flat_edit()
                .unwrap()
                .borrow()
                .view
                .test_original()
                .settled()
                .is_some()
        });
        h.update(|editor| {
            assert!(editor.interaction_blocked());
            let rendered = editor
                .document
                .flat_edit()
                .unwrap()
                .borrow()
                .view
                .test_original()
                .rendered()
                .unwrap();
            assert!(Arc::ptr_eq(
                &rendered,
                editor.canvas_frame.displayed.as_ref().unwrap().view()
            ));
            editor.set_test_busy(false);
        });
    });
}

#[test]
fn correction_reset_preserves_a_completed_numeric_edit_and_finishes_without_another_paint() {
    editor_harness(|mut harness, _| {
        harness.enter(|e, cx| e.add_raws(vec![fixture("illuminated-patches.dng")], cx));
        wait_opened_photo(&mut harness);
        harness.update(|e| {
            let scan = e.source_context().unwrap().source;
            e.set_dmin(Some(
                crate::sampling::camera::reference(
                    &scan,
                    None,
                    Rect {
                        x: 16,
                        y: 16,
                        width: 32,
                        height: 32,
                    },
                )
                .unwrap(),
            ));
            e.scopes.visible = false;
        });
        // Native chooser interaction is not part of this offscreen case.
        harness.enter(|e, cx| e.begin_flat_edit(fixture("bare-light.dng"), None, cx));
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.get_by_label("Apply").click();
        harness.step();
        harness.run_until(Duration::from_secs(20), |e| !e.interaction_blocked());
        harness.read(|e| assert!(e.correction().prepared().is_some(), "{}", e.status));
        harness.set_size(egui::vec2(1100., 1100.));
        harness.update(|e| {
            e.preferences
                .sections
                .insert("roll-flat-field".into(), true);
            e.preferences
                .sections
                .insert("roll-calibration".into(), true);
        });
        harness.step();
        let (old_gamma, selected, viewport, correction) = harness.read(|e| {
            (
                e.gamma(),
                e.document.view().id(),
                e.document.view().viewport(),
                e.document.accepted().project.input.flat_field().cloned(),
            )
        });
        let desired = old_gamma * 0.99;
        let role = egui::accesskit::Role::SpinButton;
        harness.get_by_role_and_label(role, "Gamma").click();
        harness.step();
        harness.event(egui::Event::Text(desired.to_string()));
        harness.step();
        assert_eq!(
            harness.read(|e| e.gamma()),
            old_gamma,
            "typing is still an uncommitted draft"
        );
        harness.key_press(egui::Key::Enter);
        harness.step();
        wait_for(&mut harness, |e| {
            !e.editing() && !e.document.gamma_pivot.calculating()
        });
        harness.read(|e| assert!((e.gamma() - desired).abs() < 1e-12, "{}", e.status));
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Reset Flat-field correction")
            .click();
        harness.step();
        harness.read(|e| {
            assert!((e.gamma() - desired).abs() < 1e-12, "{}", e.status);
            assert_eq!(e.document.accepted().project.input.gamma(), e.gamma());
            assert!(e.interaction_blocked() && e.document.flat.applying());
        });
        harness.run_until(Duration::from_secs(20), |e| !e.interaction_blocked());
        harness.read(|e| {
            assert!(e.document.accepted().project.input.flat_field().is_none());
            assert!(e.source_context().unwrap().correction.map().is_none());
            assert_eq!(e.document.view().id(), selected);
            assert_eq!(e.document.view().viewport(), viewport);
            assert!((e.document.accepted().project.input.gamma() - desired).abs() < 1e-12);
        });
        let check_displayed = |harness: &mut Harness<'_, Editor>, corrected| {
            harness.step();
            wait_settled(harness);
            harness.read(|editor| {
                let shown = editor.canvas_frame.displayed.as_ref().unwrap().view();
                assert_eq!(shown.capture().correction_map().is_some(), corrected);
            });
        };
        check_displayed(&mut harness, false);
        harness.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        harness.run_until(Duration::from_secs(20), |e| !e.interaction_blocked());
        harness.read(|e| {
            assert_eq!(
                e.document.accepted().project.input.flat_field(),
                correction.as_ref()
            );
            assert!((e.document.accepted().project.input.gamma() - desired).abs() < 1e-12);
        });
        check_displayed(&mut harness, true);
    });
}

#[test]
fn correction_widgets_measure_original_inputs_render_thumbnails_toggle_and_reopen() {
    let directory = tempfile::tempdir().unwrap();
    let reference = directory.path().join("bare-light.dng");
    std::fs::copy(fixture("bare-light.dng"), &reference).unwrap();
    editor_harness_with_thumbnails(true, |mut harness, _| {
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("illuminated-patches.dng")], cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            )
        });
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        let selected = harness.read(|editor| editor.document.view().id());
        harness.get_by_label("Flat-field correction").click();
        harness.step();
        assert!(
            !harness
                .get_by_label("Choose reference…")
                .accesskit_node()
                .is_disabled()
        );
        assert!(
            harness
                .get_by_label("Reset Flat-field correction")
                .accesskit_node()
                .is_disabled()
        );
        let role = egui::accesskit::Role::Button;
        scroll_to_control(&mut harness, role, "Choose reference…");
        let choose = harness
            .get_by_role_and_label(role, "Choose reference…")
            .rect();
        let analyze = harness.get_by_role_and_label(role, "Analyze roll…").rect();
        assert_eq!(choose.left(), analyze.left());
        assert_eq!(choose.height(), crate::editor::ui::INSPECTOR_ROW_HEIGHT);
        assert!(analyze.height() > choose.height());
        harness.event(egui::Event::PointerGone);
        harness.step();
        save_capture(
            &harness.render().unwrap(),
            "correction-choose-reference-offscreen",
        );
        let chosen = reference.clone();
        harness
            .update(|editor| editor.file_picker.file = Some(Box::pin(async move { Some(chosen) })));
        harness
            .get_by_role_and_label(role, "Choose reference…")
            .click();
        wait_for(&mut harness, |e| {
            e.document.flat_edit().is_some() && !e.interaction_blocked()
        });
        wait_settled(&mut harness);
        let geometry = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
        let original = harness.read(|editor| editor.test_pick_region().unwrap());
        assert!(geometry.canvas.expand(0.1).contains_rect(geometry.image));
        assert!(
            geometry
                .canvas
                .expand(0.1)
                .contains_rect(geometry.screen_coverage(original))
        );
        let center = geometry.screen_coverage(original).center();
        drag(
            &mut harness,
            center,
            center + egui::vec2(geometry.scale * 8., 0.),
        );
        let moved = harness.read(|editor| editor.test_pick_region().unwrap());
        assert_ne!(moved, original);
        let corner = geometry.screen_coverage(moved).right_bottom();
        drag(
            &mut harness,
            corner,
            corner - egui::vec2(geometry.scale * 4., geometry.scale * 4.),
        );
        let shrunk = harness.read(|editor| {
            editor
                .test_pick_region()
                .unwrap()
                .exact_rectangle(
                    editor
                        .document
                        .flat_edit()
                        .unwrap()
                        .borrow()
                        .view
                        .ready
                        .as_ref()
                        .unwrap()
                        .source
                        .area(),
                )
                .unwrap()
        });
        let moved = harness.read(|editor| {
            moved
                .exact_rectangle(
                    editor
                        .document
                        .flat_edit()
                        .unwrap()
                        .borrow()
                        .view
                        .ready
                        .as_ref()
                        .unwrap()
                        .source
                        .area(),
                )
                .unwrap()
        });
        assert!(shrunk.width < moved.width && shrunk.height < moved.height);
        harness.get_by_label("Cancel").click();
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        harness.read(|editor| assert_eq!(editor.document.view().id(), selected));
        harness.enter(|editor, cx| editor.begin_flat_edit(reference.clone(), None, cx));
        wait_for(&mut harness, |e| !e.interaction_blocked());
        let geometry = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
        let region = harness.read(|editor| editor.test_pick_region().unwrap());
        drag(
            &mut harness,
            geometry.screen_coverage(region).right_bottom(),
            geometry.screen_coverage(region).right_bottom()
                - egui::vec2(geometry.scale * 8., geometry.scale * 8.),
        );
        let accepted = harness.read(|editor| {
            editor
                .test_pick_region()
                .unwrap()
                .exact_rectangle(
                    editor
                        .document
                        .flat_edit()
                        .unwrap()
                        .borrow()
                        .view
                        .ready
                        .as_ref()
                        .unwrap()
                        .source
                        .area(),
                )
                .unwrap()
        });
        harness.get_by_label("Apply").click();
        harness.step();
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| {
            assert!(
                editor.correction().prepared().is_some(),
                "{}",
                editor.status
            )
        });
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .source_ids()
                    .collect::<Vec<_>>(),
                before.source_ids().collect::<Vec<_>>()
            )
        });
        harness.read(|editor| assert_eq!(editor.document.accepted().project.dmin(), before.dmin()));
        let settings = harness.read(|editor| {
            editor
                .document
                .accepted()
                .project
                .input
                .flat_field()
                .cloned()
                .unwrap()
        });
        let configured = harness.read(|editor| editor.document.accepted().project.clone());
        harness.get_by_label("Pick Dmin (film base)").scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_label("Pick Dmin (film base)").click();
        harness.step();
        wait_for(&mut harness, |editor| editor.test_pick().is_some());
        harness.read(|editor| assert_eq!(editor.test_pick(), Some(PickerCase::Dmin.display())));
        harness.step();
        assert!(
            harness
                .get_by_label("Reset Flat-field correction")
                .accesskit_node()
                .is_disabled()
        );
        harness.get_by_label("Cancel").click();
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.accepted().project, configured));
        assert_eq!(
            settings.map.area(),
            [accepted.x, accepted.y, accepted.width, accepted.height]
        );
        harness.read(|editor| {
            assert!(editor.document.accepted().find_source(&reference).is_none());
        });
        let wb = harness.read(|editor| editor.document.accepted().project.acquisition_wb());
        let scan = DevelopedSource::open(&fixture("illuminated-patches.dng"), wb).unwrap();
        let scan_field = Some(settings.map.clone());
        let [x, y, w, h] = settings.map.area();
        let mut patches = Vec::new();
        for gy in 0..9 {
            for gx in 0..9 {
                let region = Rect {
                    x: x + 32 + gx * (w - 96) / 8,
                    y: y + 32 + gy * (h - 96) / 8,
                    width: 32,
                    height: 32,
                };
                if let Ok(rgb) =
                    crate::sampling::camera::reference(&scan, scan_field.as_deref(), region)
                {
                    patches.push((region, rgb));
                }
            }
        }
        let dmin = *patches
            .iter()
            .max_by(|a, b| a.1.element_sum().total_cmp(&b.1.element_sum()))
            .expect("usable corrected patches");
        pick_patch(&mut harness, PickerCase::Dmin, dmin.0);
        harness.read(|editor| {
            let actual = editor.dmin().expect("measured corrected camera RGB");
            assert!((actual - dmin.1).abs().max_element() / dmin.1.abs().max_element() < 2e-6);
        });
        let (negative, before_gamma) = harness.read(|editor| {
            (
                editor.input().negative_input().unwrap(),
                editor.document.accepted().project.input.film_baseline(),
            )
        });
        let (region, expected_ratios) = patches
            .iter()
            .find_map(|(region, rgb)| {
                let spans = crate::processing::corrected_densities(
                    *rgb,
                    negative.calibration,
                    negative.illumination().unwrap(),
                    scan.camera_to_ap1(),
                )
                .unwrap();
                if spans.min_element() < 0.5 || spans.max_element() > 2. * spans.min_element() {
                    return None;
                }
                let depth = (spans.x * spans.y * spans.z).cbrt();
                Some((*region, spans / depth))
            })
            .expect("usable corrected span patch");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "White balance")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "White balance")
            .click();
        harness.step();
        harness.try_run_realtime().unwrap();
        pick_patch(&mut harness, PickerCase::Gamma, region);
        harness.read(|editor| {
            let negative = editor.input().negative_input().unwrap();
            let actual = negative.gamma_balance().offsets().unwrap().exp();
            assert_eq!(
                editor.document.accepted().project.input.film_baseline(),
                before_gamma
            );
            assert!(
                (actual - expected_ratios).abs().max_element() < 2e-6,
                "{actual:?} != {expected_ratios:?}"
            );
        });
        // Give the layer pick a real upstream cast, independent of gamma-fit rounding residuals.
        harness.update(|editor| {
            editor
                .document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .wb = Balance {
                warmth: 0.15,
                tint: -0.1,
            };
        });
        let (editor_input, roll, photo) = harness.read(|editor| {
            (
                editor.input(),
                editor.document.accepted().project.input.film_baseline(),
                editor.photo_settings(),
            )
        });
        let pipeline = crate::adjustment_layers::AdjustmentLayerPipeline::new(
            editor_input,
            roll,
            GradingSnapshot::new(vec![]).unwrap(),
            scan.camera_to_ap1(),
        )
        .unwrap();
        let (region, balance) = patches
            .iter()
            .filter_map(|(r, _)| {
                // The selected layer is global, so a uniform exposure cancels
                // from the neutral balance of the coverage-weighted mean.
                let samples = Coverage::rectangle(*r).pixels(scan.area()).unwrap();
                let mean = crate::sampling::weighted_mean_iter(samples.map(|(point, area)| {
                    let light = crate::flat_field::sample_camera_light(
                        &scan,
                        scan_field.as_deref(),
                        point,
                    )?;
                    Ok((pipeline.apply(light, point)?.rgb, area))
                }))
                .ok()?;
                crate::color::neutral_wb(mean)
                    .ok()
                    .map(|balance| (*r, balance))
            })
            .find(|(_, wb)| (wb.warmth - photo.wb.warmth).hypot(wb.tint - photo.wb.tint) > 0.05)
            .expect("corrected patch requiring a visible change to photo WB");
        stage(&mut harness, "Photo");
        pick_patch(&mut harness, PickerCase::Wb, region);
        harness.read(|editor| {
            let actual = editor.photo_settings().wb;
            assert!(
                (actual.warmth - balance.warmth).abs() < 2e-6,
                "{actual:?} != {balance:?}"
            );
            assert!(
                (actual.tint - balance.tint).abs() < 2e-6,
                "{actual:?} != {balance:?}"
            );
        });
        harness.update(|editor| {
            adjustment_layers::install_layers(editor);
            editor
                .edit_adjustment_layers(|layers| {
                    layers
                        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.125)
                        .unwrap();
                    Ok(())
                })
                .unwrap();
            serde_json::to_value(&editor.document.accepted().project).unwrap();
        });
        if harness.read(|editor| editor.document.view().showing_source()) {
            harness.get_by_label("View source").click();
            harness.step();
        }
        stage(&mut harness, "Rendering");
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            select_target(&mut harness, target);
            wait_settled(&mut harness);
            wait_for(&mut harness, |e| {
                e.document
                    .thumbnails
                    .ready_count(&e.document.accepted(), target)
                    > 0
            });
            let geometry = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
            assert!(geometry.canvas.expand(0.1).contains_rect(geometry.image));
            let timing = harness.read(|editor| {
                Arc::new(SelectionTiming::new(
                    editor.document.view().id(),
                    Instant::now(),
                ))
            });
            harness.update(|editor| editor.set_selection_timing(Some(timing.clone())));
            harness.step();
            let png = harness.render().unwrap();
            assert!(timing.ready_was_painted());
            save_capture(
                &png,
                if target == OutputTarget::Srgb {
                    "correction-positive-srgb-offscreen"
                } else {
                    "correction-positive-p3-offscreen"
                },
            );
        }
        harness.get_by_label("View source").click();
        harness.step();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
            .click();
        harness.step();
        harness.step();
        enter_numeric(&mut harness, "Exposure", "2");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
            .click();
        harness.step();
        set_layout(&mut harness, egui::vec2(600., 600.), 315.);
        use egui::accesskit::Role;
        harness.step();
        if harness.query_by_label("100%").is_some() {
            scroll_to_control(&mut harness, Role::Button, "100%");
            harness.get_by_label("100%").click();
        } else {
            scroll_to_control(&mut harness, Role::Button, "Viewer help");
            harness.get_by_label("Viewer help").click();
            scroll_to_control(&mut harness, Role::Button, "Zoom to 100%");
            harness.get_by_label("Zoom to 100%").click();
        }
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.view().viewport().zoom, Some(1.)));
        show_bypass(&mut harness);
        let viewport = harness.read(|editor| editor.document.view().viewport());
        let corrected = harness.read(|editor| editor.document.accepted().project.clone());
        for bypass in [true, false] {
            harness.get_by_label(BYPASS_PREVIEW).click();
            harness.step();
            wait_settled(&mut harness);
            harness.read(|editor| {
                assert_eq!(editor.document.flat.preview_bypassed(), bypass);
                assert!(editor.correction().prepared().is_some());
                let capture = editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .capture();
                assert!(capture.is_inspection());
                assert_eq!(capture.correction_map().is_none(), bypass);
                assert!(editor.document.view().showing_source());
                assert_eq!(editor.document.view().viewing().exposure, 2.);
                assert_eq!(editor.document.view().viewport(), viewport);
                assert_eq!(editor.document.accepted().project, corrected);
            });
        }
        wait_settled(&mut harness);
        harness.read(|editor| {
            let working = &editor.document.view().preview().working;
            let rendered = working.displayed.as_ref().unwrap();
            let frame = rendered.frame();
            assert!(
                frame.bounds().unwrap().width
                    < editor.document.view().loaded().unwrap().area().width
            );
            // Physical 100% fixes pixel pitch, not the integer bounding ROI: fractional window edges
            // can require an extra original row/column without adding a display pixel.
            let origin = glam::DVec2::from_array(frame.source_point([0., 0.]).0);
            for point in [[1., 0.], [0., 1.]] {
                let step = glam::DVec2::from_array(frame.source_point(point).0) - origin;
                assert!((step.length() - 1.).abs() <= 1e-9);
            }
            assert_eq!(
                [
                    rendered.texture().linear.width(),
                    rendered.texture().linear.height()
                ],
                frame.output
            );
        });
        let png = harness.render().unwrap();
        save_capture(&png, "correction-source-native-offscreen");
        set_layout(&mut harness, egui::vec2(1100., 800.), 315.);
        stage(&mut harness, "Rendering");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
            .click();
        harness.step();
        harness.step();
        enter_numeric(&mut harness, "Exposure", "0");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
            .click();
        harness.step();
        harness.get_by_label("View source").click();
        harness.step();
        harness.get_by_label("Fit").click();
        harness.step();
        harness.enter(|editor, cx| {
            editor.save_project(
                directory.path().join("correction.antitone.json"),
                crate::project::Save::New,
                None,
                cx,
            )
        });
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| assert!(!editor.document.dirty(), "{}", editor.status));
        save_existing_project(&mut harness);
        let (live, saved) = harness.read(|editor| {
            let captured = editor.document.capture();
            let saved = crate::editor::tests::project_for_save(&captured);
            (captured.project, saved)
        });
        stage(&mut harness, "Conversion");
        harness
            .get_by_label("Reset Flat-field correction")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_label("Reset Flat-field correction").click();
        harness.step();
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| assert!(editor.correction().prepared().is_none()));
        let mut cleared = live;
        *cleared.input.flat_field_mut().unwrap() = None;
        harness.read(|editor| assert_eq!(editor.document.accepted().project, cleared));
        let mut cleared = saved.clone();
        *cleared.input.flat_field_mut().unwrap() = None;
        open_project(
            &mut harness,
            directory.path().join("correction.antitone.json"),
        );
        wait_for(&mut harness, |editor| {
            editor.document.files.pending() && editor.dialogs.is_open()
        });
        harness.get_by_label("Discard changes").click();
        harness.step();
        wait_opened_photo(&mut harness);
        harness.read(|editor| assert_eq!(editor.document.accepted().project, saved));
        harness.read(|editor| {
            assert_eq!(
                editor.correction().prepared().unwrap().field().clone(),
                settings.map
            )
        });
        wait_settled(&mut harness);
        wait_for(&mut harness, |e| {
            e.document
                .thumbnails
                .ready_count(&e.document.accepted(), e.document.target())
                > 0
        });
        set_layout(&mut harness, egui::vec2(800., 600.), 270.);
        harness
            .get_by_label("Reset Flat-field correction")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_label("Reset Flat-field correction").click();
        harness.step();
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| assert_eq!(editor.document.accepted().project, cleared));
        assert!(
            !harness
                .get_by_label("Choose reference…")
                .accesskit_node()
                .is_disabled()
        );
        assert!(
            harness
                .get_by_label("Reset Flat-field correction")
                .accesskit_node()
                .is_disabled()
        );
        // Supply the native chooser result, then use the ordinary viewer controls.
        harness.enter(|editor, cx| editor.begin_flat_edit(reference.clone(), None, cx));
        wait_for(&mut harness, |e| !e.interaction_blocked());
        assert!(
            harness
                .get_by_label("Reset Flat-field correction")
                .accesskit_node()
                .is_disabled()
        );
        harness.get_by_label("Fit").click();
        harness.step();
        wait_settled(&mut harness);
        let geometry = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
        assert!(geometry.canvas.expand(0.1).contains_rect(geometry.image));
        harness.read(|editor| {
            assert!(
                geometry
                    .canvas
                    .expand(0.1)
                    .contains_rect(geometry.screen_coverage(editor.test_pick_region().unwrap()))
            )
        });
        let png = harness.render().unwrap();
        save_capture(&png, "correction-setup-narrow-offscreen");
        harness.get_by_label("Cancel").click();
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.accepted().project, cleared));
        harness.read(|editor| assert_eq!(editor.document.view().id(), selected));
        harness.enter(|editor, cx| editor.begin_flat_edit(reference.clone(), None, cx));
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.get_by_label("Apply").click();
        harness.step();
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| {
            assert!(
                editor.correction().prepared().is_some(),
                "{}",
                editor.status
            );
            let mut expected = cleared.clone();
            let reapplied = editor
                .document
                .accepted()
                .project
                .input
                .flat_field()
                .cloned()
                .unwrap();
            assert_eq!(reapplied.reference_name, settings.reference_name);
            *expected.input.flat_field_mut().unwrap() = Some(reapplied);
            serde_json::to_value(&expected).unwrap();
            assert_eq!(editor.document.accepted().project, expected);
        });
        std::fs::remove_file(&reference).unwrap();
        open_project(
            &mut harness,
            directory.path().join("correction.antitone.json"),
        );
        wait_for(&mut harness, |editor| {
            editor.document.files.pending() && editor.dialogs.is_open()
        });
        harness.get_by_label("Discard changes").click();
        harness.step();
        wait_opened_photo(&mut harness);
        harness.read(|editor| assert_eq!(editor.document.accepted().project, saved));
        harness.read(|editor| assert!(editor.correction().prepared().is_some()));
        harness
            .get_by_label("Reset Flat-field correction")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_label("Reset Flat-field correction").click();
        harness.step();
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().project, cleared);
            assert!(editor.correction().prepared().is_none());
            assert!(editor.document.view().loaded().is_some());
            assert!(!editor.dialogs.is_open(), "{}", editor.status);
        });
        harness.read(|editor| assert!(editor.preference_store.is_none()));
    });
}
