use super::*;

#[test]
fn activity_footer_preserves_geometry_and_keeps_cancel_in_place_until_acknowledged() {
    use egui::accesskit::Role;

    tools::calibrated_harness(|mut h| {
        let geometry = |h: &Harness<'_, Editor>| {
            let footer = egui::containers::panel::PanelState::load(&h.ctx, egui::Id::new("status"))
                .unwrap()
                .outer_rect;
            let filmstrip = egui::containers::panel::PanelState::load(
                &h.ctx,
                egui::Id::new(crate::editor::filmstrip::PANEL_ID),
            )
            .unwrap()
            .outer_rect;
            let canvas = h.read(|editor| editor.canvas_layout().unwrap().0.canvas);
            (footer, filmstrip, canvas)
        };
        for (size, width, density) in [
            (egui::vec2(1100., 800.), 315., 1.),
            (egui::vec2(680., 600.), 270., 2.),
        ] {
            h.input_mut()
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(density);
            set_layout(&mut h, size, width);
            workflow::wait_settled(&mut h);
            h.update(|editor| editor.status.set("DSC04293.ARW · 8640 × 5760"));
            h.step();
            let idle = geometry(&h);
            assert_eq!(idle.0.height(), ui::FOOTER_HEIGHT);
            let name = "Orienting roll…";
            let cancel = "Cancel Auto Orient";
            let cancelling = "Cancelling Auto Orient…";
            let signal = crate::cancellation::Cancellation::default();
            let activity = h.update(|editor| {
                editor
                    .activities
                    .start(ActivityOptions::new(name).cancellable(
                        cancel,
                        cancelling,
                        signal.clone(),
                    ))
            });
            h.step();
            let button = h.get_by_role_and_label(Role::Button, cancel).rect();
            let spinner = h
                .get_by_role_and_label(Role::ProgressIndicator, name)
                .rect();
            let status = h.get_by_label("DSC04293.ARW · 8640 × 5760").rect();
            assert!(
                idle.0.contains_rect(button) && idle.0.contains_rect(spinner),
                "footer: {:?}, button: {button:?}, spinner: {spinner:?}",
                idle.0
            );
            assert!(status.right() < spinner.left() && spinner.right() < button.left());
            assert!(button.right() > idle.0.right() - 12.);
            assert_eq!(geometry(&h), idle);
            assert!(!h.get_by_label(cancel).accesskit_node().is_disabled());

            activity.progress(8, 24);
            h.step();
            assert_eq!(
                h.get_by_role_and_label(Role::ProgressIndicator, name)
                    .accesskit_node()
                    .value(),
                Some("8 of 24".into())
            );
            assert_eq!(h.get_by_label(cancel).rect(), button);
            assert_eq!(geometry(&h), idle);
            h.input_mut().hovered_files.push(egui::HoveredFile {
                path: Some(fixture("patches.dng")),
                ..Default::default()
            });
            h.step();
            h.get_by_label("Drop to add scans");
            assert_eq!(h.get_by_label(cancel).rect(), button);
            assert_eq!(geometry(&h), idle);
            h.input_mut().hovered_files.clear();
            h.step();
            h.get_by_label("DSC04293.ARW · 8640 × 5760");
            if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
                save_capture(&h.render().unwrap(), &format!("activity-footer-{density}x"));
            }

            h.update(|editor| editor.status.set("A long status message ".repeat(20)));
            activity.status("Very long background operation ".repeat(20));
            activity.progress(999_999, 1_000_000);
            h.step();
            assert_eq!(h.get_by_label(cancel).rect(), button);
            assert_eq!(geometry(&h), idle);
            h.key_press(egui::Key::Escape);
            h.step();
            assert!(!signal.is_cancelled() && !h.read(Editor::interaction_blocked));

            // Counts can appear or clear in the middle of a click or while × has focus.
            h.get_by_role_and_label(Role::Button, cancel).focus();
            h.step();
            assert!(h.get_by_role_and_label(Role::Button, cancel).is_focused());
            let at = button.center();
            h.hover_at(at);
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
            activity.reporter().indeterminate(name);
            h.step();
            assert_eq!(h.get_by_label(cancel).rect(), button);
            assert!(h.get_by_role_and_label(Role::Button, cancel).is_focused());
            assert!(!signal.is_cancelled());
            h.event(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(2);
            assert!(signal.is_cancelled());
            let disabled = h.get_by_role_and_label(Role::Button, cancel);
            assert_eq!(disabled.rect(), button);
            assert!(disabled.accesskit_node().is_disabled());
            let spinner = h.get_by_role_and_label(Role::ProgressIndicator, cancelling);
            assert_eq!(spinner.accesskit_node().value(), None);
            assert_eq!(geometry(&h), idle);
            if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
                save_capture(
                    &h.render().unwrap(),
                    &format!("activity-footer-cancelling-{density}x"),
                );
            }

            drop(activity);
            h.step();
            assert!(h.query_by_label(cancel).is_none());
            assert!(h.query_by_label(cancelling).is_none());
            assert_eq!(geometry(&h), idle);
        }
    });
}

#[test]
fn region_preparation_blocks_stage_navigation_until_cancelled() {
    editor_harness(|mut harness, _| {
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut harness);
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        let held = harness.update(|editor| {
            // Keep the open photo drawable, but give subsequent acquisitions
            // a cold cache so preparation must reach the held provider.
            editor.document.photos.sampling_inputs.evict_all();
            let (provider, held) =
                crate::editor::source::provider_fixture::ProviderFixture::holding(
                    editor.source_backend.clone().unwrap(),
                    |_, _| true,
                );
            let cold = crate::acquisition::Acquisition::new(
                provider,
                Arc::new(crate::source::PixelCache::new(0)),
                None,
            );
            editor
                .document
                .set_services(Some(cold), editor.gpu.clone(), editor.correction_cache());
            held
        });
        harness.enter(|editor, cx| editor.request_analysis(cx));
        let load = held.wait_in(&mut harness.application, Duration::from_secs(30));
        harness.update(|editor| editor.activities.elapse(Duration::from_secs(1)));
        wait_dialog_layout(&mut harness);
        let loading = harness
            .get_by_role_and_label(egui::accesskit::Role::ProgressIndicator, "Loading photos…");
        assert_eq!(loading.accesskit_node().value().as_deref(), Some("0 of 1"));
        let tab = harness.read(|editor| editor.document.photos.inspector_tab.get());
        let photo = harness.get_by_role_and_label(egui::accesskit::Role::Tab, "Photo");
        assert!(photo.accesskit_node().is_disabled());
        photo.click();
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.photos.inspector_tab.get(), tab));
        harness.get_by_label("Cancel region preparation").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            !editor.document.photos.spatial.preparing() && !editor.interaction_blocked()
        });
        assert!(load.is_retired());
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        stage(&mut harness, "Photo");
    });
}
