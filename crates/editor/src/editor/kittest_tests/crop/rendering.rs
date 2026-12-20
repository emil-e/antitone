use super::*;

#[test]
fn crop_replaces_temporary_proxy_with_requested_rendering() {
    proxy_then_rendering(false);
}

#[test]
fn crop_with_repairs_keeps_proxy_visible_until_requested_rendering_arrives() {
    proxy_then_rendering(true);
}

#[test]
fn opening_crop_from_zoomed_detail_does_not_stretch_cropped_coverage_over_the_margins() {
    use super::super::scope_binding::{assert_full_scope, painted_scope};

    editor_harness(|mut h, _| {
        h.update(|editor| editor.document.fixture().project.input = InputSettings::Digital {});
        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut h);
        stage(&mut h, "Photo");
        h.update(|editor| {
            editor
                .accept_crop(Crop {
                    center: [128., 96.],
                    size: [128, 96],
                    angle: 0.,
                })
                .unwrap();
            editor.document.visit.viewport.zoom = Some(12.);
        });
        h.step();
        wait_for(&mut h, |editor| {
            editor.document.visit.preview.working.idle()
        });
        let cropped = h.read(|editor| {
            let frame = editor
                .canvas_frame
                .displayed
                .as_ref()
                .unwrap()
                .view()
                .frame();
            assert_eq!(frame.composition.size(), [128, 96]);
            assert!(frame.max.0[0] - frame.min.0[0] < 128.);
            frame.composition
        });

        let admission = crate::background::testing::pause();
        h.get_by_label("Crop & straighten").click();
        h.step();
        for failed in [false, true] {
            if failed {
                h.update(|editor| {
                    editor
                        .document
                        .visit
                        .preview
                        .working
                        .preparation_failed(Error::Gpu("fixture".into()))
                });
            }
            let input = painted_scope(&mut h);
            h.read(|editor| {
                assert!(editor.cropping());
                assert!(!editor.document.visit.preview.working.support_ready());
                assert_eq!(input.view().frame().composition, cropped.uncropped());
                assert_full_scope(editor, &input);
                assert!(
                    editor
                        .document
                        .visit
                        .preview
                        .fallback
                        .rendered()
                        .is_some_and(|proxy| Arc::ptr_eq(proxy, input.view()))
                );
            });
        }
        drop(admission);

        h.update(|editor| {
            editor
                .document
                .with_crop_viewport(|viewport| viewport.zoom = Some(12.))
        });
        h.step();
        wait_for(&mut h, |editor| {
            editor.document.visit.preview.working.idle()
        });
        let zoomed = painted_scope(&mut h);
        h.read(|editor| {
            assert_full_scope(editor, &zoomed);
            let frame = zoomed.view().frame();
            assert_eq!(frame.composition, cropped.uncropped());
            assert_eq!(
                frame.output,
                editor.canvas_frame.displayed.as_ref().unwrap().size()
            );
            assert!(frame.max.0[0] - frame.min.0[0] < 128.);
        });

        let admission = crate::background::testing::pause();
        h.update(|editor| {
            let (layout, density) = editor.canvas_frame.layout.unwrap();
            editor.document.with_crop_viewport(|viewport| {
                viewport.pan(layout, density, egui::vec2(-240., 0.))
            });
        });
        let panned = painted_scope(&mut h);
        h.read(|editor| {
            assert!(!editor.document.visit.preview.working.support_ready());
            assert!(panned.view().is_composite());
            assert!(panned.view().frame().min.0[0] > zoomed.view().frame().min.0[0]);
            assert_full_scope(editor, &panned);
        });
        drop(admission);
    });
}

fn proxy_then_rendering(repaired: bool) {
    editor_harness(|mut h, _| {
        h.update(|editor| editor.document.fixture().project.input = InputSettings::Digital {});
        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.visit.preview.working.idle()
        });
        stage(&mut h, "Photo");
        let button = h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten");
        button.scroll_to_me();
        h.try_run_realtime().unwrap();
        let acquisition = crate::background::testing::pause();
        h.update(|editor| {
            if repaired {
                let id = editor.document.visit.current_source.unwrap();
                editor
                    .document
                    .fixture()
                    .project
                    .source_mut(id)
                    .unwrap()
                    .repairs
                    .insert(
                        crate::dust_repair::RepairMask::new([90, 30], [2, 2], vec![true; 4])
                            .unwrap(),
                        crate::dust_repair::RepairOrigin::Manual,
                        [-39, 0],
                    )
                    .unwrap();
            }
            editor.document.visit.preview.working.clear();
        });
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
            .click();
        h.step();
        h.read(|editor| {
            assert!(
                editor
                    .document
                    .crop_edit()
                    .is_some_and(|edit| edit.layout.is_some()),
                "the toolbar opens Crop before the canvas paints"
            );
            assert!(
                editor.canvas_frame.displayed.is_some(),
                "paint temporary feedback"
            );
            assert!(
                editor.document.visit.preview.fallback.rendered().is_some(),
                "use the available camera proxy even with repairs"
            );
            let working = &editor.document.visit.preview.working;
            assert!(working.displayed.is_none());
            assert!(
                working.preparing(),
                "Crop requests rendering without a repair-specific exception"
            );
            assert!(!working.support_ready());
        });
        save_capture(
            &h.render().unwrap(),
            if repaired {
                "crop-render-repairs-proxy"
            } else {
                "crop-render-clean-proxy"
            },
        );
        drop(acquisition);
        wait_for(&mut h, |editor| {
            editor.document.visit.preview.working.idle()
                && editor.document.visit.preview.fallback.demand().is_none()
                && editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .is_some_and(|painted| {
                        editor
                            .document
                            .visit
                            .preview
                            .working
                            .displayed
                            .as_ref()
                            .is_some_and(|view| Arc::ptr_eq(view, painted.view()))
                    })
        });
        save_capture(
            &h.render().unwrap(),
            if repaired {
                "crop-render-repairs-completed"
            } else {
                "crop-render-clean-completed"
            },
        );
        h.read(|editor| {
            let view = editor.canvas_frame.displayed.as_ref().unwrap().view();
            assert_eq!(
                view.capture().recipe().unwrap().repairs.len(),
                usize::from(repaired)
            );
            let ready = editor.document.visit.source.ready.as_ref().unwrap();
            assert_eq!(
                view.frame().composition,
                Composition::new(ready.area(), Default::default(), Default::default()).unwrap(),
                "render the uncropped photograph beneath the draft"
            );
        });
        h.update(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .preparation_failed(Error::Gpu("Fixture rendering failure".into()))
        });
        h.run_steps(2);
        let error =
            h.get_by_label("Preview not updated — showing previous image: calculation failed");
        h.read(|editor| {
            assert!(error.rect().top() >= editor.canvas_frame.layout.unwrap().0.canvas.bottom());
            assert_eq!(
                editor.document.visit.preview.working.error(),
                Some(&Error::Gpu("Fixture rendering failure".into()))
            );
        });
        save_capture(
            &h.render().unwrap(),
            if repaired {
                "crop-render-repairs-error"
            } else {
                "crop-render-clean-error"
            },
        );
    });
}
