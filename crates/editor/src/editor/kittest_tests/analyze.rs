use super::*;

mod ownership;

pub(super) fn click_analyze(harness: &mut Harness<'_, Editor>) {
    let role = egui::accesskit::Role::Button;
    scroll_to_control(harness, role, "Analyze roll…");
    harness.get_by_role_and_label(role, "Analyze roll…").click();
    harness.step();
}

#[test]
fn analyze_launcher_folds_with_manual_calibration() {
    tools::calibrated_harness(|mut h| {
        let role = egui::accesskit::Role::Button;
        stage(&mut h, "Conversion");
        for (name, size, width) in [
            ("normal", egui::vec2(1100., 800.), 315.),
            ("narrow", egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut h, size, width);
            scroll_to_control(&mut h, role, "Analyze roll…");
            let calibration = h.get_by_role_and_label(role, "Calibration").rect();
            let launch = h.get_by_role_and_label(role, "Analyze roll…").rect();
            let dmin = h
                .get_by_role_and_label(role, "Pick Dmin (film base)")
                .rect();
            assert!(calibration.bottom() <= launch.top() && launch.bottom() <= dmin.top());
            assert!(launch.left() > calibration.left());
            let slider = egui::accesskit::Role::Slider;
            let gamma = h.get_by_role_and_label(slider, "Gamma").rect();
            let geometry = h.get_by_role_and_label(role, "Scan geometry").rect();
            for name in ["Warmth", "Tint"] {
                let axis = h
                    .query_all_by_role_and_label(slider, name)
                    .map(|node| node.rect())
                    .find(|rect| rect.top() >= gamma.bottom() && rect.bottom() <= geometry.top())
                    .expect("gamma balance axis inside Calibration");
                assert!((axis.left() - gamma.left()).abs() < 0.5);
            }
            save_capture(
                &h.render().unwrap(),
                &format!("conversion-calibration-{name}"),
            );
        }

        scroll_to_control(&mut h, role, "Calibration");
        h.get_by_role_and_label(role, "Calibration").click();
        h.step();
        for label in ["Analyze roll…", "Pick Dmin (film base)"] {
            assert!(h.query_by_role_and_label(role, label).is_none(), "{label}");
        }
        assert!(h.query_by_role_and_label(role, "Scan geometry").is_some());

        h.get_by_role_and_label(role, "Calibration").click();
        scroll_to_control(&mut h, role, "Analyze roll…");
    });
}

fn show_confirmation(harness: &mut Harness<'_, Editor>) {
    click_analyze(harness);
    harness.step();
    wait_for(harness, |editor| {
        editor.document.analysis_review().is_some() || !editor.interaction_blocked()
    });
    harness.read(|editor| {
        assert!(
            editor.document.analysis_review().is_some(),
            "{}",
            editor.status
        )
    });
    harness.read(|editor| assert!(!editor.analysis_fitting()));
    harness.read(|editor| assert!(!editor.interaction_blocked()));
    wait_for(harness, |editor| {
        editor.document.visit.canvas.ready.is_some()
            && editor.document.visit.canvas.original.wanted.is_some()
            && editor
                .scope_request()
                .is_some_and(|input| input.view().is_inspection())
    });
    harness.read(|editor| {
        let source = editor.source_parameters(editor.source_exposure).unwrap();
        let signature = editor
            .document
            .visit
            .canvas
            .original
            .wanted
            .as_ref()
            .expect("review uses original-source tool presentation");
        let correction = editor.correction();
        let expected = crate::rendering::preview::PhotographRequest::inspection(source)
            .unwrap()
            .with_inspection_correction(
                correction.prepared().map(|ready| ready.gpu.field().clone()),
            );
        assert!(
            signature.capture == expected,
            "sampling review uses source inspection with the applied correction"
        );
        assert_eq!(
            signature.composition,
            Composition::new(
                editor.document.visit.canvas.ready.as_ref().unwrap().area,
                editor.document.project.input.scan_orientation(),
                editor.photo_orientation(),
            )
            .unwrap(),
            "sampling review uses the photo's orientation but not its crop"
        );
        let scope_binding = editor.scope_request().unwrap();
        let view = scope_binding.view().clone();
        assert!(view.capture().is_inspection());
        assert!(Arc::ptr_eq(
            &view,
            editor.canvas_frame.displayed.as_ref().unwrap().view()
        ));
    });
    if harness.read(|editor| editor.analysis_replaces_photos()) {
        let warning = harness.get_by_label("Tool warning");
        let description = warning.accesskit_node().description().unwrap();
        assert!(description.contains("replaces your Photo edits"));
        assert!(description.contains("removes local layers and masks"));
    }
}

fn confirm(harness: &mut Harness<'_, Editor>) {
    let mut buttons = harness
        .get_all_by_role_and_label(egui::accesskit::Role::Button, "Analyze roll")
        .filter(|node| !node.accesskit_node().is_disabled());
    let button = buttons.next().expect("enabled reviewed Analyze action");
    assert!(buttons.next().is_none());
    button.click();
    drop(buttons);
    harness.step();
    harness.read(|editor| assert!(editor.document.analysis_review().is_some()));
    harness.read(|editor| assert!(editor.analysis_fitting()));
    harness.read(|editor| assert!(editor.interaction_blocked()));
}

fn visit_review_photo(harness: &mut Harness<'_, Editor>, id: SourceId) {
    let label = harness.read(|editor| {
        editor
            .document
            .project
            .source(id)
            .unwrap()
            .path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned()
    });
    harness.get_by_label(&label).click();
    harness.step();
    wait_for(harness, |editor| {
        !editor.interaction_blocked() && editor.document.visit.canvas.ready.is_some()
    });
    harness.read(|editor| assert_eq!(editor.document.visit.current_source, Some(id)));
}

fn draw_picture(harness: &mut Harness<'_, Editor>, area: Rect) {
    harness.read(|editor| assert!(editor.document.analysis_review().is_some()));
    harness.get_by_label("Fit").click();
    harness.step();
    let geometry = harness.read(|editor| editor.active_canvas().last_layout.unwrap().0);
    let target = geometry.screen_region(area);
    let (start, end) = (target.min, target.max);
    let region = harness.read(|editor| editor.test_pick_region());
    if let Some(region) = region {
        let bounds = geometry.screen_coverage(region);
        if bounds.min.distance(start) > 0.01 {
            drag(harness, bounds.min, start);
        }
        let region = harness.read(|editor| editor.test_pick_region().unwrap());
        drag(harness, geometry.screen_coverage(region).max, end);
    } else {
        drag(harness, start, end);
    }
    harness.read(|editor| {
        assert_eq!(
            editor
                .test_pick_region()
                .unwrap()
                .exact_rectangle(editor.document.visit.canvas.ready.as_ref().unwrap().area),
            Some(area)
        )
    });
}

fn settled_targets(harness: &mut Harness<'_, Editor>, case: &str) {
    let mut project = harness.read(|editor| editor.document.state.project.clone());
    stage(harness, "Rendering");
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        select_target(harness, target);
        project.rendering.display_target = target;
        super::workflow::wait_settled(harness);
        harness.read(|editor| {
            let view = editor
                .document
                .visit
                .working_view
                .displayed
                .as_ref()
                .unwrap();
            assert_eq!(
                [
                    view.texture().linear.width(),
                    view.texture().linear.height()
                ],
                view.frame().output
            );
            assert!(view.frame().output.into_iter().all(|size| size > 0));
            assert!(!editor.document.source);
        });
        let timing = harness.read(|editor| {
            Arc::new(SelectionTiming::new(
                editor.document.visit.current_source,
                Instant::now(),
            ))
        });
        harness
            .update(|editor| editor.document.visit.canvas.selection_timing = Some(timing.clone()));
        harness.step();
        let png = harness.render().unwrap();
        assert!(timing.ready_was_painted());
        save_capture(
            &png,
            &format!(
                "analyze-{case}-{}-offscreen",
                if target == OutputTarget::Srgb {
                    "srgb"
                } else {
                    "p3"
                }
            ),
        );
        harness.read(|editor| assert_eq!(editor.document.state.project, project));
    }
    stage(harness, "Conversion");
}

fn exercise_analyze(
    harness: &mut Harness<'_, Editor>,
    picture: Rect,
    case: &str,
    rebate: crate::editor::analysis::testing::AuthoredRebate,
) {
    harness.update(|editor| {
        editor.set_gamma(0.7);
        editor
            .document
            .project
            .input
            .film_baseline_mut()
            .unwrap()
            .exposure = -0.75;
        let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
            ..
        } = &mut editor.document.project.input
        else {
            panic!("Analyze fixture must use Negative");
        };
        dmin.get_or_insert(DVec3::new(0.2, 0.15, 0.1));
        editor.document.source = false;
        editor
            .document
            .project
            .input
            .scan_orientation_mut()
            .unwrap()
            .turn_clockwise();
        editor.photo_orientation_mut().flip_horizontal = true;
        *editor.photo_crop_mut() = Some(
            Crop::from_region(picture)
                .straightened(
                    editor.document.visit.canvas.ready.as_ref().unwrap().area,
                    0.05,
                )
                .unwrap(),
        );
        editor.set_test_photo_settings(|photo| photo.exposure = 0.5);
        editor.set_test_photo_settings(|photo| {
            photo.wb = Balance {
                warmth: 0.1,
                tint: -0.05,
            }
        });
        editor.set_test_photo_settings(|photo| photo.contrast = 1.2);
        let ids = adjustment_layers::install_layers(editor);
        let mut layers = editor
            .document
            .project
            .source(editor.document.visit.current_source.unwrap())
            .unwrap()
            .adjustment_layers
            .clone()
            .unwrap();
        layers
            .edit(layers.records()[0].id, |layer| layer.photo.exposure = 0.25)
            .unwrap();
        layers
            .edit(layers.records()[1].id, |layer| layer.enabled = false)
            .unwrap();
        for id in editor
            .document
            .state
            .project
            .source_ids()
            .collect::<Vec<_>>()
        {
            editor
                .document
                .project
                .source_mut(id)
                .unwrap()
                .adjustment_layers = Some(layers.clone());
            editor.document.seed_fixture_ids(id);
        }
        editor.select_adjustment_layer(super::super::adjustment_layers::Target::Layer(ids[0]));

        serde_json::to_value(&editor.document.project).unwrap();
    });
    harness.step();
    let before = harness.read(|editor| editor.document.state.project.clone());
    let correction = harness.read(|editor| editor.correction().prepared().cloned());
    show_confirmation(harness);
    draw_picture(harness, picture);
    harness.read(|editor| assert_eq!(editor.document.state.project, before));
    harness.key_press(egui::Key::Escape);
    harness.step();
    harness.read(|editor| assert!(editor.document.analysis_review().is_none()));
    harness.read(|editor| assert!(!editor.analysis_fitting()));
    harness.read(|editor| assert!(editor.status.contains("grade unchanged")));
    harness.read(|editor| assert_eq!(editor.document.state.project, before));

    show_confirmation(harness);
    // Keep fitting queued at physical admission until the Cancel control is exercised.
    let admission = crate::background::testing::pause();
    confirm(harness);
    harness.read(|editor| assert_eq!(editor.document.state.project, before));
    harness.update(|editor| editor.activities.elapse(Duration::from_secs(1)));
    for _ in 0..3 {
        harness.step();
    }
    harness.get_by_label("Cancel analysis").click();
    harness.step();
    harness.read(|editor| {
        assert!(
            editor
                .document
                .analysis_operation()
                .unwrap()
                .cancelled
                .is_cancelled(),
            "Cancel must retire the captured fit before physical admission is released"
        );
        assert_eq!(editor.document.state.project, before);
    });
    drop(admission);
    wait_for(harness, |editor| !editor.interaction_blocked());
    harness.read(|editor| assert!(!editor.analysis_fitting()));
    harness.read(|editor| assert_eq!(editor.status, "Analysis cancelled"));
    harness.read(|editor| assert_eq!(editor.document.state.project, before));

    show_confirmation(harness);
    for id in before.source_ids() {
        visit_review_photo(harness, id);
        draw_picture(harness, picture);
    }
    let selected = harness.read(|editor| {
        let review = editor.document.analysis_review().unwrap();
        assert_eq!(review.approved.entries.len(), before.sources.len());
        for entry in &review.approved.entries {
            let active = editor.document.state.fixture_area(entry.source);
            let coverage =
                crate::scan_regions::Areas::coverage(entry.areas.picture.unwrap()).unwrap();
            assert!(entry.areas.picture_edited);
            assert_eq!(coverage.exact_rectangle(active.into()), Some(picture));
        }
        editor.document.visit.current_source
    });
    harness.update(|editor| rebate.install(editor));
    confirm(harness);
    harness.read(|editor| assert_eq!(editor.document.state.project, before));
    wait_for(harness, |editor| !editor.interaction_blocked());
    harness.read(|editor| assert!(!editor.analysis_fitting()));
    harness.read(|editor| assert!(editor.status.starts_with("Analyzed 2"), "{}", editor.status));
    harness.read(|editor| {
        let photo = editor.document.project.source(selected.unwrap()).unwrap();
        let global = &photo.adjustment_layers.as_ref().unwrap().records()[0];
        assert_eq!(
            editor.adjustment_layer_target(),
            super::super::adjustment_layers::Target::Layer(global.id)
        );
    });
    harness.read(|editor| {
        let after = &editor.document.state.project;
        assert_eq!(
            after.source_ids().collect::<Vec<_>>(),
            before.source_ids().collect::<Vec<_>>()
        );
        assert!(editor.document.analysis_review().is_none());
        let ev = after.input.film_baseline().exposure;
        // Both authored rolls meter below middle grey before the shared exposure adjustment.
        assert!(
            ev > 0. && ev < crate::processing::MAX_EXPOSURE,
            "expected a positive, unclamped Film exposure; got {ev} EV"
        );
        assert_eq!(after.input.gamma(), before.input.gamma());
        assert_eq!(
            Editor::response_of(&after.input),
            Editor::response_of(&before.input)
        );
        assert_eq!(
            after.input.scan_orientation(),
            before.input.scan_orientation()
        );
        assert_eq!(after.input.flat_field(), before.input.flat_field());
        assert_eq!(editor.document.visit.current_source, selected);
        for (mut source, prior) in after.sources.clone().into_iter().zip(&before.sources) {
            if after.contains_source(source.id) {
                assert_eq!(
                    source.adjustment_layers.as_ref().unwrap().records()[0]
                        .adjustment
                        .photo,
                    AdjustmentLayerSettings::default()
                );
                let layers = source.adjustment_layers.as_ref().unwrap();
                assert_eq!(layers.records().len(), 1);
                assert_eq!(
                    layers.records()[0].adjustment.mask,
                    crate::adjustment_layers::AdjustmentLayerCoverage::Global {}
                );
                assert!(
                    prior
                        .adjustment_layers
                        .as_ref()
                        .unwrap()
                        .records()
                        .iter()
                        .all(|record| record.id != layers.records()[0].id)
                );
                source.adjustment_layers = prior.adjustment_layers.clone();
            }
            let layers = source.adjustment_layers.as_mut().unwrap();
            layers
                .edit(layers.records()[0].id, |layer| {
                    layer.photo = prior.adjustment_layers.as_ref().unwrap().records()[0]
                        .adjustment
                        .photo
                })
                .unwrap();
            assert_eq!(&source, prior);
        }
        if let Some(correction) = correction {
            assert!(Arc::ptr_eq(
                &correction,
                editor.correction().prepared().unwrap()
            ));
        } else {
            assert!(
                after
                    .dmin()
                    .unwrap()
                    .into_iter()
                    .all(|value| (value - 3000. / 4031.).abs() <= 2. / 65535.)
            );
            assert!(
                editor.status.contains("little measured colour variation"),
                "the authored neutral ramp should use the low-chroma fallback: {}",
                editor.status,
            );
            let wb = after.input.film_baseline().wb;
            assert!(wb.warmth.hypot(wb.tint) < 0.02, "neutral ramp WB: {wb:?}");
        }
    });
    settled_targets(harness, case);
    harness.update(|editor| {
        let adjustment = before
            .source(selected.unwrap())
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment;
        editor
            .edit_adjustment_layers(|layers| {
                layers.add("Survives failed Analyze".into(), adjustment)?;
                Ok(())
            })
            .unwrap();
    });

    let failed = harness.read(|editor| editor.document.state.project.clone());
    // Default and adjusted Photos both review areas; only adjusted Photos show the reset warning.
    show_confirmation(harness);
    let tiny_picture = Rect {
        x: picture.x + 8,
        y: picture.y + 8,
        width: 8,
        height: 8,
    };
    for id in failed.source_ids() {
        visit_review_photo(harness, id);
        draw_picture(harness, tiny_picture);
    }
    confirm(harness);
    wait_for(harness, |editor| !editor.interaction_blocked());
    harness.read(|editor| {
        assert!(
            editor
                .status
                .contains("too few eligible roll picture samples for the dense tail"),
            "{}",
            editor.status
        )
    });
    harness.read(|editor| assert_eq!(editor.document.state.project, failed));
    harness.read(|editor| assert_eq!(editor.document.visit.current_source, selected));
    harness.read(|editor| assert!(editor.document.visit.canvas.ready.is_some()));
    harness.read(|editor| assert!(editor.preference_store.is_none()));
}

#[test]
fn missing_area_cues_follow_the_photo_and_clear_without_an_inspector_panel() {
    editor_harness_with_thumbnails(true, |mut h, _| {
        h.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_opened_photo(&mut h);
        show_confirmation(&mut h);
        h.read(|editor| assert!(!editor.analysis_replaces_photos()));
        let before = h.read(|editor| editor.document.state.project.clone());
        let ids = before.source_ids().collect::<Vec<_>>();
        assert!(h.query_by_label("Tool warning").is_none());
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Label, "Analyze roll…")
                .is_none()
        );
        let picture = h.read(|editor| editor.review_areas(ids[0]).unwrap().picture);
        h.update(|editor| {
            editor
                .document
                .analysis_review_mut()
                .unwrap()
                .approved
                .entries[0]
                .areas
                .picture = None
        });

        h.step();
        h.step();
        assert!(
            h.get_by_label("Tool warning")
                .accesskit_node()
                .description()
                .unwrap()
                .contains("Picture area is missing")
        );
        assert_eq!(
            h.get_all_by_role_and_label(egui::accesskit::Role::Image, "Photo warning")
                .count(),
            1
        );
        assert!(
            !h.get_by_label("Analyze roll")
                .accesskit_node()
                .is_disabled()
        );
        save_capture(&h.render().unwrap(), "analysis-missing-area-cue");
        h.get_by_label("roll-1.dng").click();
        h.step();
        wait_for(&mut h, |e| {
            !e.interaction_blocked() && e.document.visit.canvas.ready.is_some()
        });
        h.read(|editor| assert!(editor.source_tool_warning(ids[1]).is_none()));
        assert!(
            h.get_by_label("Tool warning")
                .accesskit_node()
                .description()
                .unwrap()
                .contains("1 photo")
        );
        h.update(|editor| {
            editor
                .document
                .analysis_review_mut()
                .unwrap()
                .approved
                .entries[0]
                .areas
                .picture = picture
        });
        h.step();
        h.step();
        assert!(h.query_by_label("Tool warning").is_none());
        assert_eq!(
            h.query_all_by_role_and_label(egui::accesskit::Role::Image, "Photo warning")
                .count(),
            0
        );
        h.get_by_label("Cancel").click();
        h.step();
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|editor| assert_eq!(editor.document.state.project, before));
    });
}

#[test]
fn analyze_consequence_and_sampling_warning_stay_visible_after_fullscreen_idle() {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_opened_photo(&mut h);
        set_layout(&mut h, egui::vec2(800., 600.), 270.);
        h.update(|editor| editor.set_test_photo_settings(|photo| photo.exposure = 1.25));
        show_confirmation(&mut h);
        let before = h.read(|editor| editor.document.state.project.clone());
        h.update(|editor| {
            editor
                .document
                .analysis_review_mut()
                .unwrap()
                .approved
                .entries[0]
                .areas
                .picture = None;
        });
        h.step();

        let check_warning = |h: &Harness<'_, Editor>| {
            let warning = h.get_by_label(
                "Picture area is missing\nAnalyze replaces your Photo edits and removes local layers and masks.",
            );
            let apply = h.get_by_label("Analyze roll");
            assert!(!apply.accesskit_node().is_disabled());
            assert!(warning.rect().top() >= apply.rect().bottom());
            assert!(h.ctx.content_rect().contains_rect(warning.rect()));
        };
        check_warning(&h);
        h.key_press(egui::Key::F);
        h.step();
        h.read(|editor| assert!(editor.fullscreen_requested()));
        h.event(egui::Event::PointerGone);
        fullscreen::elapse(&mut h, 5.);
        check_warning(&h);
        save_capture(&h.render().unwrap(), "analyze-fullscreen-warning");

        h.key_press(egui::Key::Escape);
        h.step();
        h.update(|editor| editor.fullscreen_changed(false));
        h.step();
        h.read(|editor| {
            assert!(editor.fullscreen.is_none());
            assert!(editor.document.analysis_review().is_some());
            assert_eq!(editor.document.state.project, before);
        });
    });
}

#[test]
fn roll_area_review_supports_normal_and_narrow_layouts_and_exception_browsing() {
    editor_harness_with_thumbnails(true, |mut harness, _| {
        harness.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_opened_photo(&mut harness);
        harness.update(|editor| {
            editor
                .document
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_clockwise();
            editor.photo_orientation_mut().flip_horizontal = true;
            editor.set_test_photo_settings(|photo| photo.exposure = 1.25);
        });

        let before = harness.read(|editor| editor.document.state.project.clone());
        let first = harness.read(|editor| editor.document.visit.current_source);
        let scopes_visible = harness.read(|editor| editor.scopes.visible);
        show_confirmation(&mut harness);
        let preview = harness
            .update(|editor| editor.with_current_tool(|tool, editor| tool.roll_preview(editor)))
            .unwrap();
        assert_eq!(preview.images.compositions.len(), before.sources.len());
        assert_eq!(preview.outlines.len(), before.sources.len());
        harness.read(|editor| {
            for (id, outline) in &preview.outlines {
                assert_eq!(Some(*outline), editor.review_areas(*id).unwrap().picture);
            }
        });
        for (id, composition) in &preview.images.compositions {
            let source = before.source(*id).unwrap();
            assert_eq!(
                *composition,
                Composition::new(
                    harness
                        .read(|editor| editor.document.state.fixture_area(source.id))
                        .into(),
                    before.input.scan_orientation(),
                    source.orientation.unwrap_or_default(),
                )
                .unwrap(),
                "filmstrip review uses each photo's uncropped orientation"
            );
        }
        wait_for(&mut harness, |e| {
            e.document
                .thumbnails
                .ready_count(&e.document, e.document.target())
                == 2
        });
        for (layout, size) in [
            ("normal", egui::vec2(1100., 800.)),
            ("narrow", egui::vec2(800., 600.)),
        ] {
            harness.set_size(size);
            harness.run();

            harness.read(|editor| assert!(editor.document.source));
            harness.read(|editor| assert_eq!(editor.scopes.visible, scopes_visible));
            harness.read(|editor| assert_eq!(editor.preferences.scopes_visible, scopes_visible));
            assert!(harness.query_by_label("Roll analysis").is_none());
            assert!(harness.query_by_label("Picture statistics").is_none());
            harness.get_by_label("Scopes");
            for name in ["Conversion", "Photo", "Rendering"] {
                assert!(
                    !harness
                        .get_by_role_and_label(egui::accesskit::Role::Tab, name)
                        .accesskit_node()
                        .is_disabled()
                );
            }
            let apply = harness.get_by_label("Analyze roll");
            let cancel = harness.get_by_label("Cancel");
            assert!(!apply.accesskit_node().is_disabled());
            for rect in [apply.rect(), cancel.rect()] {
                harness.read(|editor| {
                    assert!(
                        rect.min.x >= editor.canvas_frame.layout.unwrap().0.canvas.right()
                            && rect.max.x <= size.x
                            && rect.max.y <= size.y,
                        "{layout}: {rect:?}"
                    )
                });
            }
            assert!(!apply.rect().intersects(cancel.rect()));
            let warning = harness.get_by_label("Tool warning").rect();
            assert!(
                harness
                    .query_by_role_and_label(egui::accesskit::Role::Label, "Analyze roll…")
                    .is_none(),
                "Analyze has no parameter panel"
            );
            assert!(
                warning.min.y > 0. && warning.max.y < apply.rect().max.y,
                "{layout}: warning hidden: {warning:?}"
            );
            save_capture(
                &harness.render().unwrap(),
                &format!("analyze-review-{layout}-picture-offscreen"),
            );
            harness.read(|editor| assert_eq!(editor.document.state.project, before));
            stage(&mut harness, "Photo");
            for role in [
                egui::accesskit::Role::Slider,
                egui::accesskit::Role::SpinButton,
            ] {
                assert!(
                    !harness
                        .get_by_role_and_label(role, "Exposure")
                        .accesskit_node()
                        .is_disabled()
                );
            }
            let mut resets = 0;
            for reset in
                harness.get_all_by_role_and_label(egui::accesskit::Role::Button, "Reset Exposure")
            {
                assert!(!reset.accesskit_node().is_disabled());
                resets += 1;
            }
            assert!(resets > 0);
            harness.run();
            stage(&mut harness, "Rendering");
            assert!(
                !harness
                    .get_by(|node| node.role() == egui::accesskit::Role::ComboBox
                        && node.value().as_deref() == Some("Display P3"))
                    .accesskit_node()
                    .is_disabled()
            );
            harness.read(|editor| assert_eq!(editor.document.state.project, before));
            stage(&mut harness, "Conversion");
        }
        assert_eq!(
            harness
                .query_all_by_role_and_label(egui::accesskit::Role::Button, "Next area to inspect")
                .count(),
            0
        );
        harness.run();
        let prior = harness.read(|editor| editor.review_areas(first.unwrap()).unwrap().clone());
        assert!(prior.picture_geometry.is_some() && !prior.picture_edited);
        let p = prior.picture.unwrap()[0];
        let geometry = harness.read(|editor| editor.active_canvas().last_layout.unwrap().0);
        drag(
            &mut harness,
            geometry.screen_point(egui::pos2(p[0] as f32, p[1] as f32)),
            geometry.screen_point(egui::pos2(p[0] as f32 + 12., p[1] as f32 + 12.)),
        );
        let edited = harness.read(|editor| editor.review_areas(first.unwrap()).unwrap().clone());
        assert!(edited.picture_edited);
        assert_eq!(edited.opening, prior.opening);
        assert_ne!(edited.picture, prior.picture);
        harness.read(|editor| assert_eq!(editor.document.state.project, before));
        harness.read(|editor| {
            assert_eq!(
                editor.test_pick_region().unwrap().corners().map(|p| p.0),
                editor
                    .review_areas(first.unwrap())
                    .unwrap()
                    .picture
                    .unwrap()
            )
        });
        let visit = harness.read(|editor| editor.visit_lifetime());
        let original = harness.read(|editor| {
            editor
                .document
                .visit
                .canvas
                .original
                .wanted
                .clone()
                .unwrap()
        });
        harness.get_by_label("roll-1.dng").click();
        harness.step();
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| assert_ne!(editor.document.visit.current_source, first));
        assert!(visit.upgrade().is_none());
        harness.read(|editor| {
            assert!(editor.document.visit.canvas.original.wanted.as_ref() != Some(&original));
        });
        harness.read(|editor| {
            let scope_binding = editor.scope_request().unwrap();
            let view = scope_binding.view().clone();
            assert!(view.capture().is_inspection());
        });
        harness.read(|editor| {
            assert!(
                !editor
                    .review_areas(editor.document.visit.current_source.unwrap())
                    .unwrap()
                    .picture_edited
            )
        });
        harness.read(|editor| assert_eq!(editor.document.state.project, before));
        for (key, index) in [(egui::Key::ArrowLeft, 0), (egui::Key::ArrowRight, 1)] {
            harness.key_press(key);
            harness.step();
            wait_for(&mut harness, |editor| {
                !editor.document.visit.source.pending()
            });
            harness.read(|editor| {
                assert_eq!(
                    editor.document.visit.current_source,
                    Some(editor.document.project.sources[index].id)
                );
                assert!(editor.document.analysis_review().is_some());
                let retained = editor.review_areas(first.unwrap()).unwrap();
                assert_eq!(retained.opening, edited.opening);
                assert_eq!(retained.picture, edited.picture);
                assert_eq!(editor.document.state.project, before);
            });
        }
        harness.get_by_label("Cancel").click();
        harness.step();
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| {
            assert_eq!(
                editor.document.visit.current_source,
                Some(editor.document.project.sources[1].id)
            )
        });
        harness.read(|editor| assert_eq!(editor.scopes.visible, scopes_visible));
        harness.read(|editor| assert_eq!(editor.preferences.scopes_visible, scopes_visible));
        harness.read(|editor| assert_eq!(editor.document.state.project, before));
    });
}

#[test]
fn analyze_widgets_preserve_area_cancel_failure_and_both_settled_targets() {
    editor_harness(|mut harness, _| {
        harness.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.visit.canvas.ready.is_some(),
                "{}",
                editor.status
            )
        });
        exercise_analyze(
            &mut harness,
            Rect {
                x: 96,
                y: 96,
                width: 320,
                height: 320,
            },
            "roll",
            crate::editor::analysis::testing::AuthoredRebate::Roll,
        );
    });
}

#[test]
fn analyze_widgets_keep_real_correction_and_both_settled_targets() {
    let directory = tempfile::tempdir().unwrap();
    let second = directory.path().join("second-negative.dng");
    std::fs::copy(fixture("illuminated-patches.dng"), &second).unwrap();
    editor_harness(|mut harness, _| {
        harness.enter(|editor, cx| {
            editor.add_raws(vec![fixture("illuminated-patches.dng"), second], cx)
        });
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.visit.canvas.ready.is_some(),
                "{}",
                editor.status
            )
        });
        // Supply the native chooser result; map estimation/application still use production workers.
        harness.enter(|editor, cx| editor.begin_flat_edit(fixture("bare-light.dng"), None, cx));
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        harness.get_by_label("Apply").click();
        harness.step();
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        harness.read(|editor| {
            assert!(
                editor.correction().prepared().is_some(),
                "{}",
                editor.status
            )
        });
        exercise_analyze(
            &mut harness,
            Rect {
                x: 64,
                y: 64,
                width: 256,
                height: 192,
            },
            "corrected",
            crate::editor::analysis::testing::AuthoredRebate::IlluminatedPatches,
        );
    });
}
