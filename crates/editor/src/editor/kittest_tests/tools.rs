use super::*;

pub(super) fn calibrated_harness<R>(test: impl FnOnce(Harness<'_, Editor>) -> R) -> R {
    calibrated_harness_with_thumbnails(false, test)
}

pub(super) fn calibrated_harness_with_thumbnails<R>(
    thumbnails: bool,
    test: impl FnOnce(Harness<'_, Editor>) -> R,
) -> R {
    editor_harness_with_thumbnails(thumbnails, |mut harness, _| {
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.visit.canvas.ready.is_some(),
                "{}",
                editor.status
            )
        });
        harness.update(|editor| {
            editor.set_dmin(Some(DVec3::splat(3000. / 4031.)));
            editor.set_gamma(0.75);
            editor.set_test_photo_settings(|photo| photo.exposure = 0.5);
            editor.set_test_photo_settings(|photo| {
                photo.wb = Balance {
                    warmth: 0.1,
                    tint: -0.05,
                }
            });
            editor.document.source = false;
        });
        harness.step();
        test(harness)
    })
}

fn drag_patch(harness: &mut Harness<'_, Editor>, point: egui::Pos2) {
    harness.get_by_label("Fit").click();
    harness.step();
    let layout = harness.read(|editor| editor.active_canvas().last_layout.unwrap().0);
    let center = layout.screen_point(point);
    let half_side = egui::Vec2::splat(16. * layout.scale);
    let patch = egui::Rect::from_center_size(center, half_side * 2.);
    assert!(layout.canvas.contains_rect(patch) && layout.image.contains_rect(patch));
    drag(harness, patch.min, patch.max);
    harness.read(|editor| assert!(editor.test_pick_region().is_some()));
}

fn capture_tool(harness: &mut Harness<'_, Editor>, name: &str, size: egui::Vec2) {
    for label in ["Apply", "Cancel"] {
        let rect = harness
            .get_by_role_and_label(egui::accesskit::Role::Button, label)
            .rect();
        assert!(rect.left() >= 0. && rect.right() <= size.x);
        assert!(rect.top() >= 0. && rect.bottom() <= size.y);
    }
    let timing = harness.read(|editor| {
        Arc::new(SelectionTiming::new(
            editor.document.visit.current_source,
            Instant::now(),
        ))
    });
    harness.update(|editor| {
        if let Some(mut state) = editor.document.flat_edit_mut() {
            state.view.paint_observer = Some(timing.clone());
        } else {
            editor.document.visit.canvas.selection_timing = Some(timing.clone());
        }
    });
    harness.step();
    let png = harness.render().unwrap();
    assert!(timing.ready_was_painted());
    if let Some(region) = harness.read(|editor| editor.test_pick_region()) {
        let (layout, ppp) = harness.read(|editor| editor.canvas_frame.layout.unwrap());
        assert!(layout.canvas.expand(0.1).contains_rect(layout.image));
        assert!(
            layout
                .canvas
                .expand(0.1)
                .contains_rect(layout.screen_coverage(region))
        );
        let image = harness
            .output()
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Callback(callback)
                    if callback.rect.contains(layout.image.center()) =>
                {
                    assert!(shape.clip_rect.expand(0.1).contains_rect(callback.rect));
                    Some(callback.rect)
                }
                _ => None,
            })
            .expect("fitted canvas image callback");
        // The physical view rounds the fitted edges to display cells.
        assert!(image.min.distance(layout.image.min) <= 2. / ppp);
        assert!(image.max.distance(layout.image.max) <= 2. / ppp);
    }
    save_capture(&png, name);
}

pub(super) fn crop_draft(harness: &mut Harness<'_, Editor>) -> Crop {
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
        .scroll_to_me();
    harness.try_run_realtime().unwrap();
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
        .click();
    harness.step();
    harness.read(|editor| assert!(editor.document.crop_edit().is_some()));
    harness.step();
    harness
        .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Angle")
        .scroll_to_me();
    harness.try_run_realtime().unwrap();
    harness
        .get_by_role_and_label(egui::accesskit::Role::SpinButton, "Angle")
        .click();
    harness.step();
    assert!(harness.ctx.text_edit_focused());
    harness.event(egui::Event::Text("2.3".into()));
    harness.event(egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
    let layout = harness.read(|editor| editor.document.crop_edit().unwrap().layout.unwrap());
    drag(
        harness,
        layout.image.left_top(),
        layout.image.left_top() + egui::vec2(30., 20.),
    );
    let draft = harness.read(|editor| editor.document.crop_edit().unwrap().draft);
    assert!((draft.angle.abs().to_degrees() - 2.3).abs() < 1e-6);
    harness.read(|editor| {
        assert_ne!(
            draft,
            Crop::from_region(editor.document.visit.canvas.ready.as_ref().unwrap().area())
        )
    });
    draft
}

#[test]
fn pickers_paint_the_normal_source_and_positive_in_straightened_frames() {
    for angle in [0., 0.1] {
        editor_harness(|mut h, capture| {
            h.enter(|e, cx| e.add_raws(vec![fixture("patches.dng")], cx));
            wait_for(&mut h, |e| {
                !e.interaction_blocked()
                    && e.document.visit.canvas.ready.is_some()
                    && e.document.visit.canvas.proxy_task.is_none()
            });
            h.update(|e| {
                e.set_dmin(Some(DVec3::splat(3000. / 4031.)));
                e.document.source = angle == 0.;
                // Cancel the documented +1 EV source-display baseline for the patch expectation.
                e.source_exposure = -1.;
                e.photo_orientation_mut().turn_clockwise();
                e.document
                    .project
                    .input
                    .scan_orientation_mut()
                    .unwrap()
                    .flip_horizontal = true;
                *e.photo_crop_mut() = Some(Crop {
                    center: [128., 96.],
                    size: [220, 140],
                    angle,
                });

                // A uniform placeholder cannot supply the authored native patch colours.
                let preview = e.renderer.as_ref().unwrap();
                let ready = e.document.visit.canvas.ready.as_ref().unwrap();
                let pixels = crate::scan::CameraPixels::from_cached(
                    [2, 2],
                    vec![[8192., 8192., 8192., 0.]; 4],
                    ready.developed.camera_to_ap1(),
                )
                .unwrap();
                let proxy = preview
                    .camera_proxy(&pixels, ready.key.development().layout.active_area)
                    .unwrap();
                e.document.visit.canvas.developed_proxy = Some(proxy);
            });
            let (tab, label, kind) = if angle == 0. {
                ("Conversion", "Pick Dmin (film base)", PickerCase::Dmin)
            } else {
                ("Photo", "Pick neutral for white balance", PickerCase::Wb)
            };
            stage(&mut h, tab);
            h.get_by_label(label).scroll_to_me();
            h.try_run_realtime().unwrap();
            h.get_by_label(label).click();
            h.step();
            wait_for(&mut h, |e| e.test_pick().is_some());
            h.read(|e| assert_eq!(e.test_pick(), Some(kind.display())));
            workflow::wait_settled(&mut h);
            h.event(egui::Event::PointerGone);
            h.step();
            h.render().unwrap();
            let (layout, target, matrix, pipeline) = h.read(|e| {
                let proxy = e.active_canvas().developed_proxy.as_ref().unwrap();
                assert!(proxy.size().into_iter().all(|edge| edge <= 2));
                assert!(Arc::ptr_eq(
                    e.canvas_frame.displayed.as_ref().unwrap().view(),
                    e.document.visit.working_view.displayed.as_ref().unwrap(),
                ));
                let matrix = e
                    .document
                    .visit
                    .canvas
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed
                    .camera_to_ap1();
                (
                    e.active_canvas().last_layout.unwrap().0,
                    e.document.target(),
                    matrix,
                    matches!(kind, PickerCase::Wb).then(|| {
                        e.adjustment_layer_snapshot(
                            e.document
                                .state
                                .project
                                .source(e.document.visit.current_source.unwrap())
                                .unwrap(),
                            e.photo_settings(),
                        )
                        .and_then(|layers| {
                            crate::adjustment_layers::AdjustmentLayerPipeline::new(
                                e.document.project.input.clone(),
                                e.document.project.input.film_baseline(),
                                layers,
                                matrix,
                            )
                        })
                        .unwrap()
                    }),
                )
            });
            let target_output = display_reference(&h, target);
            let pixels = capture.borrow();
            for (point, code) in [([96., 32.], 128.), ([160., 96.], 3200.)] {
                let position = layout.screen_point(egui::pos2(point[0], point[1]));
                assert!(
                    layout.image.shrink(4.).contains(position) && layout.canvas.contains(position)
                );
                let camera = DVec3::splat(code / 4031.);
                let working = match &pipeline {
                    Some(pipeline) => pipeline.apply(camera, point.map(|v| v as u32)).unwrap().rgb,
                    None => matrix * camera,
                };
                let linear = target.linear_to_srgb() * target_output(working);
                let actual = pixels.pixels[position.y.floor() as usize * pixels.size[0] as usize
                    + position.x.floor() as usize];
                for c in 0..3 {
                    let expected = if linear[c] <= 0.0031308 {
                        linear[c] * 12.92
                    } else {
                        1.055 * linear[c].powf(1. / 2.4) - 0.055
                    };
                    assert!(
                        (f64::from(actual[c]) - expected).abs() < 0.004,
                        "angle={angle}, point={point:?}: {actual:?} vs {expected}"
                    );
                }
            }
            drop(pixels);
            h.get_by_label("Cancel").click();
            h.step();
            h.read(|e| {
                assert!(
                    e.document.visit.working_view.displayed.is_some(),
                    "ending a picker keeps the normal image"
                )
            });
        });
    }
}

#[test]
fn viewer_tools_use_widget_drafts_cancel_and_apply_at_both_layouts() {
    for (layout, size, width) in [
        ("normal", egui::vec2(1100., 800.), 315.),
        ("narrow", egui::vec2(800., 600.), 270.),
    ] {
        calibrated_harness(|mut harness| {
            set_layout(&mut harness, size, width);
            harness.get_by_label("Scopes").click();
            harness.step();
            stage(&mut harness, "Photo");
            let before = harness.read(|editor| editor.document.state.project.clone());
            crop_draft(&mut harness);
            harness.read(|editor| assert_eq!(editor.document.state.project, before));
            capture_tool(&mut harness, &format!("crop-{layout}-offscreen"), size);
            harness.get_by_label("Cancel").click();
            harness.step();
            harness.read(|editor| assert!(editor.document.crop_edit().is_none()));
            harness.read(|editor| assert_eq!(editor.document.state.project, before));
            let draft = crop_draft(&mut harness);
            harness.get_by_label("Apply").click();
            harness.step();
            harness.read(|editor| assert!(editor.document.crop_edit().is_none()));
            harness.read(|editor| assert_eq!(editor.photo_crop(), Some(draft)));
            let mut expected = before;
            harness.read(|editor| {
                expected
                    .source_mut(editor.document.visit.current_source.unwrap())
                    .unwrap()
                    .crop = Some(draft)
            });
            harness.read(|editor| assert_eq!(editor.document.state.project, expected));

            harness.get_by_label("Scopes").click();
            harness.step();
            for (name, tab, label, kind) in [
                (
                    "dmin",
                    "Conversion",
                    "Pick Dmin (film base)",
                    PickerCase::Dmin,
                ),
                (
                    "wb",
                    "Photo",
                    "Pick neutral for white balance",
                    PickerCase::Wb,
                ),
            ] {
                stage(&mut harness, tab);
                if kind == PickerCase::Dmin {
                    harness.update(|editor| {
                        let area = editor.selected_area().unwrap();
                        editor.accept_crop(Crop::from_region(area)).unwrap();
                    });
                    if !harness.read(|editor| editor.document.source) {
                        harness.get_by_label("View source").click();
                        harness.step();
                    }
                } else if harness.read(|editor| editor.document.source) {
                    harness.get_by_label("View source").click();
                    harness.step();
                }
                let before = harness.read(|editor| editor.document.state.project.clone());
                harness.get_by_label(label).scroll_to_me();
                harness.try_run_realtime().unwrap();
                harness.get_by_label(label).click();
                harness.step();
                wait_for(&mut harness, |editor| editor.test_pick().is_some());
                harness.read(|editor| assert_eq!(editor.test_pick(), Some(kind.display())));
                assert!(harness.get_by_label("Apply").accesskit_node().is_disabled());
                harness.get_by_label("Apply").click();
                harness.step();
                harness.read(|editor| assert!(!editor.interaction_blocked()));
                harness.read(|editor| assert_eq!(editor.document.state.project, before));
                drag_patch(&mut harness, egui::pos2(160., 160.));
                capture_tool(&mut harness, &format!("{name}-{layout}-offscreen"), size);
                harness.get_by_label("Cancel").click();
                harness.step();
                harness.read(|editor| assert!(editor.test_pick().is_none()));
                harness.read(|editor| assert_eq!(editor.document.state.project, before));
                scroll_to_control(&mut harness, egui::accesskit::Role::Button, label);
                harness.get_by_label(label).click();
                harness.step();
                wait_for(&mut harness, |editor| editor.test_pick().is_some());
                drag_patch(
                    &mut harness,
                    if kind == PickerCase::Dmin {
                        egui::pos2(32., 32.)
                    } else {
                        egui::pos2(160., 160.)
                    },
                );
                harness.get_by_label("Apply").click();
                harness.step();
                harness.read(|editor| assert!(!editor.has_hosted_tool()));
                wait_interaction(&mut harness);
                harness.read(|editor| assert!(editor.test_pick().is_none(), "{}", editor.status));
                let mut expected = before;
                if kind == PickerCase::Dmin {
                    let measured = harness.read(|editor| editor.dmin().unwrap());
                    assert!(
                        (measured - DVec3::splat(3000. / 4031.)).abs().max_element() <= 2. / 65535.
                    );
                    expected.set_dmin(Some(measured.to_array()));
                } else {
                    harness.read(|editor| {
                        assert_ne!(
                            editor.photo_settings().wb,
                            Balance {
                                warmth: 0.1,
                                tint: -0.05
                            }
                        )
                    });
                    harness.read(|editor| {
                        let layers = expected
                            .source_mut(editor.document.visit.current_source.unwrap())
                            .unwrap()
                            .adjustment_layers
                            .as_mut()
                            .unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| {
                                layer.grade.wb = editor.photo_settings().wb
                            })
                            .unwrap()
                    });
                }
                harness.read(|editor| assert_eq!(editor.document.state.project, expected));
            }
            harness.read(|editor| assert!(editor.preference_store.is_none()));
        });
    }
}

#[test]
fn picker_drags_keep_press_origin_for_resize_move_and_new_selection() {
    for oriented in [false, true] {
        for (initial, start, end, expected) in [
            (
                Some(Rect {
                    x: 64,
                    y: 48,
                    width: 96,
                    height: 80,
                }),
                egui::pos2(64., 48.),
                egui::pos2(96., 80.),
                Rect {
                    x: 96,
                    y: 80,
                    width: 64,
                    height: 48,
                },
            ),
            (
                Some(Rect {
                    x: 64,
                    y: 48,
                    width: 96,
                    height: 80,
                }),
                egui::pos2(112., 88.),
                egui::pos2(144., 120.),
                Rect {
                    x: 96,
                    y: 80,
                    width: 96,
                    height: 80,
                },
            ),
            (
                None,
                egui::pos2(48., 48.),
                egui::pos2(176., 144.),
                Rect {
                    x: 48,
                    y: 48,
                    width: 128,
                    height: 96,
                },
            ),
        ] {
            calibrated_harness(|mut harness| {
                if oriented {
                    harness.update(|editor| {
                        editor
                            .document
                            .project
                            .input
                            .scan_orientation_mut()
                            .unwrap()
                            .turn_clockwise();
                        editor.photo_orientation_mut().flip_horizontal = true;
                    });
                    harness.step();
                }
                let before = harness.read(|editor| editor.document.state.project.clone());
                harness.get_by_label("Pick Dmin (film base)").scroll_to_me();
                harness.try_run_realtime().unwrap();
                harness.get_by_label("Pick Dmin (film base)").click();
                harness.step();
                wait_for(&mut harness, |editor| editor.test_pick().is_some());
                harness
                    .update(|editor| editor.set_test_pick_region(initial.map(Coverage::rectangle)));
                harness.step();
                let geometry = harness.read(|editor| editor.active_canvas().last_layout.unwrap().0);
                let start = geometry.screen_point(start);
                let end = geometry.screen_point(end);
                assert!(start.distance(end) > 8.);
                harness.hover_at(start);
                harness.event(egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                });
                harness.step();
                harness.read(|editor| {
                    assert_eq!(editor.test_pick_region(), initial.map(Coverage::rectangle));
                });
                // No intermediate motion: the first recognized drag is already far from the press.
                harness.hover_at(end);
                harness.step();
                harness.read(|editor| {
                    assert_eq!(
                        editor.test_pick_region().unwrap().exact_rectangle(
                            editor.document.visit.canvas.ready.as_ref().unwrap().area()
                        ),
                        Some(expected),
                        "oriented={oriented}, initial={initial:?}"
                    )
                });
                let selection = harness.read(|editor| editor.test_pick_region());
                harness.event(egui::Event::PointerButton {
                    pos: end,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                });
                harness.step();
                harness.read(|editor| {
                    assert_eq!(
                        editor.active_canvas().last_layout.unwrap().0.image,
                        geometry.image
                    )
                });
                harness.read(|editor| assert_eq!(editor.test_pick_region(), selection));
                harness.read(|editor| assert_eq!(editor.document.state.project, before));
                harness.get_by_label("Cancel").click();
                harness.step();
                harness.read(|editor| assert!(editor.test_pick().is_none()));
                harness.read(|editor| assert_eq!(editor.document.state.project, before));
            });
        }
    }
}

#[test]
fn flat_reference_support_fits_both_layouts_and_widgets_cancel_or_apply() {
    editor_harness(|mut harness, _| {
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("illuminated-patches.dng")], cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.visit.canvas.ready.is_some(),
                "{}",
                editor.status
            )
        });
        harness.get_by_label("Scopes").click();
        harness.step();
        let before = harness.read(|editor| editor.document.state.project.clone());
        let selected = harness.read(|editor| editor.document.visit.current_source);
        // The native file chooser is outside this test: supply its resulting path as fixture setup.
        harness.enter(|editor, cx| editor.begin_flat_edit(fixture("bare-light.dng"), None, cx));
        wait_for(&mut harness, |e| !e.interaction_blocked());
        for (layout, size, width) in [
            ("normal", egui::vec2(1100., 800.), 315.),
            ("narrow", egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut harness, size, width);
            harness.get_by_label("Fit").click();
            harness.step();
            harness.read(|editor| assert!(editor.current_tool().unwrap().is::<flat::FlatTool>()));
            harness.read(|editor| assert!(editor.document.flat_edit().is_some()));
            workflow::wait_settled(&mut harness);
            harness.read(|editor| assert!(editor.test_pick_region().is_some(), "proposed support"));
            harness.read(|editor| assert_eq!(editor.document.state.project, before));
            capture_tool(&mut harness, &format!("flat-{layout}-offscreen"), size);
        }
        harness.get_by_label("Cancel").click();
        harness.step();
        harness.read(|editor| assert!(editor.document.flat_edit().is_none()));
        harness.read(|editor| assert_eq!(editor.document.state.project, before));
        harness.read(|editor| assert_eq!(editor.document.visit.current_source, selected));
        harness.enter(|editor, cx| editor.begin_flat_edit(fixture("bare-light.dng"), None, cx));
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.get_by_label("Apply").click();
        harness.step();
        harness.read(|editor| assert!(editor.interaction_blocked()));
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| {
            assert!(
                editor.correction().prepared().is_some(),
                "{}",
                editor.status
            )
        });
        harness.read(|editor| assert!(editor.document.flat_edit().is_none()));
        harness.read(|editor| assert_eq!(editor.document.visit.current_source, selected));
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .state
                    .project
                    .source_ids()
                    .collect::<Vec<_>>(),
                before.source_ids().collect::<Vec<_>>()
            )
        });
        harness.read(|editor| assert_eq!(editor.document.state.project.dmin(), before.dmin()));
        harness.read(|editor| assert!(editor.preference_store.is_none()));
    });
}
