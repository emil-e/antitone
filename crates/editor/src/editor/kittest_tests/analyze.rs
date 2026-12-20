use super::*;
use crate::editor::analysis::testing::{self, AuthoredRebate};

pub(super) const MANUAL: &str = "Set picture area for roll";
const ROLL_PICTURE: Rect = Rect {
    x: 96,
    y: 96,
    width: 320,
    height: 320,
};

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
            let manual = h.get_by_role_and_label(role, MANUAL).rect();
            assert!(
                launch.right() <= manual.left() && launch.y_range().contains(manual.center().y)
            );
            assert!(h.ctx.content_rect().contains_rect(manual));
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
        for label in ["Analyze roll…", MANUAL, "Pick Dmin (film base)"] {
            assert!(h.query_by_role_and_label(role, label).is_none(), "{label}");
        }
        assert!(h.query_by_role_and_label(role, "Scan geometry").is_some());

        h.get_by_role_and_label(role, "Calibration").click();
        scroll_to_control(&mut h, role, "Analyze roll…");
    });
}

fn open_recovery(harness: &mut Harness<'_, Editor>) {
    let role = egui::accesskit::Role::Button;
    scroll_to_control(harness, role, MANUAL);
    harness.get_by_role_and_label(role, MANUAL).click();
    harness.step();
    wait_for_recovery(harness);
}

fn wait_for_recovery(harness: &mut Harness<'_, Editor>) {
    wait_for(harness, |editor| {
        assert!(
            !editor.dialogs.is_open(),
            "manual recovery needs no pre-confirmation"
        );
        !editor.interaction_blocked()
    });
    harness.read(|editor| {
        assert!(
            editor.document.analysis_review().is_some(),
            "{}",
            editor.status
        );
        assert!(editor.test_pick_region().is_none());
        assert!(!editor.analysis_fitting());
    });
    wait_for(harness, |editor| {
        let working = &editor.document.visit.preview.working;
        editor.document.visit.source.ready.is_some()
            && !working.updating
            && working.displayed.as_ref().is_some_and(|view| {
                view.is_inspection()
                    && editor
                        .scope_request()
                        .is_some_and(|input| Arc::ptr_eq(input.view(), view))
            })
    });
    harness.read(|editor| {
        let source = editor.source_parameters(editor.source_exposure).unwrap();
        let working = &editor.document.visit.preview.working;
        let shown = working.displayed.as_ref().unwrap();
        let correction = editor.correction();
        let expected = crate::rendering::preview::PhotographRequest::inspection(source)
            .unwrap()
            .with_inspection_correction(correction.prepared().map(|ready| ready.field().clone()));
        assert!(
            shown.matches_photograph(&expected),
            "recovery uses source inspection with the applied correction"
        );
        assert_eq!(
            shown.frame().composition,
            Composition::new(
                editor.document.visit.source.ready.as_ref().unwrap().area(),
                editor.document.accepted().project.input.scan_orientation(),
                editor.photo_orientation(),
            )
            .unwrap(),
            "recovery uses the photo's orientation but not its crop"
        );
        let scope_binding = editor.scope_request().unwrap();
        let view = scope_binding.view().clone();
        assert!(view.capture().is_inspection());
        assert!(Arc::ptr_eq(
            &view,
            editor.canvas_frame.displayed.as_ref().unwrap().view()
        ));
    });
    assert!(
        harness
            .get_by_label("Analyze roll")
            .accesskit_node()
            .is_disabled()
    );
    harness.get_by_label("Draw inside the film borders.");
    if harness.read(|editor| editor.analysis_replaces_photos()) {
        let warning = harness.get_by_label("Tool warning");
        let description = warning.accesskit_node().description().unwrap();
        assert!(description.contains("replaces your Photo edits"));
        assert!(description.contains("removes local layers and masks"));
    }
}

fn confirm(harness: &mut Harness<'_, Editor>) {
    let button = harness.get_by_role_and_label(egui::accesskit::Role::Button, "Analyze roll");
    assert!(!button.accesskit_node().is_disabled());
    button.click();
    harness.step();
    harness.read(|editor| assert!(editor.document.analysis_review().is_some()));
    harness.read(|editor| assert!(editor.analysis_fitting()));
    harness.read(|editor| assert!(editor.interaction_blocked()));
}

fn visit_photo(harness: &mut Harness<'_, Editor>, id: SourceId) {
    let label = harness.read(|editor| {
        editor
            .document
            .accepted()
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
        !editor.interaction_blocked() && editor.document.visit.source.ready.is_some()
    });
    harness.read(|editor| assert_eq!(editor.document.visit.current_source, Some(id)));
}

fn settled_targets(harness: &mut Harness<'_, Editor>, case: &str) {
    let mut project = harness.read(|editor| editor.document.accepted().project.clone());
    stage(harness, "Rendering");
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        select_target(harness, target);
        project.rendering.display_target = target;
        super::workflow::wait_settled(harness);
        harness.read(|editor| {
            let view = editor
                .document
                .visit
                .preview
                .working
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
        harness.update(|editor| editor.document.visit.selection_timing = Some(timing.clone()));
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
        harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
    }
    stage(harness, "Conversion");
}

fn exercise_analyze(
    harness: &mut Harness<'_, Editor>,
    picture: Rect,
    case: &str,
    rebate: AuthoredRebate,
) {
    harness.update(|editor| {
        editor.set_gamma(0.7);
        {
            let input = &mut editor.document.fixture().project.input;
            input.film_baseline_mut().unwrap().exposure = -0.75;
            let crate::processing::InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
                ..
            } = input
            else {
                panic!("Analyze fixture must use Negative");
            };
            dmin.get_or_insert(DVec3::new(0.2, 0.15, 0.1));
            input.scan_orientation_mut().unwrap().turn_clockwise();
        }
        editor.document.source = false;
        editor.photo_orientation_mut().flip_horizontal = true;
        *editor.photo_crop_mut() = Some(
            Crop::from_region(picture)
                .straightened(
                    editor.document.visit.source.ready.as_ref().unwrap().area(),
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
        editor.set_test_photo_settings(|photo| photo.tone.contrast = 1.2);
        let ids = adjustment_layers::install_layers(editor);
        let mut layers = editor
            .document
            .accepted()
            .project
            .source(editor.document.visit.current_source.unwrap())
            .unwrap()
            .adjustment_layers
            .clone()
            .unwrap();
        layers
            .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.25)
            .unwrap();
        layers
            .edit(layers.records()[1].id, |layer| layer.enabled = false)
            .unwrap();
        for id in editor
            .document
            .accepted()
            .project
            .source_ids()
            .collect::<Vec<_>>()
        {
            editor
                .document
                .fixture()
                .project
                .source_mut(id)
                .unwrap()
                .adjustment_layers = Some(layers.clone());
            editor.document.accepted().seed_fixture_ids(id);
        }
        editor.select_adjustment_layer(super::super::adjustment_layers::Target::Layer(ids[0]));

        serde_json::to_value(&editor.document.accepted().project).unwrap();
    });
    harness.step();
    let before = harness.read(|editor| editor.document.accepted().project.clone());
    let correction = harness.read(|editor| editor.correction().prepared().cloned());
    open_recovery(harness);
    draw_region(harness, picture);
    harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
    harness.key_press(egui::Key::Escape);
    harness.step();
    harness.read(|editor| assert!(editor.document.analysis_review().is_none()));
    harness.read(|editor| assert!(!editor.analysis_fitting()));
    harness.read(|editor| assert!(editor.status.get().contains("grade unchanged")));
    harness.read(|editor| assert_eq!(editor.document.accepted().project, before));

    open_recovery(harness);
    draw_region(harness, picture);
    // Keep fitting queued at physical admission until the Cancel control is exercised.
    let admission = crate::background::testing::pause();
    confirm(harness);
    harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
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
        assert_eq!(editor.document.accepted().project, before);
    });
    drop(admission);
    wait_for(harness, |editor| !editor.interaction_blocked());
    harness.read(|editor| assert!(!editor.analysis_fitting()));
    harness.read(|editor| assert_eq!(editor.status.get(), "Analysis cancelled"));
    harness.read(|editor| assert_eq!(editor.document.accepted().project, before));

    open_recovery(harness);
    let selected = before.sources[1].id;
    visit_photo(harness, selected);
    draw_region(harness, picture);
    harness.update(|editor| rebate.install(editor));
    confirm(harness);
    harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
    wait_for(harness, |editor| !editor.interaction_blocked());
    harness.read(|editor| assert!(!editor.analysis_fitting()));
    harness.read(|editor| {
        assert!(
            editor.status.get().starts_with("Analyzed 2"),
            "{}",
            editor.status
        )
    });
    harness.read(|editor| {
        let document = editor.document.accepted();
        let photo = document.project.source(selected).unwrap();
        let global = &photo.adjustment_layers.as_ref().unwrap().records()[0];
        assert_eq!(
            editor.adjustment_layer_target(),
            super::super::adjustment_layers::Target::Layer(global.id)
        );
    });
    harness.read(|editor| {
        let after = &editor.document.accepted().project;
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
        assert_eq!(editor.document.visit.current_source, Some(selected));
        for (mut source, prior) in after.sources.clone().into_iter().zip(&before.sources) {
            if after.contains_source(source.id) {
                assert_eq!(
                    source.adjustment_layers.as_ref().unwrap().records()[0]
                        .adjustment
                        .grade,
                    GradeSettings::default()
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
                    layer.grade = prior.adjustment_layers.as_ref().unwrap().records()[0]
                        .adjustment
                        .grade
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
                editor
                    .status
                    .get()
                    .contains("little measured colour variation"),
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
            .source(selected)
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

    let failed = harness.read(|editor| editor.document.accepted().project.clone());
    open_recovery(harness);
    let tiny_picture = Rect {
        x: picture.x + 8,
        y: picture.y + 8,
        width: 8,
        height: 8,
    };
    draw_region(harness, tiny_picture);
    confirm(harness);
    wait_for(harness, |editor| !editor.interaction_blocked());
    harness.read(|editor| {
        assert!(
            editor
                .status
                .get()
                .contains("too few eligible roll picture samples for the dense tail"),
            "{}",
            editor.status
        )
    });
    harness.read(|editor| assert_eq!(editor.document.accepted().project, failed));
    harness.read(|editor| assert_eq!(editor.document.visit.current_source, Some(selected)));
    harness.read(|editor| assert!(editor.document.visit.source.ready.is_some()));
    harness.read(|editor| assert!(editor.preference_store.is_none()));
}

// Keep the authored clear film, but let picture detection abstain on some or all scans.
fn install_roll_support(editor: &mut Editor, picture: Option<SourceId>) {
    let mut metadata = AuthoredRebate::Roll.metadata(&editor.document.capture());
    for row in &mut metadata.roll.as_mut().unwrap().sources {
        if Some(row.input.source) != picture {
            row.picture = None;
            assert!(row.sampling_areas().picture.is_none());
        }
    }
    editor.document.spatial = crate::spatial_metadata::Store::restored(metadata);
}

#[test]
fn automatic_analysis_confirms_replacing_edits_on_another_photo_and_undo_restores_them() {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_opened_photo(&mut h);
        h.update(|editor| editor.set_test_photo_settings(|photo| photo.exposure = 1.25));
        let before = h.read(|editor| editor.document.accepted().project.clone());
        let selected = before.sources[1].id;
        visit_photo(&mut h, selected);
        // Only the unselected scan has picture support. The fit still grades both.
        h.update(|editor| install_roll_support(editor, Some(before.sources[0].id)));
        set_layout(&mut h, egui::vec2(800., 600.), 270.);

        for action in ["Cancel", "Analyze roll"] {
            click_analyze(&mut h);
            wait_for(&mut h, |editor| editor.dialogs.is_open());
            h.get_by_label("Replace Photo edits?");
            h.get_by_label_contains("local layers and masks");
            h.read(|editor| {
                assert!(editor.workspace_input.is_blocked());
                assert!(editor.document.analysis_operation().is_none());
                assert_eq!(editor.document.accepted().project, before);
            });
            for label in ["Cancel", "Analyze roll"] {
                let button = h.get_by_role_and_label(egui::accesskit::Role::Button, label);
                assert!(!button.accesskit_node().is_disabled());
                assert!(h.ctx.content_rect().contains_rect(button.rect()));
            }
            if action == "Cancel" {
                save_capture(&h.render().unwrap(), "analyze-replace-photo-edits");
            }
            h.get_by_label(action).click();
            h.step();
            wait_for(&mut h, |editor| {
                assert!(
                    editor.document.analysis_review().is_none(),
                    "unexpected second decision"
                );
                !editor.interaction_blocked() && editor.document.analysis_operation().is_none()
            });
            if action == "Cancel" {
                h.read(|editor| assert_eq!(editor.document.accepted().project, before));
            }
        }

        h.read(|editor| {
            assert!(editor.calibration().is_some(), "{}", editor.status);
            assert_eq!(editor.document.visit.current_source, Some(selected));
            for source in &editor.document.accepted().project.sources {
                let layers = source.adjustment_layers.as_ref().unwrap().records();
                assert_eq!(layers.len(), 1);
                assert_eq!(
                    layers[0].adjustment,
                    crate::adjustment_layers::AdjustmentLayer::global(GradeSettings::default())
                );
            }
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                Some("Analyze roll")
            );
        });
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        h.step();
        wait_opened_photo(&mut h);
        h.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn automatic_analysis_asks_before_replacing_a_renamed_or_removed_global_layer() {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.add_raws(vec![fixture("roll-0.dng")], cx));
        wait_opened_photo(&mut h);
        for remove in [false, true] {
            h.update(|editor| {
                editor
                    .edit_adjustment_layers(|layers| {
                        let id = layers.records()[0].id;
                        if remove {
                            layers.remove(id)
                        } else {
                            layers.rename(id, "Portrait".into())
                        }
                    })
                    .unwrap()
            });
            let before = h.read(|editor| editor.document.accepted().project.clone());
            click_analyze(&mut h);
            wait_for(&mut h, |editor| editor.dialogs.is_open());
            h.get_by_label("Replace Photo edits?");
            h.read(|editor| assert!(editor.document.analysis_operation().is_none()));
            h.get_by_label("Cancel").click();
            h.step();
            wait_for(&mut h, |editor| !editor.interaction_blocked());
            h.read(|editor| assert_eq!(editor.document.accepted().project, before));
        }
    });
}

#[test]
fn automatic_analysis_without_picture_support_requires_one_area_not_one_per_photo() {
    editor_harness_with_thumbnails(true, |mut h, _| {
        h.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_opened_photo(&mut h);
        let before = h.read(|editor| editor.document.accepted().project.clone());
        visit_photo(&mut h, before.sources[1].id);
        h.update(|editor| install_roll_support(editor, None));
        click_analyze(&mut h);
        wait_for_recovery(&mut h);
        assert!(h.query_by_label("Photo warning").is_none());
        save_capture(&h.render().unwrap(), "analysis-missing-area-cue");

        ui::surrender_keyboard_focus(&h.ctx);
        h.key_press(egui::Key::Enter);
        h.step();
        h.read(|editor| {
            assert!(!editor.analysis_fitting());
            assert_eq!(editor.document.accepted().project, before);
        });
        visit_photo(&mut h, before.sources[0].id);
        h.get_by_label("Draw inside the film borders.");
        assert!(h.query_by_label("Tool warning").is_none());
        assert!(h.query_by_label("Photo warning").is_none());
        draw_region(&mut h, ROLL_PICTURE);
        assert!(h.query_by_label("Draw inside the film borders.").is_none());
        assert!(h.query_by_label("Tool warning").is_none());
        confirm(&mut h);
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.read(|editor| {
            assert!(editor.calibration().is_some(), "{}", editor.status);
            assert!(editor.document.analysis_operation().is_none());
            assert_eq!(
                editor.document.visit.current_source,
                Some(before.sources[0].id)
            );
        });
    });
}

#[test]
fn recovery_scales_the_drawn_source_rectangle_for_every_active_area_before_fitting() {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| {
            editor.add_raws(
                vec![fixture("roll-0.dng"), fixture("illuminated-patches.dng")],
                cx,
            )
        });
        wait_opened_photo(&mut h);
        h.update(|editor| {
            editor.photo_orientation_mut().flip_horizontal = true;
            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_clockwise();
        });
        let before = h.read(|editor| editor.document.accepted().project.clone());
        open_recovery(&mut h);
        // The 496×496 and 368×304 active areas both start at (8, 8). Take
        // x=1/8..5/8 and y=2/8..7/8 in scan coordinates despite the display transforms.
        let first = Rect {
            x: 70,
            y: 132,
            width: 248,
            height: 310,
        };
        let second = Rect {
            x: 54,
            y: 84,
            width: 184,
            height: 190,
        };
        draw_region(&mut h, first);
        visit_photo(&mut h, before.sources[1].id);
        h.read(|editor| {
            let active = editor.document.visit.source.ready.as_ref().unwrap().area();
            assert_eq!(
                editor.test_pick_region().unwrap().exact_rectangle(active),
                Some(second)
            );
        });

        let mut fit = h.update(testing::fitting);
        confirm(&mut h);
        let request = testing::request(&mut h.application, &mut fit);
        assert_eq!(request.areas.entries.len(), 2);
        for (source, expected) in before.source_ids().zip([first, second]) {
            let areas = &request.areas.entry(source).unwrap().areas;
            assert!(areas.picture_edited);
            let coverage = crate::scan_regions::Areas::coverage(areas.picture.unwrap()).unwrap();
            assert_eq!(
                coverage.exact_rectangle(request.document.fixture_area(source).into()),
                Some(expected)
            );
        }
        fit.result
            .send(Err("source unavailable".into()))
            .ok()
            .unwrap();
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        h.read(|editor| {
            assert!(
                editor.status.get().contains("source unavailable"),
                "{}",
                editor.status
            );
            assert!(editor.document.analysis_operation().is_none());
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

#[test]
fn analyze_consequence_and_sampling_guidance_stay_visible_after_fullscreen_idle() {
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_opened_photo(&mut h);
        set_layout(&mut h, egui::vec2(800., 600.), 270.);
        h.update(|editor| editor.set_test_photo_settings(|photo| photo.exposure = 1.25));
        open_recovery(&mut h);
        let before = h.read(|editor| editor.document.accepted().project.clone());

        let check_warning = |h: &Harness<'_, Editor>| {
            let warning = h.get_by_label(
                "Analyze replaces your Photo edits and removes local layers and masks.",
            );
            let apply = h.get_by_label("Analyze roll");
            assert!(apply.accesskit_node().is_disabled());
            assert!(warning.rect().top() >= apply.rect().bottom());
            assert!(h.ctx.content_rect().contains_rect(warning.rect()));
            let step = h.get_by_label("Draw inside the film borders.").rect();
            assert!(step.top() >= warning.rect().bottom());
            if h.read(|editor| editor.fullscreen_requested()) {
                assert!((step.right() - warning.rect().right()).abs() <= 1.);
            }
            assert!(h.ctx.content_rect().contains_rect(step));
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
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

#[test]
fn recovery_shares_one_editable_outline_across_layouts_and_photo_visits() {
    editor_harness_with_thumbnails(true, |mut harness, _| {
        harness.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_opened_photo(&mut harness);
        harness.update(|editor| {
            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_clockwise();
            editor.photo_orientation_mut().flip_horizontal = true;
            editor.set_test_photo_settings(|photo| photo.exposure = 1.25);
        });

        let before = harness.read(|editor| editor.document.accepted().project.clone());
        let first = harness.read(|editor| editor.document.visit.current_source);
        let scopes_visible = harness.read(|editor| editor.scopes.visible);
        open_recovery(&mut harness);
        draw_region(&mut harness, ROLL_PICTURE);
        let preview = harness.read(Editor::roll_preview);
        assert_eq!(preview.images.compositions.len(), before.sources.len());
        assert_eq!(preview.outlines.len(), before.sources.len());
        assert!(preview.warnings.is_empty());
        for id in before.source_ids() {
            let (_, outline) = preview
                .outlines
                .iter()
                .find(|(source, _)| *source == id)
                .unwrap();
            let coverage = crate::scan_regions::Areas::coverage(*outline).unwrap();
            let active = harness.read(|editor| editor.document.accepted().fixture_area(id));
            assert_eq!(coverage.exact_rectangle(active.into()), Some(ROLL_PICTURE));
        }
        for (id, composition) in &preview.images.compositions {
            let source = before.source(*id).unwrap();
            assert_eq!(
                *composition,
                Composition::new(
                    harness
                        .read(|editor| editor.document.accepted().fixture_area(source.id))
                        .into(),
                    before.input.scan_orientation(),
                    source.orientation.unwrap_or_default(),
                )
                .unwrap(),
                "recovery uses each photo's uncropped orientation in the filmstrip"
            );
        }
        wait_for(&mut harness, |e| {
            e.document
                .thumbnails
                .ready_count(&e.document.accepted(), e.document.target())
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
            let warning = harness.get_by_label("Tool warning");
            let description = warning.accesskit_node().description().unwrap();
            assert!(description.contains("removes local layers and masks"));
            assert!(
                harness
                    .query_by_label("Draw inside the film borders.")
                    .is_none()
            );
            let warning = warning.rect();
            assert!(
                harness
                    .query_by_role_and_label(egui::accesskit::Role::Label, "Analyze roll…")
                    .is_none(),
                "Analyze has no parameter panel"
            );
            assert!(
                warning.top() >= apply.rect().bottom()
                    && harness.ctx.content_rect().contains_rect(warning),
                "{layout}: warning hidden: {warning:?}"
            );
            save_capture(
                &harness.render().unwrap(),
                &format!("analyze-review-{layout}-picture-offscreen"),
            );
            harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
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
            harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
            stage(&mut harness, "Conversion");
        }
        assert_eq!(
            harness
                .query_all_by_role_and_label(egui::accesskit::Role::Button, "Next area to inspect")
                .count(),
            0
        );
        harness.run();
        let prior = harness.read(|editor| editor.test_pick_region().unwrap());
        let geometry = harness.read(|editor| editor.canvas_frame.layout.unwrap().0);
        let corner = geometry.screen_coverage(prior).min;
        drag(&mut harness, corner, corner + egui::vec2(12., 12.));
        let edited = harness.read(|editor| editor.test_pick_region().unwrap());
        assert_ne!(edited, prior);
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        let visit = harness.read(|editor| editor.visit_lifetime());
        let original = harness.read(|editor| {
            editor
                .document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .developed
                .clone()
        });
        visit_photo(&mut harness, before.sources[1].id);
        harness.read(|editor| assert_ne!(editor.document.visit.current_source, first));
        assert!(visit.upgrade().is_none());
        wait_for(&mut harness, |editor| {
            let working = &editor.document.visit.preview.working;
            working.displayed.as_ref().is_some_and(|view| {
                view.is_inspection()
                    && view.matches_camera(
                        &editor
                            .document
                            .visit
                            .source
                            .ready
                            .as_ref()
                            .unwrap()
                            .developed,
                    )
                    && !view.matches_camera(&original)
            })
        });
        harness.read(|editor| {
            let scope_binding = editor.scope_request().unwrap();
            let view = scope_binding.view().clone();
            assert!(view.capture().is_inspection());
        });
        harness.read(|editor| assert_eq!(editor.test_pick_region(), Some(edited)));
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        for (key, index) in [(egui::Key::ArrowLeft, 0), (egui::Key::ArrowRight, 1)] {
            harness.key_press(key);
            harness.step();
            wait_for(&mut harness, |editor| {
                !editor.document.visit.source.pending()
            });
            harness.read(|editor| {
                assert_eq!(
                    editor.document.visit.current_source,
                    Some(editor.document.accepted().project.sources[index].id)
                );
                assert!(editor.document.analysis_review().is_some());
                assert_eq!(editor.test_pick_region(), Some(edited));
                assert_eq!(editor.document.accepted().project, before);
            });
        }
        harness.get_by_label("Cancel").click();
        harness.step();
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| {
            assert_eq!(
                editor.document.visit.current_source,
                Some(editor.document.accepted().project.sources[1].id)
            )
        });
        harness.read(|editor| assert_eq!(editor.scopes.visible, scopes_visible));
        harness.read(|editor| assert_eq!(editor.preferences.scopes_visible, scopes_visible));
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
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
                editor.document.visit.source.ready.is_some(),
                "{}",
                editor.status
            )
        });
        exercise_analyze(&mut harness, ROLL_PICTURE, "roll", AuthoredRebate::Roll);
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
                editor.document.visit.source.ready.is_some(),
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
            AuthoredRebate::IlluminatedPatches,
        );
    });
}
