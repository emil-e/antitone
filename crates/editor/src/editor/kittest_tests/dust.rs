use super::*;
mod find;
mod latency;

use crate::{dust_repair::RepairId, editor::history::Direction};

mod persistence;

fn click(h: &mut Harness<'_, Editor>, p: egui::Pos2, modifiers: egui::Modifiers) {
    let at = h.read(|editor| editor.canvas_frame.layout.unwrap().0.screen_point(p));
    h.hover_at(at);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        });
    }
    h.step();
}

fn brush_ring_at(h: &Harness<'_, Editor>, point: egui::Pos2) -> bool {
    h.output().shapes.iter().any(|shape| {
        matches!(
            &shape.shape,
            egui::Shape::Circle(circle)
                if circle.center.distance(point) < 0.01
                    && circle.fill == egui::Color32::TRANSPARENT
                    && circle.stroke.width == 1.5
        )
    })
}

fn ready(h: &mut Harness<'_, Editor>, count: usize) {
    wait_for(h, |e| {
        !e.dust_search_pending()
            && e.dust_signature()
                .is_some_and(|_| e.dust_images().len() == count)
            && e.document.visit.preview.working.idle()
    });
}

fn pixels(e: &Editor, source: SourceId, id: RepairId) -> usize {
    e.document
        .accepted()
        .dust_repairs(source)
        .unwrap()
        .repairs()
        .iter()
        .find(|r| r.id == id)
        .unwrap()
        .mask
        .selected_points()
        .count()
}

fn key(h: &mut Harness<'_, Editor>, key: egui::Key) {
    for pressed in [true, false] {
        h.event(egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
    }
}

#[test]
fn dust_drawer_shows_the_first_step_while_viewer_help_leads_with_tool_gestures() {
    tools::calibrated_harness(|mut h| {
        set_layout(&mut h, egui::vec2(800., 600.), 270.);
        let before = h.read(|editor| editor.document.accepted().project.clone());
        let role = egui::accesskit::Role::Button;
        h.get_by_role_and_label(role, "Dust repair").click();
        h.step();
        h.try_run_realtime().unwrap();
        h.read(|editor| assert!(editor.dusting()));
        let text_positions = |h: &Harness<'_, Editor>, text: &str| {
            h.output()
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Text(shape) if shape.galley.job.text.contains(text) => {
                        Some(shape.pos)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let modifier = "Shift-drag adds to the selected mask";
        assert!(!text_positions(&h, "Draw over a blemish.").is_empty());
        assert!(text_positions(&h, modifier).is_empty());

        h.get_by_role_and_label(role, "Viewer help").click();
        h.run();
        assert!(egui::Popup::is_any_open(&h.ctx));
        let gestures = text_positions(&h, modifier)[0];
        let title = text_positions(&h, "Dust repair")
            .into_iter()
            .find(|position| (position.x - gestures.x).abs() <= 1.)
            .expect("active tool heading in the same column as its gestures");
        let navigation = text_positions(&h, "Viewer navigation")[0];
        assert!(title.y < gestures.y && gestures.y < navigation.y);
        assert!(!text_positions(&h, "Scroll changes brush size").is_empty());
        assert!(text_positions(&h, "Zoomed drag pans").is_empty());
        h.event(egui::Event::PointerGone);
        h.step();
        save_capture(&h.render().unwrap(), "viewer-help-dust-narrow");

        key(&mut h, egui::Key::Escape);
        assert!(!egui::Popup::is_any_open(&h.ctx));
        h.read(|editor| {
            assert!(editor.dusting(), "closing help does not exit the tool");
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

#[test]
fn brush_size_accepts_typed_pixels_without_finishing_dust_repair() {
    tools::calibrated_harness(|mut h| {
        let before = h.read(|editor| editor.document.accepted().project.clone());
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        workflow::enter_numeric(&mut h, "Brush size", "31");
        h.read(|editor| {
            assert_eq!(editor.document.visit.dust.brush_size, 31);
            assert!(editor.dusting());
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

#[test]
fn neighboring_dust_strokes_across_tabs_keep_full_masks_and_undo_separately() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        h.update(|e| e.document.visit.dust.brush_size = 24);
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        let source = h.read(|e| e.document.visit.current_source.unwrap());
        let first = h.read(|e| {
            e.document
                .accepted()
                .dust_repairs(source)
                .unwrap()
                .repairs()[0]
                .clone()
        });
        stage(&mut h, "Rendering");
        h.read(|e| assert!(e.dusting()));
        h.get_by_role_and_label(egui::accesskit::Role::Slider, "Brush size");
        click(&mut h, egui::pos2(114., 32.), egui::Modifiers::NONE);
        ready(&mut h, 2);
        h.read(|e| {
            let document = e.document.accepted();
            let repairs = document.dust_repairs(source).unwrap().repairs();
            assert_eq!(repairs[0], first);
            assert!(repairs[1].mask.intersects(&first.mask));
            assert_ne!(repairs[1].id, first.id);
        });
        h.enter(|e, cx| e.restore_history(Direction::Undo, cx));
        ready(&mut h, 1);
        h.read(|e| {
            assert_eq!(
                e.document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs(),
                &[first]
            )
        });
    });
}

#[test]
fn delete_targets_the_focused_canvas_or_filmstrip() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        let (source, name) = h.read(|editor| {
            let id = editor.document.visit.current_source.unwrap();
            let path = editor.document.accepted().source_path(id).unwrap();
            (id, path.file_name().unwrap().to_string_lossy().into_owned())
        });
        let point = egui::pos2(96., 32.);
        click(&mut h, point, egui::Modifiers::NONE);
        ready(&mut h, 1);
        click(&mut h, point, egui::Modifiers::NONE);
        let repair = h.read(|editor| editor.selected_dust_repair().unwrap());

        h.get_by_label(&name).click();
        h.step();
        assert!(h.get_by_label(&name).is_focused());
        key(&mut h, egui::Key::Delete);
        h.get_by_label("Remove photos");
        key(&mut h, egui::Key::Escape);
        h.read(|editor| {
            assert!(editor.dusting());
            assert!(!editor.dialogs.is_open());
            assert_eq!(editor.selected_dust_repair(), Some(repair));
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()
                    .len(),
                1
            );
        });

        click(&mut h, point, egui::Modifiers::NONE);
        key(&mut h, egui::Key::Backspace);
        h.read(|editor| {
            assert!(!editor.dialogs.is_open());
            let document = editor.document.accepted();
            let photo = document.project.source(source).unwrap();
            assert!(photo.repairs.repairs().is_empty());
        });
    });
}

#[test]
fn exposure_precision_drag_owns_the_cursor_over_the_dust_canvas() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        let role = egui::accesskit::Role::Slider;
        if h.query_by_role_and_label(role, "Exposure").is_none() {
            let button = egui::accesskit::Role::Button;
            scroll_to_control(&mut h, button, "Exposure");
            h.get_by_role_and_label(button, "Exposure").click();
        }
        scroll_to_control(&mut h, role, "Exposure");
        wait_for(&mut h, |editor| {
            editor.document.visit.preview.working.idle() && editor.dusting()
        });
        let slider = h.get_by_role_and_label(role, "Exposure").rect();
        let image = h.read(|editor| editor.canvas_frame.layout.unwrap().0.image);
        let initial = h.read(|editor| editor.photo_settings().exposure);
        let start = slider.left_center() + egui::vec2(slider.width() / 4., 0.);
        let end = image.right_center() - egui::vec2(20., 0.);
        let modifiers = egui::Modifiers::SHIFT;

        h.event(egui::Event::ModifiersChanged(modifiers));
        h.hover_at(end);
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Crosshair
        );
        assert!(brush_ring_at(&h, end));

        h.hover_at(start);
        h.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers,
        });
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::None
        );
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, initial));

        h.hover_at(end);
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::None
        );
        assert!(!brush_ring_at(&h, end));
        let adjusted = h.read(|editor| editor.photo_settings().exposure);
        assert!(adjusted < initial && adjusted > -3.);

        h.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers,
        });
        h.step();
        assert_ne!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::None
        );
        h.read(|editor| assert_eq!(editor.photo_settings().exposure, adjusted));
    });
}

#[test]
fn dust_direct_cleanup_keeps_heals_and_source_routing_coherent_through_edits() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        h.try_run_realtime().unwrap();
        let source = h.read(|editor| editor.document.visit.current_source.unwrap());
        let project = h.read(|editor| editor.document.accepted().project.clone());
        h.read(|editor| assert!(editor.document.dirty()));
        h.read(|editor| assert!(editor.dusting()));
        h.read(|editor| assert!(editor.test_pick().is_none()));
        assert!(
            h.get_by_label("Reset dust repairs")
                .accesskit_node()
                .is_disabled()
        );
        let view = h.read(|editor| editor.document.visit.viewport);
        let diameter = h.read(|editor| editor.document.visit.dust.brush_size);
        let hover = h.read(|editor| editor.canvas_frame.layout.unwrap().0.image.center());
        h.hover_at(hover);
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0., 24.),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        });
        for _ in 0..4 {
            h.step();
            h.read(|editor| assert_eq!(editor.document.visit.viewport, view));
        }
        h.read(|editor| assert!(editor.document.visit.dust.brush_size > diameter));
        wait_for(&mut h, |editor| {
            editor.document.visit.preview.working.idle()
        });
        let developed = h.read(|e| {
            e.document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .developed
                .clone()
        });
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        let sig = h.read(|editor| editor.dust_signature().unwrap());
        let first = h.read(|editor| editor.dust_images()[0].clone());
        let initial = h.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .regional()
                .unwrap()
                .clone()
        });
        assert!(initial.matches_camera(&developed));
        let layout = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
        let target = layout.screen_point(egui::pos2(96., 32.));
        h.hover_at(target);
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::PointingHand
        );
        assert!(!brush_ring_at(&h, target));
        for modifiers in [egui::Modifiers::SHIFT, egui::Modifiers::ALT] {
            h.event(egui::Event::ModifiersChanged(modifiers));
            h.hover_at(target);
            h.step();
            assert_eq!(
                h.output().platform_output.cursor_icon,
                egui::CursorIcon::Crosshair
            );
            assert!(brush_ring_at(&h, target));
        }
        h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::PointingHand
        );
        h.event(egui::Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Grab
        );
        assert!(!brush_ring_at(&h, target));
        h.event(egui::Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::PointingHand
        );
        let empty = layout.screen_point(egui::pos2(180., 130.));
        h.read(|editor| {
            assert!(
                editor.dust_repair_at(layout, empty).is_none()
                    && !editor.dust_donor_at(layout, empty)
            )
        });
        h.hover_at(empty);
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Crosshair
        );
        assert!(brush_ring_at(&h, empty));
        h.read(|editor| assert_ne!(editor.document.accepted().project, project));
        h.read(|editor| assert!(editor.document.dirty()));
        h.read(|editor| assert!(editor.test_pick().is_none()));
        h.update(|editor| {
            editor
                .document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 0.3
        });
        h.update(|editor| {
            editor
                .document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .wb = Balance {
                warmth: 0.03,
                tint: -0.02,
            }
        });
        h.update(|editor| editor.set_test_photo_settings(|photo| photo.exposure = 0.7));
        h.update(|editor| editor.set_test_photo_settings(|photo| photo.tone.contrast = 1.1));
        h.update(|editor| editor.set_test_photo_settings(|photo| photo.saturation.amount = 0.8));
        h.step();
        ready(&mut h, 1);
        h.read(|editor| assert_eq!(editor.dust_signature().as_ref(), Some(&sig)));
        h.read(|editor| assert!(first.same_definition(&editor.dust_images()[0])));
        h.read(|editor| {
            let shown = editor.document.visit.preview.working.regional().unwrap();
            assert!(same_detail(editor, shown, &initial));
            assert_ne!(
                shown.capture().recipe().unwrap().baseline,
                initial.capture().recipe().unwrap().baseline
            );
            assert_eq!(
                shown.capture().recipe().unwrap().repairs,
                initial.capture().recipe().unwrap().repairs
            );
        });
        let viewport = h.read(|editor| editor.document.visit.viewport);
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        h.read(|editor| assert_eq!(editor.selected_dust_repair(), Some(RepairId(1))));
        h.read(|editor| assert_eq!(editor.document.visit.viewport, viewport));
        h.read(|editor| assert!(editor.test_pick().is_none()));
        h.update(|editor| editor.document.visit.dust.brush_size = 2);
        let before = h.read(|editor| pixels(editor, source, RepairId(1)));
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::ALT);
        ready(&mut h, 1);
        h.read(|editor| assert!(pixels(editor, source, RepairId(1)) < before));
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::SHIFT);
        ready(&mut h, 1);
        h.read(|editor| assert_eq!(pixels(editor, source, RepairId(1)), before));
        let regions = h.read(|editor| editor.dust_donor_regions());
        let (target, donor) = (regions[0].target, regions[0].donor);
        let offset = [
            donor.x as i32 - target.x as i32,
            donor.y as i32 - target.y as i32,
        ];
        let point = h.read(|editor| {
            editor
                .document
                .accepted()
                .dust_repairs(source)
                .unwrap()
                .repairs()[0]
                .mask
                .selected_points()
                .next()
                .unwrap()
        });
        let start = egui::pos2(
            point[0] as f32 + offset[0] as f32 + 0.5,
            point[1] as f32 + offset[1] as f32 + 0.5,
        );
        let layout = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
        let desired = [50, 50];
        drag(
            &mut h,
            layout.screen_point(start),
            layout.screen_point(
                start
                    + egui::vec2(
                        (desired[0] - offset[0]) as f32,
                        (desired[1] - offset[1]) as f32,
                    ),
            ),
        );
        h.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()[0]
                    .offset,
                desired
            )
        });
        ready(&mut h, 1);
        let region = h.read(|editor| editor.dust_donor_regions().remove(0));
        let selected = region.mask.selected_points().next().unwrap();
        let donor = h.read(|editor| {
            editor
                .canvas_frame
                .layout
                .unwrap()
                .0
                .screen_point(egui::pos2(
                    selected[0] as f32 + desired[0] as f32 + 0.5,
                    selected[1] as f32 + desired[1] as f32 + 0.5,
                ))
        });
        h.hover_at(donor);
        h.step();
        assert_eq!(
            h.output().platform_output.cursor_icon,
            egui::CursorIcon::Grab
        );
        assert!(!brush_ring_at(&h, donor));
        let same = h.read(|editor| editor.dust_images()[0].clone());
        click(&mut h, egui::pos2(32., 96.), egui::Modifiers::NONE);
        ready(&mut h, 2);
        h.read(|editor| assert!(same.same_definition(&editor.dust_images()[0])));
        h.read(|e| {
            assert!(Arc::ptr_eq(
                &e.document.visit.source.ready.as_ref().unwrap().developed,
                &developed
            ))
        });
        h.read(|editor| {
            let shown = editor.document.visit.preview.working.regional().unwrap();
            assert!(shown.matches_camera(&developed));
            assert_eq!(shown.capture().recipe().unwrap().repairs.len(), 2);
            assert_eq!(initial.capture().recipe().unwrap().repairs.len(), 1);
        });
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        h.read(|editor| assert_eq!(editor.selected_dust_repair(), Some(RepairId(1))));
        key(&mut h, egui::Key::Delete);
        h.read(|editor| assert!(!editor.dialogs.is_open()));
        h.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()
                    .len(),
                1
            )
        });
        ready(&mut h, 1);
        let remaining = h.read(|editor| editor.dust_images()[0].clone());
        h.get_by_label("100%").click();
        h.step();
        ready(&mut h, 1);
        h.read(|editor| assert!(remaining.same_definition(&editor.dust_images()[0])));
        let view = h.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .displayed
                .as_ref()
                .unwrap()
                .clone()
        });
        let scope_binding = h.read(|editor| editor.scope_request().unwrap());
        let scope = scope_binding.view().clone();
        assert!(Arc::ptr_eq(&scope, &view));
        h.update(|editor| editor.set_gamma(0.8));
        h.step();
        h.read(|editor| assert_ne!(editor.dust_signature(), Some(sig)));
        h.read(|editor| {
            assert!(
                editor
                    .dust_images()
                    .iter()
                    .all(|image| !remaining.same_definition(image))
            )
        });
        ready(&mut h, 1);
        h.read(|editor| assert!(!remaining.same_definition(&editor.dust_images()[0])));
        h.get_by_label("Reset dust repairs").click();
        h.step();
        h.read(|editor| assert!(editor.document.accepted().dust_repairs(source).is_none()));
        ready(&mut h, 0);
        h.get_by_label("Done").click();
        h.step();
        h.read(|editor| assert!(!editor.dusting()));
        h.read(|editor| assert!(!editor.dust_outlines()));
    });
}

#[test]
fn accepted_repairs_remain_in_the_painted_image_after_crop_replaces_dust() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        let evaluated = h.read(|e| e.dust_images()[0].clone());
        let before = h.read(|e| e.document.accepted().project.clone());
        let history = h.read(|e| e.history_label(Direction::Undo));
        for phase in ["dust-tool", "dust-replaced-by-crop", "dust-closed-normal"] {
            if phase == "dust-replaced-by-crop" {
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
                    .click();
                h.step();
            } else if phase == "dust-closed-normal" {
                h.get_by_label("Cancel").click();
                h.step();
            }
            ready(&mut h, 1);
            h.try_run_realtime().unwrap();
            let canvas = h.read(|e| {
                assert_eq!(e.dusting(), phase == "dust-tool");
                assert_eq!(e.cropping(), phase == "dust-replaced-by-crop");
                assert_eq!(e.document.accepted().project, before);
                assert_eq!(e.history_label(Direction::Undo), history);
                let view = e.document.visit.preview.working.displayed.as_ref().unwrap();
                let repairs = &view.capture().recipe().unwrap().repairs;
                assert_eq!(repairs.len(), 1);
                assert_eq!(&repairs[0].mask, evaluated.mask());
                assert!(
                    view.matches_camera(&e.document.visit.source.ready.as_ref().unwrap().developed)
                );
                assert!(Arc::ptr_eq(
                    e.canvas_frame.displayed.as_ref().unwrap().view(),
                    view
                ));
                assert!(e.document.visit.preview.fallback.demand().is_none());
                assert!(
                    e.dust_images()[0].same_definition(&evaluated),
                    "tool replacement preserves the healing calculation"
                );
                e.canvas_frame.layout.unwrap().0.canvas
            });
            assert!(
                h.output().shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Callback(callback)
                    if canvas.contains(callback.rect.center()))
                }),
                "the repaired canvas image was not painted in {phase}"
            );
            if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
                h.event(egui::Event::PointerGone);
                h.step();
            }
            save_capture(&h.render().unwrap(), phase);
        }
    });
}

#[test]
fn source_view_keeps_dust_identity_and_done_available_without_applying_repairs() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        ready(&mut h, 0);
        let (before, history) = h.read(|editor| {
            (
                editor.document.accepted().project.clone(),
                editor.history_label(Direction::Undo),
            )
        });
        h.update(|editor| editor.document.source = true);
        wait_for(&mut h, |editor| {
            editor
                .canvas_frame
                .displayed
                .as_ref()
                .is_some_and(|painted| painted.view().capture().is_inspection())
        });
        h.read(|editor| assert!(editor.dusting()));
        let identity = h.get_by_label("Active tool: Dust repair").rect();
        let done = h.get_by_role_and_label(egui::accesskit::Role::Button, "Done");
        assert!(!done.accesskit_node().is_disabled());
        assert!(h.ctx.content_rect().contains_rect(identity));
        save_capture(&h.render().unwrap(), "dust-source-footer-offscreen");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Done")
            .click();
        h.step();
        h.read(|editor| {
            assert!(!editor.dusting());
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(Direction::Undo), history);
        });
    });
}

#[test]
fn fullscreen_adds_dust_repairs_and_keeps_them_after_exit_and_done() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
            .scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.try_run_realtime().unwrap();
        let drawer = h.get_by_label("Active tool: Dust repair").rect();
        let brush = h
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Brush size")
            .rect();
        assert!(brush.top() > drawer.bottom() && brush.bottom() < h.ctx.content_rect().bottom());
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        let source = h.read(|editor| editor.document.visit.current_source.unwrap());
        let first = h.read(|editor| {
            editor
                .document
                .accepted()
                .dust_repairs(source)
                .unwrap()
                .repairs()[0]
                .clone()
        });
        let (project, history, viewport) = h.read(|editor| {
            (
                editor.document.accepted().project.clone(),
                editor.history_label(Direction::Undo).map(str::to_owned),
                editor.document.visit.viewport,
            )
        });
        for source_view in [true, false] {
            assert!(!h.get_by_label("View source").accesskit_node().is_disabled());
            h.get_by_label("View source").click();
            h.step();
            wait_for(&mut h, |editor| {
                editor.document.visit.preview.working.idle()
                    && editor
                        .canvas_frame
                        .displayed
                        .as_ref()
                        .is_some_and(|painted| {
                            painted.view().capture().is_inspection() == source_view
                        })
            });
            h.read(|editor| {
                assert_eq!(editor.document.source, source_view);
                assert!(editor.dusting());
                assert_eq!(editor.document.accepted().project, project);
                assert_eq!(editor.history_label(Direction::Undo), history.as_deref());
                assert_eq!(editor.document.visit.viewport, viewport);
                let document = editor.document.accepted();
                let repairs = document.dust_repairs(source).unwrap().repairs();
                assert_eq!(repairs.len(), 1);
                assert_eq!(repairs[0], first);
            });
        }
        ready(&mut h, 1);
        key(&mut h, egui::Key::F);
        h.read(|editor| assert!(editor.fullscreen.is_some()));
        let brush = h.read(|editor| editor.document.visit.dust.brush_size);
        click(&mut h, egui::pos2(32., 96.), egui::Modifiers::NONE);
        ready(&mut h, 2);
        h.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()
                    .len(),
                2
            );
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()[0],
                first
            );
            assert_eq!(editor.document.visit.dust.brush_size, brush);
        });
        let project = h.read(|editor| editor.document.accepted().project.clone());
        key(&mut h, egui::Key::F);
        h.update(|editor| editor.fullscreen_changed(false));
        h.step();
        h.read(|editor| assert!(editor.fullscreen.is_none()));
        h.read(|editor| assert!(editor.dusting()));
        h.read(|editor| assert_eq!(editor.document.accepted().project, project));
        h.get_by_label("Done").click();
        h.step();
        let stored =
            h.read(|editor| serde_json::to_value(&editor.document.accepted().project).unwrap());
        assert_eq!(stored, serde_json::to_value(&project).unwrap());
        ready(&mut h, 2);
        assert!(
            !h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "Single photo")
                .accesskit_node()
                .is_disabled()
        );
    });
}

#[test]
fn navigating_back_to_a_repaired_photo_keeps_inactive_dust_artwork_hidden() {
    let directory = tempfile::tempdir().unwrap();
    let other = directory.path().join("other.dng");
    std::fs::copy(fixture("patches.dng"), &other).unwrap();
    let artwork = |h: &Harness<'_, Editor>| {
        let context = egui::Context::default();
        ui::configure_fonts(&context);
        let mut canvas = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(h.ctx.content_rect()),
                ..Default::default()
            },
            |ui| {
                h.enter(|editor, cx| {
                    let layout = editor.canvas_frame.layout.unwrap().0;
                    let response = ui.interact(
                        layout.canvas,
                        ui.id().with("artwork-probe"),
                        egui::Sense::hover(),
                    );
                    canvas = editor
                        .hosted_viewer(ui, &response, None, false, cx)
                        .map(|layout| layout.canvas);
                })
            },
        );
        output.textures_delta.clear();
        output.shapes.iter().any(|shape| {
            canvas.is_some_and(|canvas| shape.clip_rect == canvas)
                && matches!(shape.shape, egui::Shape::LineSegment { .. })
        })
    };
    tools::calibrated_harness(|mut h| {
        h.enter(|editor, cx| editor.add_raws(vec![other], cx));
        wait_opened_photo(&mut h);
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        let source = h.read(|editor| editor.document.visit.current_source.unwrap());
        assert!(
            artwork(&h),
            "the control must contain visible repair artwork while Dust is active"
        );
        h.get_by_label("Done").click();
        h.step();
        assert!(!artwork(&h));
        h.get_by_label("other.dng").click();
        h.step();
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.visit.current_source != Some(source)
        });
        h.get_by_label("patches.dng").click();
        h.step();
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.visit.current_source == Some(source)
        });
        ready(&mut h, 1);
        h.read(|editor| {
            assert!(!editor.dusting());
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()
                    .len(),
                1
            );
        });
        assert!(
            !artwork(&h),
            "visit replacement restored repair overlays without entering Dust"
        );
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        assert!(
            artwork(&h),
            "entering Dust must expose the retained repair again"
        );
    });
}
