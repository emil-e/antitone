use super::*;

#[test]
fn film_base_alone_paints_the_positive_and_enables_gamma_picker() {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut h);
        h.read(|editor| {
            assert!(editor.calibration().is_none());
            assert!(editor.document.view().showing_source());
        });
        use egui::accesskit::Role;
        scroll_to_control(&mut h, Role::Button, "Calibration");
        let header = h.get_by_role_and_label(Role::Button, "Calibration").rect();
        let analyze = h
            .get_by_role_and_label(Role::Button, "Analyze roll…")
            .rect();
        let base = h
            .get_by_role_and_label(Role::Button, "Pick Dmin (film base)")
            .rect();
        let gamma = h.get_by_role_and_label(Role::SpinButton, "Gamma").rect();
        let wheel = h.get_by_label("Gamma balance wheel").rect();
        let picker = h.get_by_role_and_label(Role::Button, calibration::GAMMA_PICK_LABEL);
        let reset = h.get_by_role_and_label(Role::Button, "Reset Calibration");
        let pin = h.get_by_role_and_label(Role::Button, "Hold midtone colour");
        let axis = |label| {
            h.get_all_by_role_and_label(Role::SpinButton, label)
                .map(|node| node.rect())
                .find(|rect| (wheel.top()..=wheel.bottom()).contains(&rect.center().y))
                .expect("gamma balance axis beside the wheel")
        };
        let (warmth, tint) = (axis("Warmth"), axis("Tint"));
        assert!(header.bottom() < analyze.top());
        assert!(analyze.bottom() < base.top() && base.bottom() < gamma.top());
        assert!(base.top() - analyze.bottom() > gamma.top() - base.bottom());
        assert!(gamma.bottom() <= wheel.top());
        assert!(warmth.right() <= wheel.left() && tint.right() <= wheel.left());
        assert!((gamma.right() - warmth.right()).abs() < 1.);
        assert!(header.y_range().contains(reset.rect().center().y));
        assert!(header.right() <= reset.rect().left());
        for rect in [picker.rect(), pin.rect()] {
            assert!((gamma.center().y - rect.center().y).abs() <= 1.);
            assert!(wheel.x_range().contains(rect.center().x));
            assert!(gamma.right() <= rect.left() && rect.bottom() <= wheel.top());
        }
        assert!(pin.rect().right() < picker.rect().left());
        let tools = pin.rect().union(picker.rect());
        assert!((tools.center().x - wheel.center().x).abs() <= 1.);
        assert!(picker.accesskit_node().is_disabled());
        assert!(reset.accesskit_node().is_disabled());

        open(&mut h, PickerCase::Dmin);
        let point = h.read(|editor| {
            editor
                .canvas_frame
                .layout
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
            assert!(!editor.document.view().showing_source());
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
        scroll_to_control(&mut h, Role::Button, calibration::GAMMA_PICK_LABEL);
        assert!(
            !h.get_by_role_and_label(Role::Button, calibration::GAMMA_PICK_LABEL)
                .accesskit_node()
                .is_disabled()
        );
    });
}

#[test]
fn calibration_reset_supersedes_pending_gamma_and_undo_restores_the_grade() {
    use crate::editor::history::Direction;
    use crate::processing::{Characteristic, DEFAULT_GAMMA, FilmInterpretation, Material};
    use egui::accesskit::Role;

    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        let before = h.update(|editor| {
            editor.set_balance(crate::color::Balance {
                warmth: 0.1,
                tint: -0.05,
            });
            editor.set_characteristic(Characteristic {
                gamma: 0.9,
                toe: 1.1,
                shoulder: 0.01,
            });
            {
                let mut fixture = editor.document.fixture();
                let baseline = fixture.project.input.film_baseline_mut().unwrap();
                baseline.wb.warmth = 0.2;
                baseline.exposure = 0.5;
            }
            editor.document.accepted().project.clone()
        });
        let mut expected = before.clone();
        let Some(FilmInterpretation::Negative {
            dmin,
            characteristic,
            material: Material::Colour { gamma_balance },
        }) = expected.input.film_interpretation_mut()
        else {
            panic!("test requires a calibrated negative");
        };
        *dmin = None;
        characteristic.gamma = DEFAULT_GAMMA;
        *gamma_balance = Default::default();

        let gate = crate::editor::measurement::testing::Gate::after_work();
        h.update(|editor| editor.document.gamma_pivot.edit_gate = Some(gate.clone()));
        workflow::enter_numeric(&mut h, "Gamma", "1.1");
        let solve = gate.next(&mut h.application);
        let reset = "Reset Calibration";
        scroll_to_control(&mut h, Role::Button, reset);
        h.get_by_role_and_label(Role::Button, reset).click();
        h.step();
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project, expected);
            assert!(editor.document.view().showing_source());
            assert!(editor.document.gamma_pivot.requested_gamma().is_none());
            assert_eq!(editor.history_label(Direction::Undo), Some(reset));
        });
        h.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        let completed = solve.completed.clone();
        solve.run();
        completed.wait(&mut h.application);
        h.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn working_rendering_progresses_while_modal_input_is_reserved() {
    editor_harness(|mut h, _| {
        h.update(|editor| editor.document.fixture().project.input = InputSettings::Digital {});
        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut h);
        open(&mut h, PickerCase::Wb);
        workflow::wait_settled(&mut h);
        let before = h.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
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
                    .view()
                    .preview()
                    .working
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
        let asset = crate::editor::kittest_tests::colour_treatments::constant_asset(0.4);
        h.enter(|editor, cx| {
            editor.select_treatment(treatments::Source::Loaded(asset.clone()), cx)
        });
        wait_for(&mut h, |editor| {
            editor.document.rendering.pending_lut().is_none()
        });
        h.update(|editor| {
            let area = editor.document.view().area().unwrap();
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
                    PickerCase::FilmWb,
                    PickerCase::Wb,
                ] {
                    stage(
                        &mut h,
                        if matches!(kind, PickerCase::Wb) {
                            "Photo"
                        } else {
                            "Conversion"
                        },
                    );
                    h.update(|editor| {
                        editor.document.view().set_source(source);
                        editor.document.view().set_viewport(Default::default());
                    });
                    h.step();
                    h.update(|editor| {
                        let (layout, density) = editor.canvas_frame.layout.unwrap();
                        let mut viewport = editor.document.view().viewport_mut();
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
                            editor.canvas_frame.layout.unwrap().0.composition,
                            editor.document.view().viewport(),
                            editor.document.accepted().project.clone(),
                        )
                    });
                    open(&mut h, kind);
                    h.render().unwrap();
                    h.read(|editor| {
                        assert_eq!(editor.test_pick(), Some(kind.display()));
                        assert_eq!(editor.document.view().showing_source(), source);
                        assert_eq!(editor.document.view().showing_source(), source);
                        assert_eq!(editor.document.view().viewport(), viewport);
                        assert_eq!(
                            editor.canvas_frame.layout.unwrap().0.composition,
                            composition
                        );
                        assert!(
                            Arc::ptr_eq(
                                editor.canvas_frame.displayed.as_ref().unwrap().view(),
                                &view
                            ),
                            "opening {kind:?} must retain the rendered image"
                        );
                        assert_eq!(editor.document.accepted().project, project);
                    });
                    h.get_by_label("View source").click();
                    h.step();
                    workflow::wait_settled(&mut h);
                    h.render().unwrap();
                    h.read(|editor| {
                        assert_eq!(editor.test_pick(), Some(kind.display()));
                        assert_eq!(editor.document.view().showing_source(), !source);
                        assert_eq!(editor.document.view().showing_source(), !source);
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
                        assert_eq!(editor.document.view().viewport(), viewport);
                        assert_eq!(
                            editor.canvas_frame.layout.unwrap().0.composition,
                            composition
                        );
                    });
                    h.get_by_label("100%").click();
                    h.step();
                    let navigated = h.read(|editor| {
                        assert_eq!(editor.document.view().viewport().zoom, Some(1.));
                        assert_eq!(editor.test_pick(), Some(kind.display()));
                        editor.document.view().viewport()
                    });
                    h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
                        .click();
                    h.step();
                    h.read(|editor| {
                        assert!(editor.test_pick().is_none());
                        assert_eq!(editor.document.view().viewport(), navigated);
                        assert_eq!(editor.document.view().showing_source(), !source);
                        assert_eq!(editor.document.accepted().project, project);
                    });
                }
            }
        }
    });
}
