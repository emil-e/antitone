use super::*;
use crate::editor::kittest_tests::scope_binding::{assert_trace, read_trace, wait_native_scope};

#[test]
fn successive_pans_keep_the_canvas_covered_while_a_prior_composite_is_held() {
    calibrated_workflow(|mut harness, _, _| {
        wait_settled(&mut harness);
        select_scope(&mut harness, crate::scopes::Plot::Rgb);
        harness.update(|editor| editor.document.view().viewport_mut().zoom = Some(4.));
        harness.step();
        wait_for(&mut harness, |editor| {
            let working = &editor.document.view().preview().working;
            working.support_ready() && working.idle()
        });
        let detail = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .regional()
                .unwrap()
                .clone()
        });

        // Park only the viewer's new detail requests. Scope evaluation can
        // still run to completion on the requested native viewport.
        harness.update(|editor| editor.document.view().preview_mut().working.proxy_only = true);
        let pan = |harness: &mut Harness<'_, Editor>, delta| {
            harness.update(|editor| {
                let (layout, density) = editor.canvas_layout().unwrap();
                editor
                    .document
                    .view()
                    .viewport_mut()
                    .pan(layout, density, egui::vec2(delta, 0.));
            });
            harness.step();
        };
        pan(&mut harness, 120.);
        let first = wait_native_scope(&mut harness);
        harness.render().unwrap();
        harness.read(|editor| {
            assert_trace(editor);
            let paint = editor.displayed_frame().unwrap();
            let view = paint.view();
            let working = &editor.document.view().preview().working;
            assert_eq!(view.frame(), first.frame());
            assert!(view.is_composite());
            assert!(!Arc::ptr_eq(view, &detail));
            assert!(!working.support_ready());
        });
        // The core can still return this narrower composite while it is busy.
        // Hold that result at the navigation boundary, not the live GPU queue.
        harness.update(|editor| {
            editor
                .document
                .view()
                .preview_mut()
                .working
                .hold_navigation_candidate(true)
        });
        let whole_image = |editor: &Editor| {
            let input = assert_native_scope(editor);
            let paint = editor.displayed_frame().unwrap();
            let coarse = paint.view().frame();
            assert_ne!(coarse, input.frame());
            assert_ne!(paint.mapping(), input.mapping());
            assert_eq!(input.mapping(), crate::geometry::TextureMapping::IDENTITY);
            assert_eq!(input.visible(), paint.size());
            assert!(!editor.document.view().preview().working.support_ready());
            assert_eq!(coarse.min.0, [0., 0.]);
            assert_eq!(coarse.max.0, coarse.composition.size().map(f64::from));
            let wanted = input.frame();
            for axis in 0..2 {
                assert!(coarse.min.0[axis] <= wanted.min.0[axis]);
                assert!(coarse.max.0[axis] >= wanted.max.0[axis]);
            }
            (paint.view().clone(), read_trace(editor))
        };
        pan(&mut harness, -240.);
        let second = wait_native_scope(&mut harness);
        harness.render().unwrap();
        assert!(second.frame().max.0[0] > first.frame().max.0[0]);
        let (underlay, waveform) = harness.read(whole_image);

        pan(&mut harness, -60.);
        let third = wait_native_scope(&mut harness);
        harness.render().unwrap();
        assert!(third.frame().max.0[0] > second.frame().max.0[0]);
        let (next_underlay, next_waveform) = harness.read(whole_image);
        assert!(Arc::ptr_eq(&underlay, &next_underlay));
        assert!(
            waveform != next_waveform,
            "panning across the ramp must change the trace even when Fit stays on screen"
        );
        let reductions = harness.read(|editor| editor.scopes.reduction_count());
        harness.update(|editor| {
            let working = &mut editor.document.view().preview_mut().working;
            working.hold_navigation_candidate(false);
            working.proxy_only = false;
        });
        wait_for(&mut harness, |editor| {
            editor.document.view().preview().working.idle()
        });
        harness.read(|editor| {
            let working = &editor.document.view().preview().working;
            let paint = editor.displayed_frame().unwrap();
            let painted = paint.view();
            assert_eq!(Some(painted.frame()), working.current_frame());
            assert!(Arc::ptr_eq(painted, working.regional().unwrap()));
            assert!(third.same_calculation(&assert_native_scope(editor)));
            assert_eq!(
                editor.scopes.reduction_count(),
                reductions,
                "detail arrival"
            );
        });
    });
}

#[test]
fn warm_physical_view_underlay_keeps_navigation_covered_during_blocked_acquisition_and_global_edits()
 {
    calibrated_workflow(|mut harness, _, _directory| {
        wait_settled(&mut harness);
        harness.update(|editor| editor.document.view().viewport_mut().zoom = Some(4.));
        harness.step();
        wait_settled(&mut harness);
        // Prime both target programs on the retained grid. While acquisition is
        // blocked an edit can reuse a warm shader, but cannot wait for a cold one.
        stage(&mut harness, "Rendering");
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            select_target(&mut harness, target);
            wait_settled(&mut harness);
        }
        stage(&mut harness, "Photo");
        harness.render().unwrap();
        wait_for(&mut harness, |e| e.document.view().preview().working.idle());
        let retained = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .regional()
                .unwrap()
                .clone()
        });
        harness.read(|editor| {
            assert_eq!(
                Some(retained.frame()),
                editor.document.view().preview().working.current_frame(),
                "retain the completed zoomed view before blocking acquisition"
            );
        });
        harness.update(|editor| {
            // This exercises regrading from resident support, separately from cold production.
            let limits = editor.cache_limits();
            assert!(limits.gpu_bytes > 0);
            editor.set_cache_limits(cache_limits::CacheLimits {
                cpu_bytes: 0,
                ..limits
            });
            let renderer = editor.display.renderer.as_ref().unwrap();
            assert_eq!(
                renderer.evaluation().cache_policy().generated_bytes,
                limits.gpu_bytes
            );
            assert!(renderer.evaluation().retained_bytes() > 0);
        });
        // Hold physical acquisition while resident edits can still regrade the prior grid.
        let hold = crate::background::testing::pause();
        for (index, delta) in [
            egui::vec2(500., 0.),
            egui::vec2(-1000., 300.),
            egui::vec2(700., -600.),
        ]
        .into_iter()
        .enumerate()
        {
            let layout = harness.read(|editor| editor.canvas_layout().unwrap().0);
            harness.update(|editor| editor.document.view().viewport_mut().pan(layout, 1., delta));
            harness.step();
            if index == 1 {
                stage(&mut harness, "Rendering");
                select_target(&mut harness, OutputTarget::Srgb);
                stage(&mut harness, "Photo");
                // Finish the target regrade before the next opportunistic edit.
                harness.render().unwrap();
            }
            // Exercise the actual exposure widget without waiting for acquisition to become idle.
            let role = egui::accesskit::Role::SpinButton;
            scroll_to_control(&mut harness, role, "Exposure");
            harness.get_by_role_and_label(role, "Exposure").click();
            harness.step();
            harness.event(egui::Event::Text(format!("{}", 0.6 + index as f64 * 0.2)));
            harness.event(egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
            wait_for(&mut harness, |e| {
                let working = &e.document.view().preview().working;
                e.displayed_frame().is_some_and(|paint| {
                    let view = paint.view();
                    view.matches_photograph(working.capture().unwrap())
                        && view.target() == e.document.target()
                        && Some(view.frame()) == working.current_frame()
                })
            });
            harness.render().unwrap();
            harness.read(|editor| {
                let input = assert_native_scope(editor);
                let paint = editor.displayed_frame().unwrap();
                let working = &editor.document.view().preview().working;
                assert!(!working.support_ready());
                assert!(working.preparing());
                let shown = working.regional().unwrap();
                assert!(same_detail(editor, shown, &retained));
                assert!(!Arc::ptr_eq(paint.view(), shown));
                assert!(paint.view().is_composite());
                assert_eq!(input.frame(), paint.view().frame());
                assert_eq!(input.mapping(), crate::geometry::TextureMapping::IDENTITY);
                assert!(paint.view().matches_photograph(input.capture()));
            });
        }
        let latest = harness.read(assert_native_scope);
        drop(hold);
        let completed = wait_native_scope(&mut harness);
        assert!(latest.same_calculation(&completed));
        harness.read(assert_trace);
        wait_for(&mut harness, |e| {
            e.document.view().preview().working.support_ready()
        });
        harness.render().unwrap();
        harness.read(|editor| {
            let working = &editor.document.view().preview().working;
            let acquired = working.displayed.as_ref().unwrap();
            assert_ne!(acquired.frame(), retained.frame());
            assert!(acquired.matches_camera(&editor.document.view().loaded().unwrap()));
            assert!(
                Arc::ptr_eq(acquired, working.regional().unwrap()),
                "matching detail returns to the no-composition path"
            );
        });
    });
}

#[test]
fn zero_retention_keeps_a_coherent_view_during_acquisition_and_publishes_the_latest_grade() {
    calibrated_workflow(|mut harness, _, _directory| {
        wait_settled(&mut harness);
        harness.update(|editor| editor.document.view().viewport_mut().zoom = Some(4.));
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.view().preview().working.support_ready()
        });
        harness.render().unwrap();
        wait_for(&mut harness, |editor| {
            editor.document.view().preview().working.idle()
        });
        harness.update(|editor| {
            editor.set_cache_limits(cache_limits::CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: 0,
            });
            let renderer = editor.display.renderer.as_ref().unwrap();
            assert_eq!(renderer.evaluation().cache_policy().generated_bytes, 0);
            assert_eq!(renderer.evaluation().retained_bytes(), 0);
        });
        let hold = crate::background::testing::pause();
        let layout = harness.read(|editor| editor.canvas_layout().unwrap().0);
        harness.update(|editor| {
            editor
                .document
                .view()
                .viewport_mut()
                .pan(layout, 1., egui::vec2(500., 0.))
        });
        harness.step();
        enter_numeric(&mut harness, "Exposure", "1.25");
        harness.render().unwrap();
        harness.read(|editor| {
            let working = &editor.document.view().preview().working;
            assert!(!working.support_ready());
            assert!(working.preparing());
            assert!(working.error().is_none());
            let displayed = editor
                .displayed_frame()
                .expect("live pixels survive zero optional retention");
            assert_eq!(displayed.view().target(), editor.document.target());
            assert_eq!(editor.photo_settings().exposure, 1.25);
        });
        drop(hold);
        wait_for(&mut harness, |editor| {
            editor.document.view().preview().working.support_ready()
        });
        harness.render().unwrap();
        harness.read(|editor| {
            let working = &editor.document.view().preview().working;
            let paint = editor.displayed_frame().unwrap();
            let displayed = paint.view();
            assert!(displayed.matches_photograph(working.capture().unwrap()));
            assert_eq!(displayed.target(), editor.document.target());
            assert_eq!(displayed.frame(), working.current_frame().unwrap());
            assert!(working.error().is_none());
        });
    });
}
