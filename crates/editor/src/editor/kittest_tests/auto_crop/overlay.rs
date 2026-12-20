use super::{margin::expected_crop, *};

pub(super) fn wait_context(h: &mut Harness<'_, Editor>) {
    wait_for(h, |e| {
        if e.document.spatial_preparing.is_some() || !e.document.auto_crop.reviewing() {
            return false;
        }
        assert!(e.auto_crop_context());
        assert!(
            e.document.visit.preview.working.error().is_none(),
            "{:?}",
            e.document.visit.preview.working.error()
        );
        let Some(ready) = &e.document.visit.source.ready else {
            return false;
        };
        !e.document.visit.preview.working.updating
            && e.document
                .visit
                .preview
                .working
                .displayed
                .as_ref()
                .is_some_and(|v| {
                    v.matches_camera(&ready.developed)
                        && v.frame().composition.crop() == Crop::from_region(ready.area())
                })
    });
    let timing = h.read(|editor| {
        Arc::new(SelectionTiming::new(
            editor.document.visit.current_source,
            Instant::now(),
        ))
    });
    h.update(|editor| editor.document.visit.selection_timing = Some(timing.clone()));
    h.step();
    h.render().unwrap();
    assert!(timing.ready_was_painted());
    h.read(|e| {
        let layout = e.canvas_frame.layout.unwrap().0;
        assert_eq!(
            layout.composition.crop(),
            Crop::from_region(e.document.visit.source.ready.as_ref().unwrap().area())
        );
        let scope_binding = e.scope_request().unwrap();
        let view = scope_binding.view().clone();
        let frame = scope_binding.frame();
        assert!(Arc::ptr_eq(
            &view,
            e.document.visit.preview.working.displayed.as_ref().unwrap()
        ));
        assert_eq!(frame.composition, layout.composition);
    });
}

fn pointer(h: &mut Harness<'_, Editor>, at: egui::Pos2, pressed: bool) {
    h.hover_at(at);
    h.event(egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
}

#[test]
fn representative_batch_preview_reuses_the_image_browses_freely_and_commits_only_on_apply() {
    for (name, size, width) in [
        ("normal", egui::vec2(1100., 800.), 315.),
        ("narrow", egui::vec2(800., 600.), 270.),
    ] {
        setup(|mut h, directory| {
            set_layout(&mut h, size, width);
            stage(&mut h, "Photo");
            workflow::wait_settled(&mut h);
            let ids = h.read(|editor| {
                editor
                    .document
                    .accepted()
                    .project
                    .source_ids()
                    .collect::<Vec<_>>()
            });
            let before = h.read(|editor| editor.document.accepted().project.clone());
            h.enter(|editor, cx| {
                crate::editor::auto_crop::start_review(editor, vec![ids[0], ids[2]], cx);
            });
            h.step();
            h.read(|editor| {
                assert_eq!(
                    editor.document.visit.current_source,
                    Some(ids[0]),
                    "no mandatory browsing or per-photo review"
                )
            });
            wait_context(&mut h);
            workflow::wait_settled(&mut h);
            assert_lifecycle(&h, size);
            let layout = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
            let outline = h.read(|editor| editor.auto_crop_outline(layout).unwrap());
            assert!(outline.iter().all(|p| layout.image.contains(*p)));
            assert!(egui::Rect::from_points(&outline).width() < layout.image.width());
            let viewport = h.read(|editor| editor.document.visit.viewport);
            let image = h.read(|editor| {
                editor
                    .document
                    .visit
                    .preview
                    .working
                    .displayed
                    .clone()
                    .unwrap()
            });
            let demand = h.read(|editor| editor.document.visit.preview.revision());
            workflow::enter_numeric(&mut h, "Margin", "1.25");
            wait_context(&mut h);
            h.read(|editor| assert_ne!(editor.auto_crop_outline(layout).unwrap(), outline));
            let q = h.read(|editor| editor.auto_crop_outline(layout).unwrap());
            let start = q[0];
            let end = start
                + ((q[1] - q[0]).normalized() + (q[3] - q[0]).normalized()) * layout.scale * 6.;
            pointer(&mut h, start, true);
            h.hover_at(end);
            h.step();
            h.read(|editor| assert!(editor.auto_crop_margin > 1.25));
            pointer(&mut h, end, false);
            wait_context(&mut h);
            h.read(|editor| assert_eq!(editor.document.accepted().project, before));
            h.read(|editor| assert!(!editor.document.dirty()));
            h.read(|editor| assert_eq!(editor.photo_crop(), None));
            h.read(|editor| assert_eq!(editor.document.visit.viewport, viewport));
            h.read(|editor| assert_eq!(editor.canvas_frame.layout.unwrap().0.image, layout.image));
            h.read(|editor| {
                assert!(editor.document.visit.preview.revision() == demand);
            });
            h.read(|editor| {
                assert!(Arc::ptr_eq(
                    image.texture(),
                    editor
                        .document
                        .visit
                        .preview
                        .working
                        .displayed
                        .as_ref()
                        .unwrap()
                        .texture()
                ))
            });
            save_capture(
                &h.render().unwrap(),
                &format!("auto-crop-batch-{name}-offscreen"),
            );
            let (saved, persisted) = h.read(|editor| {
                (
                    editor.document.accepted().path.clone().unwrap(),
                    crate::editor::tests::project_for_save(&editor.document.capture()),
                )
            });
            save_existing_project(&mut h);
            h.read(|editor| assert!(editor.document.auto_crop.reviewing()));
            let accepted = crate::project::Project::load(&saved).unwrap();
            assert_eq!(accepted, persisted);

            let output = directory.path().join("draft.tiff");
            native_file_action(&mut h, crate::platform::menu::Action::Export);
            let captured = h.update(|editor| {
                let mut form = editor.document.export.form.take().unwrap();
                form.draft.folder = directory.path().to_owned();
                let captured = editor.capture_export(&form.draft).unwrap();
                editor.document.export.form = Some(form);
                captured
            });
            for photo in &captured.photos {
                let recipe = photo.test_recipe().unwrap();
                assert_eq!(
                    recipe.composition.crop(),
                    before
                        .source(photo.id)
                        .unwrap()
                        .crop
                        .unwrap_or_else(|| Crop::from_region(recipe.composition.area())),
                    "Export captures accepted framing, not the batch preview"
                );
            }
            h.key_press(egui::Key::Escape);
            h.step();
            h.read(|editor| {
                assert!(editor.document.export.form.is_none());
                assert!(editor.document.auto_crop.reviewing());
                assert!(!output.exists() && editor.document.export.operation.is_none());
            });
            for (index, key) in [
                (2, None),
                (1, None),
                (2, Some(egui::Key::ArrowRight)),
                (1, Some(egui::Key::ArrowLeft)),
            ] {
                if let Some(key) = key {
                    h.key_press(key);
                } else {
                    h.get_by_label(&format!("crop-{index}.dng")).click();
                }
                h.step();
                wait_for(&mut h, |e| {
                    !e.interaction_blocked() && e.document.visit.source.ready.is_some()
                });
                wait_context(&mut h);
                h.read(|editor| assert_eq!(editor.document.visit.current_source, Some(ids[index])));
                h.read(|editor| assert_eq!(editor.document.accepted().project, before));
                h.read(|editor| {
                    assert_eq!(
                        editor
                            .auto_crop_outline(editor.canvas_frame.layout.unwrap().0)
                            .is_some(),
                        index == 2
                    )
                });
            }
            assert!(
                h.query_by_label("Tool warning").is_none(),
                "outside the captured set is not a metadata failure"
            );
            let request = h.read(|editor| editor.visit_lifetime());
            workflow::enter_numeric(&mut h, "Margin", "2");
            assert!(request.upgrade().is_some());
            h.read(|editor| assert!(editor.auto_crop_preview(ids[1]).is_none()));
            h.read(|editor| assert_eq!(editor.document.accepted().project, before));
            let mut expected = before;
            for id in [ids[0], ids[2]] {
                let crop = expected_crop(&h, id, 2.);
                h.read(|editor| assert_eq!(editor.auto_crop_preview(id), Some(Some(crop))));
                expected.source_mut(id).unwrap().crop = Some(crop);
            }
            click_action(&mut h, "Apply");
            h.read(|editor| assert_eq!(editor.document.accepted().project, expected));
            h.read(|editor| assert_eq!(editor.document.visit.current_source, Some(ids[1])));
            h.read(|editor| assert_eq!(editor.photo_crop(), None));
            let full = h.read(|editor| {
                Crop::from_region(editor.document.visit.source.ready.as_ref().unwrap().area())
            });
            wait_crop(&mut h, full);
            let persisted =
                h.read(|editor| crate::editor::tests::project_for_save(&editor.document.capture()));
            save_existing_project(&mut h);
            let accepted = crate::project::Project::load(&saved).unwrap();
            assert_eq!(accepted, persisted);

            h.get_by_label("crop-0.dng").click();
            h.step();
            wait_for(&mut h, |e| {
                !e.interaction_blocked() && e.document.visit.source.ready.is_some()
            });
            let crop = expected.source(ids[0]).unwrap().crop.unwrap();
            wait_crop(&mut h, crop);
            let composition = h.read(|editor| {
                Composition::with_crop(
                    editor.document.visit.source.ready.as_ref().unwrap().area(),
                    editor.document.accepted().project.input.scan_orientation(),
                    editor.photo_orientation(),
                    Some(crop),
                )
                .unwrap()
            });
            h.enter(|editor, cx| {
                editor.export(
                    output.clone(),
                    OutputFormat::Tiff(OutputTarget::Srgb),
                    Overwrite::Refuse,
                    cx,
                )
            });
            h.step();
            wait_for(&mut h, |e| !e.interaction_blocked());
            h.read(|editor| assert!(editor.dialogs.message().is_none(), "{}", editor.status));
            let mut decoder =
                tiff::decoder::Decoder::new(std::fs::File::open(output).unwrap()).unwrap();
            let [w, height] = composition.size();
            assert_eq!(decoder.dimensions().unwrap(), (w, height));
            h.read(|editor| assert_eq!(editor.document.accepted().project, expected));
        });
    }
}

#[test]
fn repainting_an_open_crop_review_does_not_revalidate_the_whole_roll() {
    setup(|mut h, _| {
        stage(&mut h, "Conversion");
        click_action(&mut h, "Auto-crop roll");
        wait_context(&mut h);
        let validations = |editor: &Editor| {
            editor
                .document
                .auto_crop
                .snapshot()
                .unwrap()
                .validation_count()
        };
        for browse in [false, true] {
            if browse {
                h.enter(|editor, cx| editor.select_roll_photo(1, egui::Modifiers::NONE, cx));
                wait_context(&mut h);
            }
            let ready = h.read(validations);
            assert!(ready > 0);
            for _ in 0..4 {
                h.ctx.request_repaint();
                h.step();
                h.read(|editor| {
                    assert!(editor.document.auto_crop.reviewing());
                    assert_eq!(
                        validations(editor),
                        ready,
                        "passive paints should not rematch the roll"
                    );
                });
            }
        }
    });
}

#[test]
fn scan_geometry_wand_applies_an_undoable_photo_turn_only_after_dmin() {
    setup(|mut h, _| {
        use egui::accesskit::Role;
        let orient = "Auto-orient roll";
        let crop = "Auto-crop roll";

        h.update(|editor| {
            editor.set_dmin(None);
            editor.document.source = true;
        });
        stage(&mut h, "Conversion");
        scroll_to_control(&mut h, Role::Button, crop);
        h.read(|editor| assert!(editor.calibration().is_none()));
        assert!(
            h.get_by_role_and_label(Role::Button, orient)
                .accesskit_node()
                .is_disabled()
        );
        assert!(
            !h.get_by_role_and_label(Role::Button, crop)
                .accesskit_node()
                .is_disabled()
        );

        picking::open(&mut h, PickerCase::Dmin);
        // Stay inside the authored film-base swatch, away from its ramps.
        draw_region(&mut h, [24, 24, 16, 16].into());
        click_action(&mut h, "Apply");
        wait_interaction(&mut h);
        h.read(|editor| {
            assert!(editor.calibration().is_some());
            assert!(editor.document.analysis_operation().is_none());
        });
        scroll_to_control(&mut h, Role::Button, orient);

        let (before, shown, proposed, expected_composition, expected, reply) = h.update(|editor| {
            let shown = editor.document.visit.current_source.unwrap();
            let mut proposed = editor.photo_orientation();
            proposed.turn_clockwise();
            let reply = editor.program_photo_turns();
            let before = editor.document.accepted().project.clone();
            let area = editor.document.visit.source.ready.as_ref().unwrap().area();
            let composition =
                Composition::new(area, before.input.scan_orientation(), proposed).unwrap();
            assert_ne!(editor.normal_canvas_composition(area).unwrap(), composition);
            let mut expected = before.clone();
            expected.source_mut(shown).unwrap().orientation = Some(proposed);
            (before, shown, proposed, composition, expected, reply)
        });
        click_action(&mut h, orient);
        wait_for(&mut h, |editor| {
            editor
                .activities
                .any(|view| view.cancel_label() == Some("Cancel Auto Orient"))
        });
        h.step();
        h.get_by_role_and_label(Role::ProgressIndicator, "Orienting roll…");
        let cancel = h.get_by_role_and_label(Role::Button, "Cancel Auto Orient");
        assert!(!cancel.accesskit_node().is_disabled());
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(!editor.interaction_blocked());
        });
        reply.send(Ok([(shown, proposed)].into())).unwrap();
        wait_for(&mut h, |editor| {
            editor.document.auto_orient.is_none()
                && !editor.document.visit.preview.working.updating
                && editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .is_some_and(|painted| {
                        painted.view().frame().composition == expected_composition
                    })
        });
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project, expected);
            assert_eq!(editor.document.visit.current_source, Some(shown));
            assert!(!editor.has_hosted_tool());
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                Some("Auto Orient")
            );
        });
        if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
            save_capture(&h.render().unwrap(), "auto-orient-scan-geometry");
        }
        h.enter(|editor, cx| editor.restore_history(crate::editor::history::Direction::Undo, cx));
        h.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn numeric_popup_disabled_and_hidden_artwork_input_cannot_accidentally_accept_or_edit_a_draft() {
    setup(|mut h, _directory| {
        stage(&mut h, "Conversion");
        click_action(&mut h, "Auto-crop roll");
        wait_context(&mut h);
        let before = h.read(|editor| editor.document.accepted().project.clone());
        let source = h.read(|editor| editor.document.visit.current_source.unwrap());
        let initial = h.read(|editor| editor.auto_crop_preview(source));
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Margin")
            .click();
        h.step();
        h.event(egui::Event::Text("4".into()));
        h.step();
        h.key_press(egui::Key::Escape);
        h.step();
        h.step();
        h.read(|editor| assert!(editor.document.auto_crop.reviewing()));
        h.read(|editor| assert_eq!(editor.auto_crop_margin, 0.5));
        h.read(|editor| assert_eq!(editor.auto_crop_preview(source), initial));
        h.get_by_label("Viewer help").click();
        h.step();
        assert!(egui::Popup::is_any_open(&h.ctx));
        h.key_press(egui::Key::Escape);
        h.step();
        h.step();
        assert!(!egui::Popup::is_any_open(&h.ctx));
        h.read(|editor| assert!(editor.document.auto_crop.reviewing()));
        let layout = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
        let q = h.read(|editor| editor.auto_crop_outline(layout).unwrap());
        let end = q[0] + (q[2] - q[0]) * 0.1;
        for checkbox in [false, true] {
            if checkbox {
                h.get_by_label("Show crop outline").click();
                h.step();
            } else {
                h.event(egui::Event::Key {
                    key: egui::Key::H,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
                h.step();
            }
            drag(&mut h, q[0], end);
            h.read(|editor| assert!(editor.auto_crop_context()));
            h.read(|editor| assert_eq!(editor.auto_crop_margin, 0.5));
            h.read(|editor| assert_eq!(editor.auto_crop_preview(source), initial));
            if checkbox {
                h.get_by_label("Show crop outline").click();
                h.step();
            } else {
                h.event(egui::Event::Key {
                    key: egui::Key::H,
                    physical_key: None,
                    pressed: false,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
                h.step();
            }
        }
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Margin")
            .click();
        h.step();
        h.event(egui::Event::Text("3.5".into()));
        h.step();
        h.update(|editor| editor.set_test_busy(true));
        h.step();
        h.step();
        h.update(|editor| editor.set_test_busy(false));
        h.step();
        h.step();
        h.read(|editor| assert_eq!(editor.auto_crop_margin, 0.5));
        h.read(|editor| assert_eq!(editor.auto_crop_preview(source), initial));
        h.read(|editor| assert_eq!(editor.document.accepted().project, before));
        let active_photo = h.read(|editor| {
            let id = editor.document.visit.current_source.unwrap();
            editor
                .document
                .accepted()
                .source_path(id)
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        });
        h.get_by_label(&active_photo).click();
        h.step();
        h.key_press(egui::Key::Delete);
        h.step();
        h.read(|editor| assert!(editor.dialogs.is_open()));
        h.key_press(egui::Key::Escape);
        h.step();
        h.step();
        h.read(|editor| {
            assert!(!editor.dialogs.is_open());
            assert!(editor.document.auto_crop.reviewing());
        });
        h.key_press(egui::Key::Escape);
        h.step();
        h.step();
        h.read(|editor| assert!(!editor.document.auto_crop.reviewing()));
        h.read(|editor| assert_eq!(editor.document.accepted().project, before));
        h.read(|editor| assert!(!editor.document.dirty()));
    });
}
