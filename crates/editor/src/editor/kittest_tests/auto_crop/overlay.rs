use super::{margin::expected_crop, *};

pub(super) fn wait_context(h: &mut Harness<'_, Editor>) {
    wait_for(h, |e| {
        if e.document.spatial_preparing.is_some() {
            return false;
        }
        assert!(e.auto_crop_context());
        assert!(
            e.document.visit.working_view.error.is_none(),
            "{:?}",
            e.document.visit.working_view.error
        );
        let Some(ready) = &e.document.visit.canvas.ready else {
            return false;
        };
        !e.document.visit.working_view.updating
            && e.document
                .visit
                .working_view
                .displayed
                .as_ref()
                .is_some_and(|v| {
                    v.matches_camera(&ready.developed)
                        && v.frame().composition.crop() == Crop::from_region(ready.area)
                })
    });
    let timing = h.read(|editor| {
        Arc::new(SelectionTiming::new(
            editor.document.visit.current_source,
            Instant::now(),
        ))
    });
    h.update(|editor| editor.document.visit.canvas.selection_timing = Some(timing.clone()));
    h.step();
    h.render().unwrap();
    assert!(timing.ready_was_painted());
    h.read(|e| {
        let layout = e.active_canvas().last_layout.unwrap().0;
        assert_eq!(
            layout.composition.crop(),
            Crop::from_region(e.document.visit.canvas.ready.as_ref().unwrap().area)
        );
        let scope_binding = e.scope_request().unwrap();
        let view = scope_binding.view().clone();
        let frame = scope_binding.frame();
        assert!(Arc::ptr_eq(
            &view,
            e.document.visit.working_view.displayed.as_ref().unwrap()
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
                    .state
                    .project
                    .source_ids()
                    .collect::<Vec<_>>()
            });
            let before = h.read(|editor| editor.document.state.project.clone());
            h.enter(|editor, cx| {
                crate::editor::auto_crop::start_review(editor, vec![ids[0], ids[2]], "Subset", cx);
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
            let layout = h.read(|editor| editor.active_canvas().last_layout.unwrap().0);
            let outline = h.read(|editor| editor.auto_crop_outline(layout).unwrap());
            assert!(outline.iter().all(|p| layout.image.contains(*p)));
            assert!(egui::Rect::from_points(&outline).width() < layout.image.width());
            let viewport = h.read(|editor| editor.document.visit.canvas.viewport);
            let image = h.read(|editor| {
                editor
                    .document
                    .visit
                    .working_view
                    .displayed
                    .clone()
                    .unwrap()
            });
            let revision = h.read(|editor| editor.document.visit.canvas.original.continuation());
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
            h.read(|editor| assert_eq!(editor.document.state.project, before));
            h.read(|editor| assert!(!editor.document.dirty()));
            h.read(|editor| assert_eq!(editor.photo_crop(), None));
            h.read(|editor| assert_eq!(editor.document.visit.canvas.viewport, viewport));
            h.read(|editor| {
                assert_eq!(
                    editor.active_canvas().last_layout.unwrap().0.image,
                    layout.image
                )
            });
            h.read(|editor| {
                assert_eq!(
                    editor.document.visit.canvas.original.continuation(),
                    revision
                )
            });
            h.read(|editor| {
                assert!(Arc::ptr_eq(
                    image.texture(),
                    editor
                        .document
                        .visit
                        .working_view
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
                    editor.document.path.clone().unwrap(),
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
                let recipe = photo.recipe.test_recipe().unwrap();
                assert_eq!(
                    recipe.composition.crop(),
                    before
                        .source(photo.recipe.source_id())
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
                    !e.interaction_blocked() && e.document.visit.canvas.ready.is_some()
                });
                wait_context(&mut h);
                h.read(|editor| assert_eq!(editor.document.visit.current_source, Some(ids[index])));
                h.read(|editor| assert_eq!(editor.document.state.project, before));
                h.read(|editor| {
                    assert_eq!(
                        editor
                            .auto_crop_outline(editor.active_canvas().last_layout.unwrap().0)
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
            h.read(|editor| assert_eq!(editor.document.state.project, before));
            let mut expected = before;
            for id in [ids[0], ids[2]] {
                let crop = expected_crop(&h, id, 2.);
                h.read(|editor| assert_eq!(editor.auto_crop_preview(id), Some(Some(crop))));
                expected.source_mut(id).unwrap().crop = Some(crop);
            }
            click_action(&mut h, "Apply");
            h.read(|editor| assert_eq!(editor.document.state.project, expected));
            h.read(|editor| assert_eq!(editor.document.visit.current_source, Some(ids[1])));
            h.read(|editor| assert_eq!(editor.photo_crop(), None));
            let full = h.read(|editor| {
                Crop::from_region(editor.document.visit.canvas.ready.as_ref().unwrap().area)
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
                !e.interaction_blocked() && e.document.visit.canvas.ready.is_some()
            });
            let crop = expected.source(ids[0]).unwrap().crop.unwrap();
            wait_crop(&mut h, crop);
            let composition = h.read(|editor| {
                Composition::with_crop(
                    editor.document.visit.canvas.ready.as_ref().unwrap().area,
                    editor.document.project.input.scan_orientation(),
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
            h.read(|editor| assert_eq!(editor.document.state.project, expected));
        });
    }
}

#[test]
fn numeric_popup_disabled_and_hidden_artwork_input_cannot_accidentally_accept_or_edit_a_draft() {
    setup(|mut h, _directory| {
        stage(&mut h, "Conversion");
        click_action(&mut h, "Auto-crop roll");
        wait_context(&mut h);
        let before = h.read(|editor| editor.document.state.project.clone());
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
        let layout = h.read(|editor| editor.active_canvas().last_layout.unwrap().0);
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
        h.read(|editor| assert_eq!(editor.document.state.project, before));
        let active_photo = h.read(|editor| {
            let id = editor.document.visit.current_source.unwrap();
            editor
                .document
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
        h.read(|editor| assert_eq!(editor.document.state.project, before));
        h.read(|editor| assert!(!editor.document.dirty()));
    });
}
