use super::*;
use crate::geometry::QuarterTurns;

mod persistence;

mod acceptance;

fn frame(
    editor: &mut Editor,
    context: &egui::Context,
    events: Vec<egui::Event>,
    cx: &UiContext<'_, Editor>,
) -> Vec<(String, egui::Rect)> {
    super::super::ui::configure_fonts(context);
    context.enable_accesskit();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| editor.draw_ui(ui, cx));
        },
    );
    output.textures_delta.clear();
    super::super::tests::ui_labels(output)
}

fn editor() -> Editor {
    let mut editor = super::super::tests::fixture();
    super::super::tests::add_ready_fixture(&mut editor);
    editor.document.source = false;
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    let source = editor.document.visit.current_source.unwrap();
    let id = {
        let document = editor.document.accepted();
        document
            .ids
            .repair(document.project.source(source).unwrap())
            .unwrap()
    };
    editor
        .dust_repairs_mut(source)
        .add(crate::dust_repair::Repair {
            id,
            origin: RepairOrigin::Manual,
            mask: RepairMask::new([50, 50], [3, 3], vec![true; 9]).unwrap(),
            offset: [30, 0],
        })
        .unwrap();
    editor.select_dust_repair(id);
    editor.document.dust.search_worker = Some(search_testing::Search::Geometry(
        editor.document.visit.source.ready.as_ref().unwrap().area(),
    ));
    editor
}

#[test]
fn viewer_recipes_freeze_effective_dust_drafts_without_changing_accepted_or_other_photo_intent() {
    let mut e = editor();
    let source = e.document.visit.current_source.unwrap();
    let mut other = e
        .document
        .accepted()
        .project
        .source(source)
        .unwrap()
        .clone();
    other.path = "other-dust-photo.dng".into();
    let development = e
        .document
        .accepted()
        .source_key(source)
        .unwrap()
        .development()
        .clone();
    let other = e
        .document
        .fixture()
        .register_resolved(other, development)
        .unwrap();
    let before = e.document.accepted().project.clone();
    let capture = |e: &Editor| e.document.dust_preview().unwrap();
    e.begin_dust_cleanup();
    let accepted = capture(&e);
    {
        let session = e.dust_session().unwrap();
        session.edit.borrow_mut().donor_draft = Some(DonorDraft {
            previous: e
                .document
                .accepted()
                .dust_repairs(source)
                .unwrap()
                .repairs()[0]
                .clone(),
            offset: [64, 0],
            drag: None,
        });
    }
    let donor = capture(&e);
    assert_eq!(donor.repairs[0].offset, [64, 0]);
    assert_eq!(e.document.photograph().unwrap(), accepted);
    let (preview_id, card) = e.roll_preview().images.photograph.unwrap();
    assert_eq!(preview_id, source);
    assert_eq!(*card, donor);
    assert_eq!(accepted.repairs[0].offset, [30, 0]);
    assert_ne!(
        accepted, donor,
        "effective repair changes are photographic intent changes"
    );
    let other_recipe = e.document.photograph_for(other).unwrap();
    assert_eq!(
        other_recipe.repairs[0].offset,
        [30, 0],
        "a current-photo draft cannot leak to another source"
    );

    {
        let session = e.dust_session().unwrap();
        session
            .edit
            .borrow_mut()
            .donor_draft
            .as_mut()
            .unwrap()
            .offset = [0, 0];
    }
    let unfinished = capture(&e);
    assert_eq!(
        unfinished.repairs[0].offset,
        [0, 0],
        "capture and repair evaluation readiness are distinct"
    );
    e.finish_dust_cleanup();
    assert_eq!(capture(&e), accepted);

    e.begin_dust_mask(Some(RepairId(1)));
    e.dust_session()
        .unwrap()
        .mask_draft_mut()
        .unwrap()
        .pixels
        .insert([54, 50]);
    let mask = capture(&e);
    assert!(mask.repairs[0].mask.contains([54, 50]));
    assert!(!accepted.repairs[0].mask.contains([54, 50]));
    assert_eq!(
        donor.repairs[0].offset,
        [64, 0],
        "later drafts cannot rewrite a frozen snapshot"
    );
    assert_eq!(
        e.document.accepted().image_recipe(source).unwrap().repairs,
        accepted.repairs
    );
    assert_eq!(e.document.accepted().project, before);
    e.cancel_dust_mask();
    e.finish_dust_cleanup();
    assert_eq!(capture(&e), accepted);
}

#[test]
fn held_dust_stroke_keeps_painting_past_512_source_pixels_until_primary_release() {
    let e = editor();
    crate::application::test_support::with_application(e, |app| {
        let (source, project) = app.enter(|e, cx| {
            let source = e.document.visit.current_source.unwrap();
            e.reset_dust_repairs(source);
            e.begin_dust_cleanup();
            e.document.visit.dust.brush_size = 8;
            e.preferences.scopes_visible = false;
            let ctx = egui::Context::default();
            for _ in 0..3 {
                frame(e, &ctx, vec![], cx);
            }
            let project = e.document.accepted().project.clone();
            let layout = e.canvas_frame.layout.unwrap().0;
            let start = layout.screen_point(egui::pos2(100., 200.));
            frame(
                e,
                &ctx,
                vec![
                    egui::Event::PointerMoved(start),
                    egui::Event::PointerButton {
                        pos: start,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                cx,
            );
            for x in (125..=750).step_by(25) {
                let point = layout.screen_point(egui::pos2(x as f32, 200.));
                frame(e, &ctx, vec![egui::Event::PointerMoved(point)], cx);
                assert!(ctx.input(|i| i.pointer.primary_down()));
                assert!(
                    e.dust_session().unwrap().mask_draft().is_some(),
                    "lost held stroke at source x={x}: {}",
                    e.status
                );
                assert!(e.document.accepted().dust_repairs(source).is_none());
                assert_eq!(e.document.accepted().project, project);
            }
            assert!(
                e.dust_session()
                    .unwrap()
                    .mask_draft()
                    .unwrap()
                    .pixels
                    .contains(&[750, 200]),
                "held stroke stopped early: {}",
                e.status
            );
            let end = layout.screen_point(egui::pos2(750., 200.));
            frame(
                e,
                &ctx,
                vec![egui::Event::PointerButton {
                    pos: end,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                cx,
            );
            assert!(e.dust_session().unwrap().mask_draft().is_none());
            assert!(e.document.accepted().dust_repairs(source).is_none());
            assert!(e.dust_search_pending());
            (source, project)
        });
        app.run_until(Duration::from_secs(5), |e| !e.dust_search_pending());
        app.read(|e| {
            let document = e.document.accepted();
            let repairs = document.dust_repairs(source).unwrap().repairs();
            assert_eq!(repairs.len(), 1);
            assert!(repairs[0].mask.contains([750, 200]));
            assert_ne!(e.document.accepted().project, project);
            assert!(e.document.dirty());
        });
    });
}

#[test]
fn over_budget_held_strokes_are_visible_and_discarded_without_partial_new_or_existing_repairs() {
    for edit_existing in [false, true] {
        let e = editor();
        crate::application::test_support::with_application(e, |app| {
            app.enter(|e, cx| {
                let source = e.document.visit.current_source.unwrap();
                if !edit_existing {
                    e.reset_dust_repairs(source);
                }
                e.begin_dust_cleanup();
                e.document.visit.dust.brush_size = 64;
                e.preferences.scopes_visible = false;
                let before = e
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .map(|r| r.repairs().to_vec())
                    .unwrap_or_default();
                let ctx = egui::Context::default();
                for _ in 0..3 {
                    frame(e, &ctx, vec![], cx);
                }
                let project = e.document.accepted().project.clone();
                let layout = e.canvas_frame.layout.unwrap().0;
                let modifiers = if edit_existing {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                };
                // This service-free fixture shows preview feedback at the upper left.
                // Keep the stroke on image content rather than its Retry/Details controls.
                let start = layout.screen_point(egui::pos2(350., 120.));
                frame(
                    e,
                    &ctx,
                    vec![
                        egui::Event::ModifiersChanged(modifiers),
                        egui::Event::PointerMoved(start),
                        egui::Event::PointerButton {
                            pos: start,
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers,
                        },
                    ],
                    cx,
                );
                let mut end = start;
                'stroke: for row in 0..7 {
                    for step in 0..=10 {
                        let x = if row % 2 == 0 {
                            350 + step * 40
                        } else {
                            750 - step * 40
                        };
                        end = layout.screen_point(egui::pos2(x as f32, (120 + row * 45) as f32));
                        frame(
                            e,
                            &ctx,
                            vec![
                                egui::Event::ModifiersChanged(modifiers),
                                egui::Event::PointerMoved(end),
                            ],
                            cx,
                        );
                        assert!(ctx.input(|i| i.pointer.primary_down()));
                        if e.dust_session()
                            .unwrap()
                            .mask_draft()
                            .is_some_and(|draft| draft.rejected)
                        {
                            break 'stroke;
                        }
                    }
                }
                assert!(e.dust_session().unwrap().mask_draft().unwrap().rejected);
                let labels = frame(e, &ctx, vec![egui::Event::ModifiersChanged(modifiers)], cx);
                assert!(ctx.input(|i| i.pointer.primary_down()));
                assert!(
                    labels
                        .iter()
                        .any(|(text, _)| text.contains("Stroke too large"))
                );
                assert_eq!(e.effective_dust_repairs(source), before);
                frame(
                    e,
                    &ctx,
                    vec![egui::Event::PointerButton {
                        pos: end,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers,
                    }],
                    cx,
                );
                assert!(e.dust_session().unwrap().mask_draft().is_none());
                assert_eq!(
                    e.document
                        .accepted()
                        .dust_repairs(source)
                        .map(|r| r.repairs().to_vec())
                        .unwrap_or_default(),
                    before
                );
                assert!(
                    e.status.get().contains("no changes applied"),
                    "{}",
                    e.status
                );
                assert_eq!(e.document.accepted().project, project);
            });
        });
    }
}

#[test]
fn dust_cursor_matches_selection_paint_and_donor_action_precedence() {
    let mut e = editor();
    e.begin_dust_cleanup();
    let source = e.document.visit.current_source.unwrap();
    let composition = Composition::new(
        e.document.visit.source.ready.as_ref().unwrap().area(),
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let geometry = e.document.visit.viewport.layout_composition(
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1728., 1152.)),
        composition,
        1.,
    );
    let target = screen_source_point(geometry, [51.5, 51.5]);
    let donor = screen_source_point(geometry, [81.5, 51.5]);
    let empty = screen_source_point(geometry, [20.5, 20.5]);
    let outline = screen_source_point(geometry, [53., 51.5]) + egui::vec2(4., 0.);
    assert_eq!(e.dust_repair_at(geometry, outline), Some(RepairId(1)));
    assert_eq!(
        e.dust_canvas_cursor(geometry, Some(target), false),
        egui::CursorIcon::PointingHand
    );
    assert_eq!(
        e.dust_canvas_cursor(geometry, Some(outline), false),
        egui::CursorIcon::PointingHand
    );
    assert_eq!(
        e.dust_canvas_cursor(geometry, Some(empty), false),
        egui::CursorIcon::Crosshair
    );
    assert_eq!(
        e.dust_canvas_cursor(geometry, Some(donor), false),
        egui::CursorIcon::Grab
    );
    for point in [target, outline, donor] {
        assert_eq!(
            e.dust_canvas_cursor(geometry, Some(point), true),
            egui::CursorIcon::Crosshair
        );
    }
    e.begin_dust_mask(None);
    assert_eq!(
        e.dust_canvas_cursor(geometry, Some(target), false),
        egui::CursorIcon::Crosshair
    );
    e.cancel_dust_mask();
    e.begin_dust_donor_drag(geometry, donor);
    assert!(e.dust_donor_dragging());
    assert_eq!(
        e.dust_canvas_cursor(geometry, Some(target), true),
        egui::CursorIcon::Grabbing
    );
    assert_eq!(
        e.dust_canvas_cursor(geometry, None, false),
        egui::CursorIcon::Grabbing
    );
    e.end_dust_donor_drag();
    let other = e
        .dust_repairs_mut(source)
        .insert(
            RepairMask::new([80, 50], [3, 3], vec![true; 9]).unwrap(),
            RepairOrigin::Manual,
            [64, 0],
        )
        .unwrap();
    e.select_dust_repair(RepairId(1));
    assert!(e.dust_donor_at(geometry, donor));
    assert_eq!(e.dust_repair_at(geometry, donor), Some(other));
    assert_eq!(
        e.dust_canvas_cursor(geometry, Some(donor), false),
        egui::CursorIcon::PointingHand
    );
    e.set_dust_outlines(false);
    assert_eq!(
        e.dust_canvas_cursor(geometry, Some(target), false),
        egui::CursorIcon::Crosshair
    );
}

#[test]
fn repair_outline_fast_rejection_keeps_exact_hits_under_rotation_and_zoom() {
    let mut e = editor();
    let support = RepairMask::new(
        [50, 50],
        [7, 5],
        (0..35)
            .map(|i| i % 7 == 0 || i % 7 == 6 || i / 7 == 0 || i / 7 == 4)
            .collect(),
    )
    .unwrap();
    for turns in [
        QuarterTurns::Zero,
        QuarterTurns::One,
        QuarterTurns::Two,
        QuarterTurns::Three,
    ] {
        let composition = Composition::with_crop(
            e.document.visit.source.ready.as_ref().unwrap().area(),
            Orientation {
                turns,
                ..Default::default()
            },
            Orientation {
                flip_horizontal: true,
                flip_vertical: false,
                ..Default::default()
            },
            Some(Crop {
                center: [110., 95.],
                size: [160, 120],
                angle: 0.17,
            }),
        )
        .unwrap();
        for zoom in [None, Some(2.)] {
            e.document.visit.viewport.zoom = zoom;
            let geometry = e.document.visit.viewport.layout_composition(
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.)),
                composition,
                1.,
            );
            let segments = mask_boundary_segments(&support);
            for point in segments
                .iter()
                .flat_map(|segment| segment.iter())
                .map(|p| screen_source_point(geometry, *p))
            {
                for delta in [
                    egui::Vec2::ZERO,
                    egui::vec2(7.9, 0.),
                    egui::vec2(-7.9, 0.),
                    egui::vec2(0., 7.9),
                    egui::vec2(0., -7.9),
                    egui::vec2(30., 30.),
                ] {
                    let point = point + delta;
                    let exact = segments.iter().any(|segment| {
                        distance_to_segment(
                            point,
                            screen_source_point(geometry, segment[0]),
                            screen_source_point(geometry, segment[1]),
                        ) <= 8.
                    });
                    assert_eq!(repair_outline_hit(geometry, &support, point), exact);
                }
            }
        }
    }
}

#[test]
fn film_and_grade_edits_preserve_authored_repairs_without_preparing_pixels() {
    let e = editor();
    crate::application::test_support::with_application(e, |app| {
        app.enter(|e, _cx| {
            let source = e.document.visit.current_source.unwrap();
            let repairs = e.document.accepted().dust_repairs(source).unwrap().clone();
            e.edit_adjustment_layers(|layers| {
                layers
                    .edit(layers.records()[0].id, |layer| layer.grade.exposure = 16.)
                    .unwrap();
                Ok(())
            })
            .unwrap();
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .source(source)
                    .unwrap()
                    .adjustment_layers
                    .as_ref()
                    .unwrap()
                    .records()[0]
                    .adjustment
                    .grade
                    .exposure,
                16.
            );
            let mut edit = e.edit_project("Rendering settings").unwrap();
            edit.update(|project| project.rendering.grain = GrainPreset::ThirtyFiveMm.settings())
                .unwrap();
            e.commit_project(edit).unwrap();
            assert!(e.document.accepted().project.rendering.grain.enabled);
            assert_eq!(
                e.document.accepted().dust_repairs(source).unwrap(),
                &repairs
            );
            assert_eq!(e.document.photograph().unwrap().repairs, repairs.repairs());
        });
    });
}

#[test]
fn photo_widget_accepts_exposure_edits_without_discarding_authored_repairs() {
    for gamma in [
        crate::processing::DEFAULT_GAMMA,
        crate::processing::MIN_GAMMA,
    ] {
        let e = editor();
        crate::application::test_support::with_application(e, |app| {
            app.enter(|e, cx| {
                e.set_gamma(gamma);
                let source = e.document.visit.current_source.unwrap();
                let repair = e
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()[0]
                    .clone();
                for section in ["photo-white-balance", "photo-contrast", "photo-saturation"] {
                    e.preferences.sections.insert(section.into(), false);
                }
                let ctx = egui::Context::default();
                for _ in 0..4 {
                    frame(e, &ctx, vec![], cx);
                }
                let labels = frame(e, &ctx, vec![], cx);
                let heading = labels.iter().find(|(s, _)| s == "Exposure").unwrap().1;
                let point = labels
                    .iter()
                    .filter(|(s, r)| {
                        s == "0.00" && r.top() >= heading.top() && r.left() >= heading.left()
                    })
                    .min_by(|(_, a), (_, b)| a.top().total_cmp(&b.top()))
                    .unwrap()
                    .1
                    .center();
                for pressed in [true, false] {
                    frame(
                        e,
                        &ctx,
                        vec![
                            egui::Event::PointerMoved(point),
                            egui::Event::PointerButton {
                                pos: point,
                                button: egui::PointerButton::Primary,
                                pressed,
                                modifiers: egui::Modifiers::NONE,
                            },
                        ],
                        cx,
                    );
                }
                assert!(ctx.text_edit_focused());
                frame(
                    e,
                    &ctx,
                    vec![
                        egui::Event::Text("16".into()),
                        egui::Event::Key {
                            key: egui::Key::Enter,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                    cx,
                );
                assert_eq!(e.photo_settings().exposure, 16.);
                assert!(!e.status.get().contains("rejected:"), "{}", e.status);
                assert_eq!(
                    e.document
                        .accepted()
                        .dust_repairs(source)
                        .unwrap()
                        .repairs(),
                    &[repair]
                );
            });
        });
    }
}

#[test]
fn disconnected_supports_share_the_stored_translation_before_evaluation_and_after_drag() {
    let mut e = editor();
    let source = e.document.visit.current_source.unwrap();
    let support = RepairMask::new(
        [50, 50],
        [31, 3],
        (0..93).map(|i| i % 31 < 3 || i % 31 >= 28).collect(),
    )
    .unwrap();
    e.dust_repairs_mut(source)
        .set_mask(RepairId(1), support.clone())
        .unwrap();
    e.dust_repairs_mut(source)
        .set_offset(RepairId(1), [64, 0])
        .unwrap();
    e.begin_dust_cleanup();
    assert_eq!(e.dust_render_state(), "Repairs pending");
    let regions = e.dust_donor_regions();
    let presented = regions
        .iter()
        .flat_map(|region| region.mask.selected_points())
        .collect::<BTreeSet<_>>();
    assert_eq!(presented, support.selected_points().collect());
    let composition = Composition::new(
        e.document.visit.source.ready.as_ref().unwrap().area(),
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let geometry = e.document.visit.viewport.layout_composition(
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(864., 576.)),
        composition,
        1.,
    );
    for region in &regions {
        assert_eq!(region.donor.x as i32 - region.target.x as i32, 64);
        assert_eq!(region.donor.y, region.target.y);
    }
    let point = screen_source_point(geometry, [143., 51.]);
    let hit = e.dust_donor_hit(geometry, point).unwrap();
    assert!(hit.mask.contains([78, 50]));
    e.begin_dust_donor_drag(geometry, point);
    assert_eq!(e.dust_session().unwrap().donor().unwrap().offset, [64, 0]);
    e.drag_dust_donor(geometry, screen_source_point(geometry, [145., 52.]));
    e.end_dust_donor_drag();
    assert_eq!(
        e.document
            .accepted()
            .dust_repairs(source)
            .unwrap()
            .repairs()[0]
            .offset,
        [66, 1]
    );
}

#[test]
fn repair_identity_excludes_roll_photo_grades_but_tracks_negative_interpretation() {
    let mut e = editor();
    let before = e.dust_signature().unwrap();
    e.document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 1.2;
    e.document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .wb = Balance {
        warmth: 0.1,
        tint: -0.1,
    };
    e.set_test_photo_settings(|photo| {
        *photo = GradeSettings {
            exposure: 0.5,
            wb: Balance {
                warmth: -0.1,
                tint: 0.1,
            },
            tone: crate::grade::ToneSettings {
                contrast: 1.2,
                ..Default::default()
            },
            saturation: crate::grade::SaturationSettings {
                amount: 0.7,
                ..Default::default()
            },
        }
    });
    e.document.set_target(OutputTarget::Srgb);
    e.document.visit.viewport.zoom = Some(2.);
    assert_eq!(e.dust_signature().as_ref(), Some(&before));
    e.set_gamma(0.8);
    assert_ne!(e.dust_signature().as_ref(), Some(&before));
    e.set_gamma(crate::processing::DEFAULT_GAMMA);
    assert_eq!(e.dust_signature().as_ref(), Some(&before));
    let mut balance = e.gamma_balance();
    balance.warmth = 0.05;
    e.set_balance(balance);
    assert_ne!(e.dust_signature(), Some(before));
}

#[test]
fn input_keeps_repair_instructions_and_new_retires_them() {
    for switch_first in [false, true] {
        crate::application::test_support::with_application(editor(), |app| {
            let source = app.read(|e| e.document.visit.current_source.unwrap());
            if switch_first {
                app.enter(|e, cx| {
                    e.request_input(crate::processing::InputSettings::Digital {}, cx);
                    if e.dialogs.is_open() {
                        e.dialogs.answer_for_test("Switch stage");
                    }
                });
                app.run_until(std::time::Duration::from_secs(5), |e| {
                    e.document.input_change.is_none()
                });
                app.read(|e| {
                    assert_eq!(
                        e.document.accepted().project.input,
                        crate::processing::InputSettings::Digital {}
                    );
                    assert_eq!(
                        e.document
                            .accepted()
                            .dust_repairs(source)
                            .unwrap()
                            .repairs()
                            .len(),
                        1
                    );
                });
            }
            app.update(|e| {
                e.new_project();
                assert!(e.document.accepted().dust_repairs(source).is_none());
                assert!(
                    e.document
                        .visit
                        .preview
                        .working
                        .completed_capture()
                        .is_none()
                );
            });
        });
    }
}
