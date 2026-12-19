use super::*;
use crate::editor::kittest_tests::scope_binding::{assert_full_scope, painted_scope};

#[test]
fn successive_pans_keep_the_canvas_covered_while_a_prior_composite_is_held() {
    calibrated_workflow(|mut harness, _, _| {
        wait_settled(&mut harness);
        harness.update(|editor| editor.document.visit.viewport.zoom = Some(4.));
        harness.step();
        wait_for(&mut harness, |editor| {
            let working = &editor.document.visit.preview.working;
            working.support_ready() && working.idle()
        });
        let detail = harness.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .regional()
                .unwrap()
                .clone()
        });

        let acquisition = crate::background::testing::pause();
        let pan = |harness: &mut Harness<'_, Editor>, delta| {
            harness.update(|editor| {
                let (layout, density) = editor.canvas_frame.layout.unwrap();
                editor
                    .document
                    .visit
                    .viewport
                    .pan(layout, density, egui::vec2(delta, 0.));
            });
            harness.step();
        };
        pan(&mut harness, 120.);
        let first = painted_scope(&mut harness);
        harness.read(|editor| {
            assert_full_scope(editor, &first);
            let view = first.view();
            let working = &editor.document.visit.preview.working;
            assert_eq!(Some(view.frame()), working.current_frame());
            assert!(view.is_composite());
            assert!(!Arc::ptr_eq(view, &detail));
            assert!(!working.support_ready());
        });
        // The core can still return this narrower composite while it is busy.
        // Hold that result at the navigation boundary, not the live GPU queue.
        harness.update(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .hold_navigation_candidate(true)
        });
        let whole_image = |editor: &Editor, input: &crate::gpu_scopes::ScopeImage| {
            assert_full_scope(editor, input);
            let coarse = input.view().frame();
            assert_eq!(coarse.min.0, [0., 0.]);
            assert_eq!(coarse.max.0, coarse.composition.size().map(f64::from));
            let wanted = editor
                .document
                .visit
                .preview
                .working
                .current_frame()
                .unwrap();
            for axis in 0..2 {
                assert!(coarse.min.0[axis] <= wanted.min.0[axis]);
                assert!(coarse.max.0[axis] >= wanted.max.0[axis]);
            }
        };
        pan(&mut harness, -240.);
        let second = painted_scope(&mut harness);
        let second_frame = harness.read(|editor| {
            let working = &editor.document.visit.preview.working;
            let current = working.current_frame().unwrap();
            assert!(current.max.0[0] > first.view().frame().max.0[0]);
            assert!(!working.support_ready());
            whole_image(editor, &second);
            current
        });

        pan(&mut harness, -60.);
        let third = painted_scope(&mut harness);
        harness.read(|editor| {
            let current = editor
                .document
                .visit
                .preview
                .working
                .current_frame()
                .unwrap();
            assert!(current.max.0[0] > second_frame.max.0[0]);
            whole_image(editor, &third);
        });
        harness.update(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .hold_navigation_candidate(false)
        });

        drop(acquisition);
        wait_for(&mut harness, |editor| {
            editor.document.visit.preview.working.idle()
        });
        harness.read(|editor| {
            let working = &editor.document.visit.preview.working;
            let painted = editor.canvas_frame.displayed.as_ref().unwrap().view();
            assert_eq!(Some(painted.frame()), working.current_frame());
            assert!(Arc::ptr_eq(painted, working.regional().unwrap()));
        });
    });
}

#[test]
fn warm_physical_view_underlay_keeps_navigation_covered_during_blocked_acquisition_and_global_edits()
 {
    calibrated_workflow(|mut harness, _, _directory| {
        wait_settled(&mut harness);
        harness.update(|editor| editor.document.visit.viewport.zoom = Some(4.));
        harness.step();
        wait_for(&mut harness, |e| {
            e.document.visit.preview.working.support_ready()
        });
        harness.render().unwrap();
        wait_for(&mut harness, |e| e.document.visit.preview.working.idle());
        let retained = harness.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .regional()
                .unwrap()
                .clone()
        });
        harness.read(|editor| {
            assert_eq!(
                Some(retained.frame()),
                editor.document.visit.preview.working.current_frame(),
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
        // Hold physical acquisition, not the UI executor or frame-bound colour work.
        let hold = crate::background::testing::pause();
        for (index, delta) in [
            egui::vec2(500., 0.),
            egui::vec2(-1000., 300.),
            egui::vec2(700., -600.),
        ]
        .into_iter()
        .enumerate()
        {
            let layout = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
            harness.update(|editor| editor.document.visit.viewport.pan(layout, 1., delta));
            harness.step();
            if index == 1 {
                stage(&mut harness, "Rendering");
                select_target(&mut harness, OutputTarget::Srgb);
                stage(&mut harness, "Photo");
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
                e.document
                    .visit
                    .preview
                    .working
                    .displayed
                    .as_ref()
                    .is_some_and(|r| {
                        r.matches_photograph(e.document.visit.preview.working.capture().unwrap())
                            && r.target() == e.document.target()
                    })
            });
            harness.render().unwrap();
            harness.read(|editor| assert!(!editor.document.visit.preview.working.support_ready()));
            harness.read(|editor| {
                let shown = editor.document.visit.preview.working.regional().unwrap();
                assert!(same_detail(editor, shown, &retained));
            });
            harness.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .visit
                        .preview
                        .working
                        .displayed
                        .as_ref()
                        .unwrap()
                        .frame(),
                    editor
                        .document
                        .visit
                        .preview
                        .working
                        .current_frame()
                        .unwrap()
                )
            });
            harness.read(|editor| {
                assert!(!Arc::ptr_eq(
                    editor
                        .document
                        .visit
                        .preview
                        .working
                        .displayed
                        .as_ref()
                        .unwrap(),
                    editor.document.visit.preview.working.regional().unwrap()
                ))
            });
            let input = painted_scope(&mut harness);
            harness.read(|editor| {
                let working = &editor.document.visit.preview.working;
                assert!(Arc::ptr_eq(
                    input.view(),
                    working.displayed.as_ref().unwrap()
                ));
                assert_eq!(input.view().frame(), working.current_frame().unwrap());
                assert_eq!(input.mapping(), crate::geometry::TextureMapping::IDENTITY);
                assert_full_scope(editor, &input);
            });
            harness.read(|editor| assert!(editor.document.visit.preview.working.preparing()));
        }
        drop(hold);
        wait_for(&mut harness, |e| {
            e.document.visit.preview.working.support_ready()
        });
        harness.render().unwrap();
        harness.read(|editor| {
            let acquired = editor
                .document
                .visit
                .preview
                .working
                .displayed
                .as_ref()
                .unwrap();
            assert_ne!(acquired.frame(), retained.frame());
            assert!(
                acquired.matches_camera(
                    &editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .unwrap()
                        .developed
                )
            );
            assert!(
                Arc::ptr_eq(
                    acquired,
                    editor.document.visit.preview.working.regional().unwrap()
                ),
                "matching detail returns to the no-composition path"
            );
        });
    });
}

#[test]
fn zero_retention_keeps_a_coherent_view_during_acquisition_and_publishes_the_latest_grade() {
    calibrated_workflow(|mut harness, _, _directory| {
        wait_settled(&mut harness);
        harness.update(|editor| editor.document.visit.viewport.zoom = Some(4.));
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.visit.preview.working.support_ready()
        });
        harness.render().unwrap();
        wait_for(&mut harness, |editor| {
            editor.document.visit.preview.working.idle()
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
        let layout = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
        harness.update(|editor| {
            editor
                .document
                .visit
                .viewport
                .pan(layout, 1., egui::vec2(500., 0.))
        });
        harness.step();
        enter_numeric(&mut harness, "Exposure", "1.25");
        harness.render().unwrap();
        harness.read(|editor| {
            assert!(!editor.document.visit.preview.working.support_ready());
            assert!(editor.document.visit.preview.working.preparing());
            assert!(editor.document.visit.preview.working.error().is_none());
            let displayed = editor
                .canvas_frame
                .displayed
                .as_ref()
                .expect("live pixels survive zero optional retention");
            assert_eq!(displayed.view().target(), editor.document.target());
            assert_eq!(editor.photo_settings().exposure, 1.25);
        });
        drop(hold);
        wait_for(&mut harness, |editor| {
            editor.document.visit.preview.working.support_ready()
        });
        harness.render().unwrap();
        harness.read(|editor| {
            let displayed = editor.canvas_frame.displayed.as_ref().unwrap().view();
            assert!(
                displayed
                    .matches_photograph(editor.document.visit.preview.working.capture().unwrap())
            );
            assert_eq!(displayed.target(), editor.document.target());
            assert_eq!(
                displayed.frame(),
                editor
                    .document
                    .visit
                    .preview
                    .working
                    .current_frame()
                    .unwrap()
            );
            assert!(editor.document.visit.preview.working.error().is_none());
        });
    });
}
