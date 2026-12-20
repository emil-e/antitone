use super::*;
use glam::DMat3;

mod rendering;

fn assert_crop_patch_pixels(harness: &mut Harness<'_, Editor>, capture: &RefCell<FloatCapture>) {
    harness.event(egui::Event::PointerGone);
    harness.step();
    harness.render().unwrap();
    let (layout, pipeline, target) = harness.read(|editor| {
        let ready = editor.document.visit.source.ready.as_ref().unwrap();
        (
            editor.document.crop_edit().unwrap().layout.unwrap(),
            editor
                .document
                .project_snapshot()
                .source(editor.document.visit.current_source.unwrap())
                .map(|source| source.grade_snapshot())
                .and_then(|layers| {
                    crate::adjustment_layers::AdjustmentLayerPipeline::new(
                        editor.document.accepted().project.input.clone(),
                        editor.document.accepted().project.input.film_baseline(),
                        layers,
                        DMat3::from_cols_array_2d(&ready.key.development().camera_to_ap1),
                    )
                })
                .unwrap(),
            editor.document.target(),
        )
    });
    let target_output = display_reference(harness, target);
    let output = capture.borrow();
    let mut checked = 0;
    // Authored uniform tile centres, independent of the proxy/composition implementation.
    for (point, codes) in [
        ([32., 32.], [3000., 3000., 3000.]),
        ([96., 32.], [128., 128., 128.]),
        ([160., 32.], [1000., 1000., 1000.]),
        ([224., 32.], [2400., 1200., 600.]),
        ([32., 96.], [1200., 2400., 600.]),
        ([96., 96.], [600., 1200., 2400.]),
        ([160., 96.], [3200., 3200., 3200.]),
        ([224., 96.], [600., 1000., 1800.]),
        ([32., 160.], [256., 256., 256.]),
        ([96., 160.], [512., 512., 512.]),
        ([160., 160.], [1024., 1024., 1024.]),
        ([224., 160.], [2048., 2048., 2048.]),
    ] {
        let position = layout.screen_point(egui::pos2(point[0], point[1]));
        // Outside the frame is intentionally shaded; leave artwork and clipped pixels out.
        if !layout.image.shrink(12.).contains(position)
            || !layout.canvas.shrink(12.).contains(position)
        {
            continue;
        }
        let camera = DVec3::from_array(codes) / 4031.;
        let working = pipeline.apply(camera, point.map(|v| v as u32)).unwrap().rgb;
        let linear = target.linear_to_srgb() * target_output(working);
        let actual = output.pixels
            [position.y.floor() as usize * output.size[0] as usize + position.x.floor() as usize];
        for c in 0..3 {
            let value = linear[c].abs();
            let expected = linear[c].signum()
                * if value <= 0.0031308 {
                    value * 12.92
                } else {
                    1.055 * value.powf(1. / 2.4) - 0.055
                };
            assert!(
                (f64::from(actual[c]) - expected).abs() < 0.004,
                "source={point:?}, screen={position:?}, actual={actual:?}, expected={expected}, linear={linear:?}, frame={:?}",
                layout.composition,
            );
        }
        checked += 1;
    }
    assert!(
        checked >= 2,
        "fixture must expose multiple distinguishable patches, got {checked}"
    );
}

#[test]
fn crop_aspect_has_a_stable_label_and_reports_the_value_after_swapping() {
    use egui::accesskit::Role;

    tools::calibrated_harness(|mut h| {
        set_layout(&mut h, egui::vec2(800., 600.), 270.);
        tools::crop_draft(&mut h);
        scroll_to_control(&mut h, Role::ComboBox, "Aspect");
        let aspect = h.get_by_role_and_label(Role::ComboBox, "Aspect");
        assert_eq!(aspect.value().as_deref(), Some("Free"));
        aspect.focus();
        h.step();
        h.key_press(egui::Key::Space);
        h.step();
        let free = h.read(|editor| editor.document.crop_edit().unwrap().draft);
        h.get_by_label("3:2").click();
        h.step();
        h.step();
        h.read(|editor| assert_ne!(editor.document.crop_edit().unwrap().draft, free));
        assert_eq!(
            h.get_by_role_and_label(Role::ComboBox, "Aspect")
                .value()
                .as_deref(),
            Some("3:2")
        );
        let swap = h.get_by_role_and_label(Role::Button, "Swap portrait / landscape");
        assert!(
            h.get_by_role_and_label(Role::ComboBox, "Aspect")
                .rect()
                .right()
                <= swap.rect().left()
        );
        let landscape = h.read(|editor| editor.document.crop_edit().unwrap().draft);
        swap.click();
        h.step();
        assert_eq!(
            h.get_by_role_and_label(Role::ComboBox, "Aspect")
                .value()
                .as_deref(),
            Some("2:3")
        );
        h.read(|editor| assert_ne!(editor.document.crop_edit().unwrap().draft, landscape));
    });
}

#[test]
fn crop_owned_view_retires_without_accepting_drafts_or_overwriting_normal_navigation() {
    editor_harness(|mut h, _| {
        h.update(|editor| {
            editor.document.fixture().project.input = crate::processing::InputSettings::Digital {};
        });
        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.visit.source.ready.is_some()
        });
        stage(&mut h, "Photo");
        for exit in ["Cancel", "Dust repair", "Escape while dragging"] {
            h.get_by_label("patches.dng").click();
            h.step();
            wait_for(&mut h, |editor| {
                !editor.interaction_blocked() && editor.document.visit.source.ready.is_some()
            });
            h.update(|editor| {
                let (layout, density) = editor.canvas_frame.layout.unwrap();
                let viewport = &mut editor.document.visit.viewport;
                viewport.zoom_at(
                    layout,
                    density,
                    layout.scale * density * 2.,
                    layout.canvas.center(),
                );
                let layout =
                    viewport.layout_composition(layout.canvas, layout.composition, density);
                viewport.pan(layout, density, egui::vec2(35., -20.));
            });
            h.step();
            let (normal, project, undo) = h.read(|editor| {
                (
                    editor.document.visit.viewport,
                    editor.document.accepted().project.clone(),
                    editor
                        .history_label(super::super::history::Direction::Undo)
                        .map(str::to_owned),
                )
            });
            assert!(normal.zoom.is_some());
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
                .click();
            h.step();
            wait_for(&mut h, |editor| {
                editor
                    .document
                    .crop_edit()
                    .is_some_and(|edit| edit.layout.is_some())
            });
            let initial = h.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
            let end = initial.image.min + egui::vec2(25., 18.);
            if exit == "Escape while dragging" {
                h.hover_at(initial.image.min);
                h.event(egui::Event::PointerButton {
                    pos: initial.image.min,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
                h.step();
                h.hover_at(end);
                h.step();
            } else {
                drag(&mut h, initial.image.min, end);
            }
            h.read(|editor| {
                assert_ne!(
                    editor.document.crop_edit().unwrap().draft,
                    initial.composition.crop()
                );
                assert_eq!(editor.document.visit.viewport, normal);
                let selected = editor.document.crop_viewport();
                assert_ne!(
                    selected, normal,
                    "fixture must distinguish temporary from normal view"
                );
            });
            if exit == "Cancel" && std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
                h.event(egui::Event::PointerGone);
                h.step();
                save_capture(&h.render().unwrap(), "crop-tool");
            }
            if exit == "Escape while dragging" {
                h.key_press(egui::Key::Escape);
                h.step();
                h.hover_at(end + egui::vec2(55., 32.));
            } else {
                let control = h.get_by_label(exit);
                assert!(!control.accesskit_node().is_disabled());
                control.click();
            }
            h.step();
            wait_for(&mut h, |editor| {
                !editor.interaction_blocked()
                    && editor.document.crop_edit().is_none()
                    && editor.document.visit.source.ready.is_some()
            });
            h.read(|editor| {
                assert_eq!(editor.document.accepted().project, project);
                assert_eq!(
                    editor
                        .history_label(super::super::history::Direction::Undo)
                        .map(str::to_owned),
                    undo
                );
                assert_eq!(editor.document.visit.viewport, normal);
                let (layout, _) = editor.canvas_frame.layout.unwrap();
                assert_eq!(
                    layout.composition.crop(),
                    Crop::from_region(layout.composition.area())
                );
            });
            if exit == "Escape while dragging" {
                h.event(egui::Event::PointerButton {
                    pos: end + egui::vec2(55., 32.),
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
                h.step();
                let center = h.read(|editor| editor.canvas_frame.layout.unwrap().0.canvas.center());
                drag(&mut h, center, center + egui::vec2(20., 12.));
                h.read(|editor| {
                    assert_ne!(
                        editor.document.visit.viewport, normal,
                        "a fresh normal-view drag must still pan"
                    )
                });
            } else if exit == "Dust repair" {
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Done")
                    .click();
                h.step();
            }
        }
        // Positive control: acceptance is still a real edit with a working undo path.
        h.get_by_label("patches.dng").click();
        h.step();
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.visit.source.ready.is_some()
        });
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
            .click();
        h.step();
        wait_for(&mut h, |editor| {
            editor
                .document
                .crop_edit()
                .is_some_and(|edit| edit.layout.is_some())
        });
        let initial = h.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
        drag(
            &mut h,
            initial.image.min,
            initial.image.min + egui::vec2(25., 18.),
        );
        let draft = h.read(|editor| editor.document.crop_edit().unwrap().draft);
        h.get_by_label("Apply").click();
        h.step();
        h.read(|editor| {
            assert_eq!(editor.photo_crop(), Some(draft));
            assert!(editor.document.crop_edit().is_none());
        });
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.step();
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.read(|editor| assert!(editor.photo_crop().is_none()));
    });
}

#[test]
fn crop_preview_keeps_original_coordinate_repairs_through_rotation_and_resize() {
    let directory = tempfile::tempdir().unwrap();
    let mut bytes = std::fs::read(fixture("patches.dng")).unwrap();
    assert_eq!(
        bytes.len(),
        98_950,
        "declared single-strip authored fixture"
    );
    let strip = bytes.len() - 256 * 192 * 2;
    // A tiny dark sensor defect inside the independently declared uniform 3200-code plateau.
    for y in 94..98 {
        for x in 158..162 {
            let at = strip + (y * 256 + x) * 2;
            assert_eq!(
                u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()),
                3264
            );
            bytes[at..at + 2].copy_from_slice(&192_u16.to_le_bytes());
        }
    }
    let damaged = directory.path().join("damaged.dng");
    std::fs::write(&damaged, bytes).unwrap();
    editor_harness(|mut h, capture| {
        h.update(|e| {
            e.document.fixture().project.input = crate::processing::InputSettings::Digital {};
        });
        h.enter(|e, cx| e.add_raws(vec![damaged], cx));
        wait_for(&mut h, |e| {
            !e.interaction_blocked() && e.document.visit.source.ready.is_some()
        });
        h.update(|e| {
            e.document.source = false;
            e.set_test_photo_settings(|photo| photo.exposure = 0.75);
            e.photo_orientation_mut().turn_clockwise();
            e.photo_orientation_mut().flip_vertical = true;
        });
        wait_for(&mut h, |e| e.document.visit.preview.working.idle());
        h.event(egui::Event::PointerGone);
        h.step();
        h.render().unwrap();
        let damaged_value = sampled_patch(&mut h, &capture, false);
        h.update(|e| {
            let id = e.document.visit.current_source.unwrap();
            e.document
                .fixture()
                .project
                .source_mut(id)
                .unwrap()
                .repairs
                .insert(
                    crate::dust_repair::RepairMask::new([155, 91], [10, 10], vec![true; 100])
                        .unwrap(),
                    crate::dust_repair::RepairOrigin::Manual,
                    [0, 64],
                )
                .unwrap();
        });
        h.step();
        h.read(|e| {
            assert!(
                e.canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .capture()
                    .recipe()
                    .unwrap()
                    .repairs
                    .is_empty()
            );
            assert!(!e.document.source && e.document.flat_edit().is_none());
            assert!(e.dust_signature().is_some());
            assert_eq!(
                e.document
                    .accepted()
                    .dust_repairs(e.document.visit.current_source.unwrap())
                    .unwrap()
                    .repairs()
                    .len(),
                1
            );
        });
        wait_for(&mut h, repaired_canvas_ready);
        let healthy = sampled_patch(&mut h, &capture, true);
        assert!(
            (damaged_value - healthy).abs() > 0.05,
            "fixture defect must be visible before repair"
        );
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
            .click();
        h.step();
        h.try_run_realtime().unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Angle")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_label("Show thirds guides").click();
        h.step();
        for (angle, size) in [
            (0., egui::vec2(1100., 800.)),
            (0.19, egui::vec2(800., 600.)),
        ] {
            h.update(|e| {
                let state = e.document.crop_state().unwrap();
                let draft = &mut state.borrow_mut().draft;
                draft.size = [190, 120];
                draft.angle = angle;
            });
            h.set_size(size);
            h.event(egui::Event::PointerGone);
            h.step();
            wait_for(&mut h, |e| {
                e.document.crop_edit().unwrap().layout.is_some() && repaired_canvas_ready(e)
            });
            sampled_patch(&mut h, &capture, true);
        }
    });

    fn repaired_canvas_ready(e: &Editor) -> bool {
        let Some(painted) = &e.canvas_frame.displayed else {
            return false;
        };
        let Ok(expected) = e.document.photograph() else {
            return false;
        };
        expected.repairs.len() == 1
            && painted
                .view()
                .capture()
                .recipe()
                .is_some_and(|recipe| recipe.as_ref() == &expected)
            && !painted.view().in_flight()
            && e.document.visit.preview.working.idle()
    }

    fn sampled_patch(
        h: &mut Harness<'_, Editor>,
        capture: &RefCell<FloatCapture>,
        healed: bool,
    ) -> f64 {
        // Rendering updates capture after the callback has submitted the selected DisplayFrame.
        h.render().unwrap();
        let (position, pipeline, target) = h.read(|e| {
            let layout = e
                .document
                .crop_edit()
                .and_then(|edit| edit.layout)
                .unwrap_or_else(|| e.canvas_frame.layout.unwrap().0);
            let position = layout.screen_point(egui::pos2(160., 96.));
            assert!(
                layout.image.shrink(8.).contains(position)
                    && layout.canvas.shrink(8.).contains(position)
            );
            let ready = e.document.visit.source.ready.as_ref().unwrap();
            (
                position,
                e.document
                    .project_snapshot()
                    .source(e.document.visit.current_source.unwrap())
                    .map(|source| source.grade_snapshot())
                    .and_then(|layers| {
                        crate::adjustment_layers::AdjustmentLayerPipeline::new(
                            e.document.accepted().project.input.clone(),
                            e.document.accepted().project.input.film_baseline(),
                            layers,
                            ready.developed.camera_to_ap1(),
                        )
                    })
                    .unwrap(),
                e.document.target(),
            )
        });
        let diagnostic = h.read(|e| {
            format!(
                "crop={} idle={} updating={} evaluations={:?} displayed_repairs={:?} painted_repairs={:?} painted_frame={:?} status={}",
                e.document.crop_edit().is_some(),
                e.document.visit.preview.working.idle(),
                e.document.visit.preview.working.updating,
                e.dust_signature().map(|_| e.dust_images().len()),
                e.document.visit.preview.working.displayed.as_ref().and_then(|v| v.capture().recipe()).map(|recipe| recipe.repairs.len()),
                e.canvas_frame.displayed.as_ref().and_then(|p| p.view().capture().recipe()).map(|recipe| recipe.repairs.len()),
                e.canvas_frame.displayed.as_ref().map(|p| p.view().frame()),
                e.status,
            )
        });
        let output = capture.borrow();
        let actual = output.pixels
            [position.y.floor() as usize * output.size[0] as usize + position.x.floor() as usize];
        if healed {
            let working = pipeline
                .apply(DVec3::splat(3200. / 4031.), [160, 96])
                .unwrap()
                .rgb;
            let linear = target.linear_to_srgb() * display_reference(h, target)(working);
            for c in 0..3 {
                let expected = if linear[c] <= 0.0031308 {
                    linear[c] * 12.92
                } else {
                    1.055 * linear[c].powf(1. / 2.4) - 0.055
                };
                assert!(
                    (f64::from(actual[c]) - expected).abs() < 0.004,
                    "{actual:?} vs {expected}; {diagnostic}"
                );
            }
        }
        f64::from(actual[0])
    }
}

#[test]
fn crop_pixels_follow_straightening_orientation_resize_and_clipped_navigation() {
    for (turns, reflected, digital) in [
        (crate::geometry::QuarterTurns::Zero, false, true),
        (crate::geometry::QuarterTurns::One, true, true),
        (crate::geometry::QuarterTurns::One, true, false),
    ] {
        editor_harness(|mut harness, capture| {
            if digital {
                harness.update(|editor| {
                    editor.document.fixture().project.input =
                        crate::processing::InputSettings::Digital {};
                });
            }
            harness.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
            wait_opened_photo(&mut harness);
            harness.update(|editor| {
                assert!(
                    editor.document.visit.source.ready.is_some(),
                    "{}",
                    editor.status
                );
                if !digital {
                    editor.set_dmin(Some(DVec3::splat(3000. / 4031.)));
                    editor.set_gamma(0.75);
                }
                editor.document.source = false;
                editor.set_test_photo_settings(|photo| {
                    photo.exposure = 0.75;
                    photo.wb = Balance {
                        warmth: 0.1,
                        tint: -0.05,
                    }
                });
                editor.photo_orientation_mut().turns = turns;
                if let Some(scan) = editor
                    .document
                    .fixture()
                    .project
                    .input
                    .scan_orientation_mut()
                {
                    scan.flip_horizontal = reflected;
                } else {
                    editor.photo_orientation_mut().flip_horizontal = reflected;
                }
            });
            stage(&mut harness, "Photo");
            harness
                .get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
                .click();
            harness.step();
            harness.try_run_realtime().unwrap();
            harness
                .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Angle")
                .scroll_to_me();
            harness.try_run_realtime().unwrap();
            harness.get_by_label("Show thirds guides").click();
            harness.step();
            assert_crop_patch_pixels(&mut harness, &capture);

            harness
                .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Angle")
                .click();
            harness.step();
            assert!(harness.ctx.text_edit_focused());
            harness.event(egui::Event::Text("23".into()));
            harness.event(egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
            harness.read(|editor| {
                assert!(
                    (editor
                        .document
                        .crop_edit()
                        .unwrap()
                        .draft
                        .angle
                        .abs()
                        .to_degrees()
                        - 23.)
                        .abs()
                        < 1e-6
                );
            });
            assert_crop_patch_pixels(&mut harness, &capture);

            let before =
                harness.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
            drag(
                &mut harness,
                before.image.min,
                before.image.min + egui::vec2(20., 15.),
            );
            harness.read(|editor| {
                assert_ne!(
                    editor.document.crop_edit().unwrap().draft,
                    before.composition.crop()
                )
            });
            assert_crop_patch_pixels(&mut harness, &capture);

            // Explicit zoom/pan is viewport fixture setup; the rendered callback must clip,
            // not squeeze the whole texture into the visible portion of its rectangle.
            harness.update(|editor| {
                let layout = editor.document.crop_edit().unwrap().layout.unwrap();
                let density = 1.;
                editor.document.with_crop_viewport(|viewport| {
                    viewport.zoom_at(layout, density, layout.scale * 1.8, layout.image.center())
                });
            });
            harness.step();
            harness.update(|editor| {
                let layout = editor.document.crop_edit().unwrap().layout.unwrap();
                editor
                    .document
                    .with_crop_viewport(|viewport| viewport.pan(layout, 1., egui::vec2(65., -35.)));
            });
            harness.step();
            assert_crop_patch_pixels(&mut harness, &capture);
            harness.get_by_label("Cancel").click();
            harness.step();
            harness.read(|editor| assert!(editor.photo_crop().is_none()));
        });
    }
}

#[test]
fn accepted_grading_survives_crop_apply_cancel_and_tool_replacement() {
    for exit in ["Apply", "Cancel", "Dust repair", "Add linear"] {
        editor_harness(|mut h, _| {
            h.update(|editor| {
                editor.document.fixture().project.input =
                    crate::processing::InputSettings::Digital {};
            });
            h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
            wait_for(&mut h, |editor| {
                !editor.interaction_blocked() && editor.document.visit.source.ready.is_some()
            });
            stage(&mut h, "Photo");
            workflow::enter_numeric(&mut h, "Exposure", "0.75");
            h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.75));
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
                .click();
            h.step();
            wait_for(&mut h, |editor| {
                editor
                    .document
                    .crop_edit()
                    .is_some_and(|edit| edit.layout.is_some())
            });
            let initial = h.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
            drag(
                &mut h,
                initial.image.min,
                initial.image.min + egui::vec2(25., 18.),
            );
            let draft = h.read(|editor| editor.document.crop_edit().unwrap().draft);
            assert_ne!(
                draft,
                initial.composition.crop(),
                "fixture must have an actual unaccepted edit"
            );
            adjustment_layers::show_layers(&mut h);
            h.event(egui::Event::PointerGone);
            h.step();
            h.render().unwrap();
            let exposure = h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure");
            exposure.scroll_to_me();
            h.try_run_realtime().unwrap();
            assert!(
                !h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                    .accesskit_node()
                    .is_disabled()
            );
            h.read(|editor| {
                assert_eq!(editor.document.crop_edit().unwrap().draft, draft);
                assert!(editor.photo_crop().is_none());
                assert_eq!(editor.photo_settings().exposure, 0.75);
            });
            workflow::enter_numeric(&mut h, "Exposure", "0.5");
            h.read(|editor| assert_eq!(editor.document.crop_edit().unwrap().draft, draft));
            let mut expected = h.read(|editor| editor.document.accepted().project.clone());
            let source = h.read(|editor| editor.document.visit.current_source.unwrap());
            if exit == "Apply" {
                expected.source_mut(source).unwrap().crop = Some(draft);
            }
            h.get_by_role_and_label(egui::accesskit::Role::Button, exit)
                .scroll_to_me();
            h.try_run_realtime().unwrap();
            let action = h.get_by_role_and_label(egui::accesskit::Role::Button, exit);
            assert!(!action.accesskit_node().is_disabled());
            action.click();
            h.step();
            wait_for(&mut h, |editor| {
                !editor.interaction_blocked() && !editor.cropping()
            });
            h.read(|editor| {
                assert_eq!(editor.document.accepted().project, expected);
                assert_eq!(editor.photo_settings().exposure, 0.5);
                if exit == "Dust repair" {
                    assert!(editor.dusting());
                }
                if exit == "Add linear" {
                    assert!(editor.creating_mask());
                }
            });
            if exit == "Dust repair" {
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Done")
                    .click();
                h.step();
            } else if exit == "Add linear" {
                h.key_press(egui::Key::Escape);
                h.step();
            }
            if exit == "Apply" {
                h.read(|editor| {
                    assert_eq!(
                        editor.history_label(crate::editor::history::Direction::Undo),
                        Some("Crop")
                    )
                });
                h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
                h.step();
                wait_for(&mut h, |editor| !editor.interaction_blocked());
                h.read(|editor| {
                    assert!(editor.photo_crop().is_none());
                    assert_eq!(editor.photo_settings().exposure, 0.5);
                });
            }
            h.read(|editor| {
                assert_eq!(
                    editor.history_label(crate::editor::history::Direction::Undo),
                    Some("Photo settings")
                )
            });
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
            h.step();
            wait_for(&mut h, |editor| !editor.interaction_blocked());
            h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.75));
            h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
            h.step();
            wait_for(&mut h, |editor| !editor.interaction_blocked());
            h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.));
        });
    }
}

#[test]
fn resize_modifiers_and_continuous_camera_compose_with_navigation_and_apply() {
    editor_harness(|mut h, capture| {
        h.update(|editor| {
            editor.document.fixture().project.input = crate::processing::InputSettings::Digital {};
        });
        h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.visit.source.ready.is_some()
        });
        stage(&mut h, "Photo");
        for modifiers in [
            egui::Modifiers::NONE,
            egui::Modifiers::ALT,
            egui::Modifiers::SHIFT,
            egui::Modifiers {
                alt: true,
                shift: true,
                ..Default::default()
            },
        ] {
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
                .click();
            h.step();
            h.try_run_realtime().unwrap();
            let fitted = h.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
            assert!(fitted.image.center().distance(fitted.canvas.center()) < 0.01);
            let accepted = h.read(|editor| editor.document.accepted().project.clone());
            h.hover_at(fitted.canvas.center());
            h.event(egui::Event::Zoom(1.02));
            h.step();
            let zoomed = h.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
            assert!(
                zoomed.scale > fitted.scale * 1.01,
                "zoom input must reach the crop viewport"
            );
            let pan_start = fitted.canvas.center();
            let pan_end = pan_start + egui::vec2(5., -4.);
            h.hover_at(pan_start);
            h.event(egui::Event::PointerButton {
                pos: pan_start,
                button: egui::PointerButton::Middle,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
            h.hover_at(pan_end);
            h.step();
            h.event(egui::Event::PointerButton {
                pos: pan_end,
                button: egui::PointerButton::Middle,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
            let before = h.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
            let offset = before.image.center() - before.canvas.center();
            assert!(
                offset.length() > 2.,
                "pan input must reach the crop viewport"
            );
            let start = before.image.max;
            assert!(
                before.canvas.contains(start),
                "the grabbed handle must be reachable"
            );
            let end = start - egui::vec2(45., 16.);
            h.event(egui::Event::ModifiersChanged(modifiers));
            h.hover_at(start);
            h.event(egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers,
            });
            h.step();
            h.hover_at(end);
            h.step();
            let draft = h.read(|editor| editor.document.crop_edit().unwrap().draft);
            assert_ne!(draft.size, before.composition.crop().size);
            // Geometry stages the next paint; hold the pointer while the live camera catches up.
            h.step();
            let after = h.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
            assert_eq!(after.scale, before.scale, "resizing must not zoom");
            if !modifiers.shift {
                let error = after.image.max - end;
                assert!(error.x.abs() <= before.scale * 0.26 + 0.01);
                assert!(error.y.abs() <= before.scale * 0.26 + 0.01);
            }
            assert!((after.image.center() - after.canvas.center() - offset).length() < 0.01);
            if modifiers.alt {
                for axis in 0..2 {
                    assert!(
                        (draft.center[axis] - before.composition.crop().center[axis]).abs() <= 0.51
                    );
                }
            }
            let size = after.composition.size().map(f64::from);
            let initial = before.composition.size().map(f64::from);
            let ratio_error = (size[0] - size[1] * initial[0] / initial[1]).abs();
            if modifiers.shift {
                assert!(ratio_error <= 1.5);
            } else {
                assert!(ratio_error > 2., "free-resize control must change aspect");
            }
            h.step();
            h.read(|editor| {
                assert_eq!(
                    editor.document.crop_edit().unwrap().draft,
                    draft,
                    "holding must not drift"
                );
                assert_eq!(editor.document.accepted().project, accepted);
            });
            h.event(egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers,
            });
            h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
            h.step();
            h.step();
            let released = h.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
            assert!(released.image.min.distance(after.image.min) < 0.01);
            assert!(released.image.max.distance(after.image.max) < 0.01);
            if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
                h.event(egui::Event::PointerGone);
                h.step();
                let png = h.render().unwrap();
                save_capture(
                    &png,
                    &format!(
                        "crop-resize-alt-{}-shift-{}",
                        modifiers.alt, modifiers.shift
                    ),
                );
            }
            if modifiers.alt && modifiers.shift {
                h.update(|editor| {
                    editor.document.crop_state().unwrap().borrow_mut().guides = false
                });
                assert_crop_patch_pixels(&mut h, &capture);
            }
            h.get_by_label("Apply").click();
            h.step();
            h.read(|editor| {
                assert_eq!(editor.photo_crop(), Some(draft));
                assert!(editor.document.crop_edit().is_none());
            });
        }
    });
}

fn painted_frame(h: &Harness<'_, Editor>, canvas: egui::Rect) -> [egui::Pos2; 4] {
    // The crop shade is a ring mesh: its first four vertices bound the unshaded frame.
    // Match its canvas clip and contour, not bracket colours or stroke widths.
    let rings: Vec<_> = h
        .output()
        .shapes
        .iter()
        .filter_map(|shape| {
            if shape.clip_rect == canvas
                && let egui::Shape::Mesh(mesh) = &shape.shape
                && mesh.vertices.len() == 8
                && mesh.indices.len() == 24
            {
                Some(std::array::from_fn(|i| mesh.vertices[i].pos))
            } else {
                None
            }
        })
        .collect();
    assert_eq!(
        rings.len(),
        1,
        "fixture must expose exactly one crop shade ring"
    );
    rings[0]
}

#[test]
fn moving_crop_keeps_the_painted_frame_fixed_on_motion_hold_and_release_passes() {
    for (density, turns, reflected) in [
        (1., crate::geometry::QuarterTurns::Zero, false),
        (2., crate::geometry::QuarterTurns::One, true),
    ] {
        editor_harness(|mut h, capture| {
            h.input_mut()
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(density);
            h.update(|editor| {
                editor.document.fixture().project.input =
                    crate::processing::InputSettings::Digital {};
            });
            h.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
            wait_for(&mut h, |editor| {
                !editor.interaction_blocked() && editor.document.visit.source.ready.is_some()
            });
            h.update(|editor| {
                editor.document.source = false;
                editor.photo_orientation_mut().turns = turns;
                editor.photo_orientation_mut().flip_horizontal = reflected;
            });
            stage(&mut h, "Photo");
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
                .click();
            h.step();
            h.try_run_realtime().unwrap();
            assert_eq!(h.ctx.pixels_per_point(), density);
            h.read(|editor| {
                assert!(
                    editor.cropping(),
                    "Crop must be active before gesture setup"
                )
            });
            let (accepted, normal, draft, source_point) = h.update(|editor| {
                let area = editor.document.visit.source.ready.as_ref().unwrap().area();
                let draft = Crop {
                    size: [area.width * 3 / 5, area.height * 3 / 5],
                    angle: 0.17,
                    ..Crop::from_region(area)
                }
                .constrained(area)
                .unwrap();
                editor.document.crop_state().unwrap().borrow_mut().draft = draft;
                editor.document.with_crop_viewport(Viewport::fit);
                (
                    editor.document.accepted().project.clone(),
                    editor.document.visit.viewport,
                    draft,
                    egui::pos2(draft.center[0] as f32, draft.center[1] as f32),
                )
            });
            h.step();
            let initial = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
            let frame = [
                initial.image.min,
                initial.image.right_top(),
                initial.image.max,
                initial.image.left_bottom(),
            ];
            let assert_frame = |h: &Harness<'_, Editor>| {
                for (actual, expected) in painted_frame(h, initial.canvas).into_iter().zip(frame) {
                    assert!(
                        actual.distance(expected) * density < 0.01,
                        "crop frame moved on a painted pass: {actual:?} vs {expected:?}"
                    );
                }
            };
            assert_frame(&h);
            let start = initial.image.center();
            h.event(egui::Event::PointerMoved(start));
            h.step();
            h.event(egui::Event::PointerButton {
                pos: start,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            });
            h.step();
            assert_frame(&h);
            let mut end = start;
            for delta in [
                egui::vec2(13.25, 9.5),
                egui::vec2(-17.5, -8.25),
                egui::vec2(7.75, -14.5),
            ] {
                end = start + delta;
                h.event(egui::Event::PointerMoved(end));
                h.step();
                assert_frame(&h); // Inspect the input pass, before any settling repaint.
                h.read(|editor| {
                    assert_ne!(
                        editor.document.crop_edit().unwrap().draft.center,
                        draft.center
                    )
                });
                for _ in 0..2 {
                    h.step();
                    assert_frame(&h);
                }
            }
            let moved = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
            assert!(
                moved
                    .screen_point(source_point)
                    .distance(initial.screen_point(source_point))
                    > 1.,
                "the source image must move beneath the stationary frame"
            );
            h.event(egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            });
            for _ in 0..3 {
                h.step();
                assert_frame(&h);
            }
            h.read(|editor| {
                assert_eq!(editor.document.accepted().project, accepted);
                assert_eq!(editor.document.visit.viewport, normal);
            });
            if density == 1. {
                h.update(|editor| {
                    editor.document.crop_state().unwrap().borrow_mut().guides = false
                });
                assert_crop_patch_pixels(&mut h, &capture);
            }
            h.get_by_label("Cancel").click();
            h.step();
            h.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        });
    }
}
