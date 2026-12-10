use super::*;

#[test]
fn film_base_alone_paints_the_positive_and_enables_gamma_picker() {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut h);
        h.read(|editor| {
            assert!(editor.calibration().is_none());
            assert!(editor.document.source);
        });
        let role = egui::accesskit::Role::Button;
        scroll_to_control(&mut h, role, "Gamma & balance");
        assert!(
            h.get_by_role_and_label(role, calibration::GAMMA_PICK_LABEL)
                .accesskit_node()
                .is_disabled()
        );

        open(&mut h, PickerCase::Dmin);
        let point = h.read(|editor| {
            editor
                .active_canvas()
                .last_layout
                .unwrap()
                .0
                .screen_point(egui::pos2(32., 32.))
        });
        masks::pointer(&mut h, point, true);
        masks::pointer(&mut h, point, false);
        wait_for(&mut h, |editor| {
            editor.dmin().is_some()
                && !editor.measurement_pending()
                && !editor.interaction_blocked()
        });
        workflow::wait_settled(&mut h);
        h.render().unwrap();
        h.read(|editor| {
            let measured = editor.dmin().unwrap();
            assert!((measured - DVec3::splat(3000. / 4031.)).abs().max_element() <= 2. / 65535.);
            assert!(editor.test_pick().is_none());
            assert!(!editor.canvas_inspection());
            assert!(
                !editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .capture()
                    .is_inspection()
            );
        });
        scroll_to_control(&mut h, role, calibration::GAMMA_PICK_LABEL);
        assert!(
            !h.get_by_role_and_label(role, calibration::GAMMA_PICK_LABEL)
                .accesskit_node()
                .is_disabled()
        );
    });
}

#[test]
fn working_rendering_progresses_while_modal_input_is_reserved() {
    editor_harness(|mut h, _| {
        h.update(|editor| editor.document.project.input = InputSettings::Digital {});
        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut h);
        open(&mut h, PickerCase::Wb);
        workflow::wait_settled(&mut h);
        let before = h.read(|editor| {
            editor
                .document
                .visit
                .working_view
                .displayed
                .clone()
                .unwrap()
        });
        h.update(|editor| {
            editor.set_test_photo_settings(|photo| photo.exposure = 0.75);
            editor.set_test_busy(true);
        });
        h.step();
        workflow::wait_settled(&mut h);
        h.render().unwrap();
        h.read(|editor| {
            assert!(editor.interaction_blocked());
            let displayed = editor.canvas_frame.displayed.as_ref().unwrap().view();
            assert!(displayed.capture() != before.capture());
            assert!(Arc::ptr_eq(
                displayed,
                editor
                    .document
                    .visit
                    .working_view
                    .displayed
                    .as_ref()
                    .unwrap()
            ));
        });
        h.update(|editor| editor.set_test_busy(false));
    });
}

#[test]
fn picker_preserves_display_and_manual_source_navigation() {
    workflow::calibrated_workflow(|mut h, _, _directory| {
        let asset = crate::editor::kittest_tests::looks::constant_asset(0.4);
        h.enter(|editor, cx| editor.select_look(look::Source::Loaded(asset.clone()), cx));
        wait_for(&mut h, |editor| editor.document.lut.pending.is_none());
        h.update(|editor| {
            let area = editor.selected_area().unwrap();
            editor
                .accept_crop(Crop {
                    center: [
                        f64::from(area.x) + f64::from(area.width) * 0.5,
                        f64::from(area.y) + f64::from(area.height) * 0.5,
                    ],
                    size: [area.width / 2, area.height / 2],
                    angle: 0.11,
                })
                .unwrap();
            editor.photo_orientation_mut().turn_clockwise();
        });
        for (size, width) in [
            (egui::vec2(1100., 800.), 315.),
            (egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut h, size, width);
            for source in [false, true] {
                for kind in [
                    PickerCase::Dmin,
                    PickerCase::Gamma,
                    PickerCase::RollWb,
                    PickerCase::Wb,
                ] {
                    stage(
                        &mut h,
                        if matches!(kind, PickerCase::Wb) {
                            "Photo"
                        } else {
                            "Roll"
                        },
                    );
                    h.update(|editor| {
                        editor.document.source = source;
                        editor.document.visit.canvas.viewport = Default::default();
                    });
                    h.step();
                    h.update(|editor| {
                        let (layout, density) = editor.active_canvas().last_layout.unwrap();
                        let viewport = &mut editor.document.visit.canvas.viewport;
                        viewport.zoom_at(
                            layout,
                            density,
                            layout.scale * density * 1.5,
                            layout.canvas.center(),
                        );
                        let layout =
                            viewport.layout_composition(layout.canvas, layout.composition, density);
                        viewport.pan(layout, density, egui::vec2(15., -10.));
                    });
                    h.step();
                    workflow::wait_settled(&mut h);
                    h.render().unwrap();
                    let (view, composition, viewport, project) = h.read(|editor| {
                        (
                            editor
                                .canvas_frame
                                .displayed
                                .as_ref()
                                .unwrap()
                                .view()
                                .clone(),
                            editor.active_canvas().last_layout.unwrap().0.composition,
                            editor.document.visit.canvas.viewport,
                            editor.document.project.clone(),
                        )
                    });
                    open(&mut h, kind);
                    h.render().unwrap();
                    h.read(|editor| {
                        assert_eq!(editor.test_pick(), Some(kind.display()));
                        assert_eq!(editor.document.source, source);
                        assert_eq!(editor.canvas_inspection(), source);
                        assert_eq!(editor.document.visit.canvas.viewport, viewport);
                        assert_eq!(
                            editor.active_canvas().last_layout.unwrap().0.composition,
                            composition
                        );
                        assert!(
                            Arc::ptr_eq(
                                editor.canvas_frame.displayed.as_ref().unwrap().view(),
                                &view
                            ),
                            "opening {kind:?} must retain the rendered image"
                        );
                        assert_eq!(editor.document.project, project);
                    });
                    h.get_by_label("View source").click();
                    h.step();
                    workflow::wait_settled(&mut h);
                    h.render().unwrap();
                    h.read(|editor| {
                        assert_eq!(editor.test_pick(), Some(kind.display()));
                        assert_eq!(editor.document.source, !source);
                        assert_eq!(editor.canvas_inspection(), !source);
                        assert!(
                            editor
                                .canvas_frame
                                .displayed
                                .as_ref()
                                .unwrap()
                                .view()
                                .capture()
                                != view.capture()
                        );
                        assert_eq!(editor.document.visit.canvas.viewport, viewport);
                        assert_eq!(
                            editor.active_canvas().last_layout.unwrap().0.composition,
                            composition
                        );
                    });
                    h.get_by_label("100%").click();
                    h.step();
                    let navigated = h.read(|editor| {
                        assert_eq!(editor.document.visit.canvas.viewport.zoom, Some(1.));
                        assert_eq!(editor.test_pick(), Some(kind.display()));
                        editor.document.visit.canvas.viewport
                    });
                    h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
                        .click();
                    h.step();
                    h.read(|editor| {
                        assert!(editor.test_pick().is_none());
                        assert_eq!(editor.document.visit.canvas.viewport, navigated);
                        assert_eq!(editor.document.source, !source);
                        assert_eq!(editor.document.project, project);
                    });
                }
            }
        }
    });
}
