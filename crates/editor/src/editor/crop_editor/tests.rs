use super::*;
use crate::{
    application::UiContext,
    editor::{DocumentScope, Editor, history},
    geometry::Orientation,
    raw::Rect,
};

fn handles(image: egui::Rect) -> [(egui::Pos2, [i8; 2]); 8] {
    outline::handles(outline::corners(image))
}

impl DocumentScope {
    fn crop_fixture(&self) -> Rc<RefCell<CropTool>> {
        self.viewer
            .visit
            .crop
            .fixture
            .upgrade()
            .expect("active crop")
    }

    pub(in crate::editor) fn crop_edit(&self) -> Option<CropEdit> {
        Some(self.crop_state()?.borrow().clone())
    }

    pub(in crate::editor) fn crop_state(&self) -> Option<Rc<RefCell<CropEdit>>> {
        Some(
            self.viewer
                .visit
                .crop
                .fixture
                .upgrade()?
                .borrow()
                .edit
                .clone(),
        )
    }

    pub(in crate::editor) fn crop_auto_crop_pending(&self) -> bool {
        self.viewer
            .visit
            .crop
            .fixture
            .upgrade()
            .is_some_and(|crop| {
                crop.borrow()
                    .auto_crop_task
                    .as_ref()
                    .is_some_and(|task| !task.is_finished())
            })
    }

    pub(in crate::editor) fn crop_viewport(&self) -> Viewport {
        self.crop_fixture().borrow().viewport
    }

    pub(in crate::editor) fn with_crop_viewport(&mut self, body: impl FnOnce(&mut Viewport)) {
        body(&mut self.crop_fixture().borrow_mut().viewport);
    }
}

pub(in crate::editor) fn request_auto_crop(
    photo: SourceId,
    editor: &mut Editor,
    cx: &UiContext<'_, Editor>,
) {
    let crop = editor.document.crop_fixture();
    crop.borrow_mut()
        .request_auto_crop(photo, &editor.context(cx));
}

mod resizing;

const AREA: Rect = Rect {
    x: 12,
    y: 7,
    width: 120,
    height: 90,
};
const PATCH: Rect = Rect {
    x: 30,
    y: 20,
    width: 60,
    height: 40,
};

#[test]
fn painting_uses_the_pass_frame_even_after_a_different_draft_has_been_staged() {
    fn paint_pass(h: &mut Harness, layout: CanvasLayout) -> [egui::Pos2; 4] {
        let mut output = h.context.run_ui(
            egui::RawInput {
                screen_rect: Some(layout.canvas),
                ..Default::default()
            },
            |ui| {
                h.editor.document.crop_fixture().borrow().paint(ui, layout);
            },
        );
        output.textures_delta.clear();
        let rings: Vec<[egui::Pos2; 4]> = output
            .shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Mesh(mesh) = &shape.shape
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
            "fixture must discover the crop shade contour"
        );
        rings[0]
    }
    let corners = |layout: CanvasLayout| {
        [
            layout.image.min,
            layout.image.right_top(),
            layout.image.max,
            layout.image.left_bottom(),
        ]
    };
    let mut h = Harness::new(Default::default(), Orientation::default(), None);
    let pass = h.frame(vec![]);
    let next = Crop {
        center: [73., 51.],
        size: [40, 24],
        angle: 0.17,
    };
    next.coverage().unwrap().bounds(AREA).unwrap();
    h.editor
        .document
        .crop_state()
        .unwrap()
        .borrow_mut()
        .install_proposal(next);
    assert_eq!(paint_pass(&mut h, pass), corners(pass));
    let next_pass = h.frame(vec![]);
    assert_ne!(
        next_pass.image, pass.image,
        "the next pass must adopt the staged frame"
    );
    assert_eq!(paint_pass(&mut h, next_pass), corners(next_pass));
}

#[test]
fn crop_canvas_starts_from_the_accepted_crop_then_uses_its_own_draft_and_zoom() {
    use crate::editor::tests::{add_ready_fixture, app_frame, fixture};

    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    editor.started = true;
    *editor.photo_crop_mut() = Some(Crop::from_region(PATCH));
    *editor.photo_orientation_mut() = Orientation {
        turns: crate::geometry::QuarterTurns::One,
        flip_horizontal: true,
        ..Default::default()
    };
    editor.document.view().viewport_mut().zoom = Some(1.75);
    let normal = editor.document.view().viewport();

    editor.begin_crop();
    let context = egui::Context::default();
    app_frame(&mut editor, &context, vec![]);
    let initial = editor.canvas_layout().unwrap().0;
    assert_eq!(initial.composition.crop(), Crop::from_region(PATCH));
    assert_eq!(initial.composition.size(), [PATCH.height, PATCH.width]);
    assert_eq!(initial.composition.handedness(), -1.);

    let changed = Crop {
        size: [42, 28],
        ..Crop::from_region(PATCH)
    };
    editor.document.crop_state().unwrap().borrow_mut().draft = changed;
    editor
        .document
        .with_crop_viewport(|viewport| viewport.zoom = Some(2.5));
    for _ in 0..3 {
        app_frame(&mut editor, &context, vec![]);
        let (layout, density) = editor.canvas_layout().unwrap();
        assert_eq!(layout.composition.crop(), changed);
        assert_eq!(layout.composition.size(), [28, 42]);
        assert_eq!(layout.composition.handedness(), -1.);
        assert_eq!(layout.scale * density, 2.5);
        assert_eq!(editor.document.view().viewport(), normal);
        assert_eq!(editor.photo_crop(), Some(Crop::from_region(PATCH)));
    }
}

#[test]
fn crop_can_accept_its_draft_before_painting() {
    let mut editor = Editor::state();
    crate::editor::tests::add_ready_fixture(&mut editor);

    let source = editor.document.view().id().unwrap();
    let area = editor.document.view().loaded().unwrap().area();
    let draft = Crop {
        size: [area.width / 2, area.height / 2],
        ..Crop::from_region(area)
    };
    editor.begin_crop();
    editor.document.crop_state().unwrap().borrow_mut().draft = draft;
    editor.hosted_action(tool::Action::Primary);
    assert!(!editor.has_hosted_tool());
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .source(source)
            .unwrap()
            .crop,
        Some(draft)
    );
    assert_eq!(editor.history_label(history::Direction::Undo), Some("Crop"));
}

#[test]
fn a_retained_crop_cannot_apply_to_a_later_visit_to_the_same_photo() {
    let mut h = Harness::new(Default::default(), Orientation::default(), None);
    let editor = &mut h.editor;
    let crop = editor.document.crop_fixture();
    let draft = editor.document.crop_edit().unwrap().draft;

    editor.replace_photo_scope(editor.document.view().id());
    editor.document.view().viewport_mut().zoom = Some(2.);
    editor.begin_crop();
    editor.document.crop_state().unwrap().borrow_mut().draft = draft;

    let cx = editor.context(&UiContext::render_only());
    let outcome = tool::Tool::action(&mut *crop.borrow_mut(), tool::Action::Primary, &cx);
    assert!(matches!(outcome, tool::Outcome::Stay));
    assert!(editor.status.get().starts_with("Crop rejected:"));
    assert_eq!(editor.document.view().viewport().zoom, Some(2.));
    assert!(editor.photo_crop().is_none());
    assert_eq!(editor.history_label(history::Direction::Undo), None);

    editor.hosted_action(tool::Action::Primary);
    assert_eq!(editor.photo_crop(), Some(draft));
    assert_eq!(editor.history_label(history::Direction::Undo), Some("Crop"));
}

#[test]
fn photo_scope_drop_discards_crop_navigation_without_copying_it_into_the_next_visit() {
    let mut h = Harness::new(Default::default(), Orientation::default(), None);
    h.editor.document.view().viewport_mut().zoom = Some(3.5);
    let normal = h.editor.document.view().viewport();
    h.frame(vec![]);
    assert_ne!(h.editor.document.crop_viewport(), normal);
    let project = h.editor.document.accepted().project.clone();
    let status = h.editor.status.get();
    h.editor.replace_photo_scope(h.editor.document.view().id());
    assert!(h.editor.document.crop_edit().is_none());
    assert_eq!(h.editor.document.view().viewport(), normal);
    assert!(h.editor.photo_crop().is_none());
    assert_eq!(h.editor.document.accepted().project, project);
    assert_eq!(
        h.editor.status.get(),
        status,
        "owner retirement must not simulate Dismiss"
    );
}

#[test]
fn outside_drag_straightens_about_crop_centre_through_reflections_and_turns() {
    for turns in [
        crate::geometry::QuarterTurns::Zero,
        crate::geometry::QuarterTurns::One,
        crate::geometry::QuarterTurns::Two,
        crate::geometry::QuarterTurns::Three,
    ] {
        for horizontal in [false, true] {
            let mut h = Harness::new(
                turns,
                Orientation {
                    flip_horizontal: horizontal,
                    ..Default::default()
                },
                None,
            );
            let before = h.frame(vec![]);
            let start = before.image.right_center() + egui::vec2(12., 0.);
            let radius = start.x - before.image.center().x;
            let delta = 0.17_f32;
            let end = before.image.center() + egui::vec2(delta.cos(), delta.sin()) * radius;
            h.press(start, true);
            let after = h.frame(vec![egui::Event::PointerMoved(end)]);
            assert_eq!(h.cursor, egui::CursorIcon::Crosshair);
            let draft = h.editor.document.crop_edit().unwrap().draft;
            assert!(
                (draft.angle + f64::from(delta) * before.composition.handedness()).abs() < 2e-7
            );
            assert_eq!(draft.center, Crop::from_region(PATCH).center);
            assert_eq!(draft.size, [PATCH.width, PATCH.height]);
            assert_eq!(after.image, before.image);
            draft.coverage().unwrap().bounds(AREA).unwrap();
            assert!(h.editor.photo_crop().is_none());
            h.press(end, false);
            assert!(h.editor.document.crop_edit().unwrap().drag.is_none());
        }
    }
}

#[test]
fn rotated_resize_stays_frame_aligned_and_move_keeps_coverage_inside_source() {
    let mut h = Harness::new(
        crate::geometry::QuarterTurns::One,
        Orientation::default(),
        None,
    );
    h.editor.document.crop_state().unwrap().borrow_mut().draft =
        Crop::from_region(PATCH).straightened(AREA, 0.31).unwrap();
    let before = h.frame(vec![]);
    assert!(before.canvas.shrink(19.).contains_rect(before.image));
    let marker = egui::pos2((AREA.x + 17) as f32, (AREA.y + 23) as f32);
    let start = before.image.max;
    let end = start - egui::vec2(40., 30.);
    h.press(start, true);
    let after = h.frame(vec![egui::Event::PointerMoved(end)]);
    assert!(after.image.center().distance(before.canvas.center()) < 0.001);
    assert!(after.composition.size()[0] < before.composition.size()[0]);
    assert!(after.composition.size()[1] < before.composition.size()[1]);
    assert_eq!(
        after.composition.crop().angle,
        before.composition.crop().angle
    );
    let draft = h.editor.document.crop_edit().unwrap().draft;
    draft.coverage().unwrap().bounds(AREA).unwrap();
    h.press(end, false);
    let layout = h.frame(vec![]);
    assert_eq!(layout.scale, before.scale);
    assert!((layout.scale - after.scale).abs() < 0.001);
    assert!(layout.image.min.distance(after.image.min) < 0.001);
    assert!(layout.image.max.distance(after.image.max) < 0.001);
    assert!(
        layout
            .screen_point(marker)
            .distance(after.screen_point(marker))
            < 0.001
    );
    h.press(layout.image.center(), true);
    h.frame(vec![egui::Event::PointerMoved(egui::pos2(-1000., -1000.))]);
    h.editor
        .document
        .crop_edit()
        .unwrap()
        .draft
        .coverage()
        .unwrap()
        .bounds(AREA)
        .unwrap();
}

#[test]
fn resize_continuously_centers_without_zoom_feedback_or_a_release_jump() {
    for turns in [
        crate::geometry::QuarterTurns::Zero,
        crate::geometry::QuarterTurns::One,
        crate::geometry::QuarterTurns::Two,
        crate::geometry::QuarterTurns::Three,
    ] {
        let mut h = Harness::new(turns, Orientation::default(), None);
        let before = h.frame(vec![]);
        assert!(before.canvas.shrink(19.).contains_rect(before.image));
        assert!(before.image.center().distance(before.canvas.center()) < 0.001);
        let start = before.image.max;
        let end = start - egui::vec2(30., 25.);
        h.press(start, true);
        let smaller = h.frame(vec![egui::Event::PointerMoved(end)]);
        assert_eq!(smaller.scale, before.scale);
        assert!(smaller.image.center().distance(before.canvas.center()) < 0.001);
        assert!(smaller.canvas.shrink(19.).contains_rect(smaller.image));
        assert!(smaller.image.max.distance(end) < before.scale * 0.36);
        let draft = smaller.composition.crop();
        for _ in 0..3 {
            let stationary = h.frame(vec![]);
            assert_eq!(
                stationary.composition.crop(),
                draft,
                "the camera must not drive the gesture"
            );
            assert!(stationary.image.min.distance(smaller.image.min) < 0.001);
            assert!(stationary.image.max.distance(smaller.image.max) < 0.001);
        }
        let further = h.frame(vec![egui::Event::PointerMoved(end - egui::vec2(10., 8.))]);
        assert!(further.composition.size()[0] < smaller.composition.size()[0]);
        assert!(further.composition.size()[1] < smaller.composition.size()[1]);
        assert_eq!(further.scale, smaller.scale);
        h.press(end - egui::vec2(10., 8.), false);
        let released = h.frame(vec![]);
        assert!(released.image.min.distance(further.image.min) < 0.001);
        assert!(released.image.max.distance(further.image.max) < 0.001);
        assert_eq!(released.composition.crop(), further.composition.crop());
    }
}

#[test]
fn angle_control_reframing_keeps_magnification_and_screen_pivot() {
    let mut h = Harness::new(
        crate::geometry::QuarterTurns::One,
        Orientation::default(),
        None,
    );
    let before = h.frame(vec![]);
    let crop = before.composition.crop().straightened(AREA, 0.23).unwrap();
    let next = Composition::with_crop(
        AREA,
        h.editor
            .document
            .accepted()
            .project
            .input
            .scan_orientation(),
        h.editor.photo_orientation(),
        Some(crop),
    )
    .unwrap();
    h.editor.document.with_crop_viewport(|viewport| {
        reframe_crop(viewport, before, next, 1., true);
    });
    h.editor.document.crop_state().unwrap().borrow_mut().draft = crop;
    let after = h.frame(vec![]);
    assert_eq!(before.scale, after.scale);
    assert!(before.image.center().distance(after.image.center()) < 0.001);
    assert!(
        after
            .screen_point(egui::pos2(crop.center[0] as f32, crop.center[1] as f32))
            .distance(before.image.center())
            < 0.001
    );
    crop.coverage().unwrap().bounds(AREA).unwrap();
}

#[test]
fn crop_brackets_and_thirds_follow_the_frame_without_changing_geometry() {
    let mut h = Harness::new(
        crate::geometry::QuarterTurns::Zero,
        Orientation::default(),
        None,
    );
    let layout = h.frame(vec![]);
    let thirds: Vec<_> = h
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::LineSegment { points, stroke }
                if stroke.width == 0.5 && stroke.color == egui::Color32::WHITE =>
            {
                Some(*points)
            }
            _ => None,
        })
        .collect();
    assert_eq!(thirds.len(), 4);
    assert_eq!(
        thirds[0],
        [
            egui::pos2(
                egui::lerp(layout.image.x_range(), 1. / 3.),
                layout.image.top()
            ),
            egui::pos2(
                egui::lerp(layout.image.x_range(), 1. / 3.),
                layout.image.bottom()
            )
        ]
    );
    assert!(
        h.shapes.iter().all(
            |s| !matches!(&s.shape,egui::Shape::Rect(rect) if rect.fill==egui::Color32::WHITE)
        )
    );
    let brackets = h
        .shapes
        .iter()
        .filter(|shape| match &shape.shape {
            egui::Shape::LineSegment { stroke, .. } => {
                stroke.width == 2.5 && stroke.color == egui::Color32::WHITE
            }
            _ => false,
        })
        .count();
    assert_eq!(brackets, 12);
    h.press(layout.image.max, true);
    let resized = h.frame(vec![egui::Event::PointerMoved(
        layout.image.max - egui::vec2(40., 30.),
    )]);
    let first = h
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            egui::Shape::LineSegment { points, stroke }
                if stroke.width == 0.5 && stroke.color == egui::Color32::WHITE =>
            {
                Some(*points)
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(
        first,
        [
            egui::pos2(
                egui::lerp(resized.image.x_range(), 1. / 3.),
                resized.image.top()
            ),
            egui::pos2(
                egui::lerp(resized.image.x_range(), 1. / 3.),
                resized.image.bottom()
            )
        ]
    );
    h.press(resized.image.max, false);
    let draft = h.editor.document.crop_edit().unwrap().draft;
    h.editor.document.crop_state().unwrap().borrow_mut().guides = false;
    let no_guides = h.frame(vec![]);
    assert_eq!(no_guides.composition, resized.composition);
    assert_eq!(h.editor.document.crop_edit().unwrap().draft, draft);
    assert!(!h.shapes.iter().any(|shape| match &shape.shape {
        egui::Shape::LineSegment { stroke, .. } => {
            stroke.width == 0.5 && stroke.color == egui::Color32::WHITE
        }
        _ => false,
    }));
}

fn assert_rotation_cursor(h: &Harness, point: egui::Pos2, pivot: egui::Pos2) {
    let expected = ui::icons::rotation_cursor(
        &h.context,
        egui::Id::new("expected-rotation-cursor"),
        (point - pivot).angle() + std::f32::consts::FRAC_PI_2,
    );
    assert_eq!(h.cursor_image.as_ref(), Some(&expected));
}

#[test]
fn rotation_hover_follows_edges_and_corners_without_changing_geometry() {
    let mut h = Harness::new(Default::default(), Orientation::default(), None);
    let before = h.frame(vec![]);
    let draft = h.editor.document.crop_edit().unwrap().draft;
    let cursors = [
        egui::CursorIcon::ResizeNwSe,
        egui::CursorIcon::ResizeNeSw,
        egui::CursorIcon::ResizeNwSe,
        egui::CursorIcon::ResizeNeSw,
        egui::CursorIcon::ResizeHorizontal,
        egui::CursorIcon::ResizeHorizontal,
        egui::CursorIcon::ResizeVertical,
        egui::CursorIcon::ResizeVertical,
    ];
    for ((point, _), cursor) in handles(before.image).into_iter().zip(cursors) {
        h.frame(vec![egui::Event::PointerMoved(point)]);
        assert_eq!(h.cursor, cursor);
        assert!(h.cursor_image.is_none());
    }
    h.frame(vec![egui::Event::PointerMoved(before.image.center())]);
    assert_eq!(h.cursor, egui::CursorIcon::Grab);
    assert!(h.cursor_image.is_none());
    let centre = before.image.center();
    for direction in [
        egui::vec2(1., 0.),
        egui::vec2(0., 1.),
        egui::vec2(-1., 0.),
        egui::vec2(0., -1.),
        egui::vec2(1., 1.),
        egui::vec2(-1., 1.),
        egui::vec2(-1., -1.),
        egui::vec2(1., -1.),
    ] {
        let point = centre + direction * (before.image.size() * 0.5 + egui::Vec2::splat(18.));
        let after = h.frame(vec![egui::Event::PointerMoved(point)]);
        assert_eq!(h.cursor, egui::CursorIcon::Crosshair); // Unsupported-backend fallback only.
        assert_rotation_cursor(&h, point, centre);
        assert_eq!(after.image, before.image);
        assert_eq!(after.composition, before.composition);
        assert_eq!(after.scale, before.scale);
        assert_eq!(h.editor.document.crop_edit().unwrap().draft, draft);
        assert!(h.editor.document.crop_edit().unwrap().drag.is_none());
        assert!(h.editor.photo_crop().is_none());
    }
    // Nearby bearings rotate smoothly instead of using edge/quadrant buckets.
    let point = before.image.right_center() + egui::vec2(18., 3.);
    h.frame(vec![egui::Event::PointerMoved(point)]);
    assert_rotation_cursor(&h, point, centre);
}

#[test]
fn rotation_drag_uses_original_pivot_inside_the_frame_and_releases_to_move_hover() {
    for turns in [
        crate::geometry::QuarterTurns::Zero,
        crate::geometry::QuarterTurns::One,
        crate::geometry::QuarterTurns::Two,
        crate::geometry::QuarterTurns::Three,
    ] {
        for horizontal in [false, true] {
            let mut h = Harness::new(
                turns,
                Orientation {
                    flip_horizontal: horizontal,
                    ..Default::default()
                },
                None,
            );
            let before = h.frame(vec![]);
            let start = before.image.right_center() + egui::vec2(18., 0.);
            let end = before.image.center() + egui::vec2(40., 15.);
            assert!(before.image.contains(end));
            h.press(start, true);
            let after = h.frame(vec![egui::Event::PointerMoved(end)]);
            assert_rotation_cursor(&h, end, before.image.center());
            assert!(matches!(
                h.editor.document.crop_edit().unwrap().drag,
                Some(CropDrag::Straighten { .. })
            ));
            let draft = h.editor.document.crop_edit().unwrap().draft;
            let turn = f64::from(15_f32.atan2(40.));
            assert!((draft.angle + turn * before.composition.handedness()).abs() < 2e-7);
            assert_eq!(draft.center, Crop::from_region(PATCH).center);
            assert_eq!(after.image.center(), before.image.center());
            assert!(h.editor.photo_crop().is_none());
            h.frame(vec![egui::Event::PointerMoved(
                before.canvas.max + egui::vec2(30., 30.),
            )]);
            assert_eq!(h.cursor, egui::CursorIcon::Crosshair);
            assert!(h.cursor_image.is_none());
            h.frame(vec![egui::Event::PointerMoved(end)]);
            assert_rotation_cursor(&h, end, before.image.center());
            assert_eq!(h.editor.document.crop_edit().unwrap().draft, draft);
            h.press(end, false);
            assert_eq!(h.cursor, egui::CursorIcon::Grab);
            assert!(h.cursor_image.is_none());
            h.frame(vec![]);
            assert_eq!(h.cursor, egui::CursorIcon::Grab);
            assert!(h.cursor_image.is_none());
            assert!(h.editor.document.crop_edit().unwrap().drag.is_none());
            assert_eq!(h.editor.document.crop_edit().unwrap().draft, draft);
        }
    }
}

#[test]
fn straightening_release_on_a_handle_restores_the_native_resize_cursor() {
    let mut h = Harness::new(Default::default(), Orientation::default(), None);
    let before = h.frame(vec![]);
    let end = before.image.right_center();
    h.press(end + egui::vec2(18., 0.), true);
    h.frame(vec![egui::Event::PointerMoved(end)]);
    assert_rotation_cursor(&h, end, before.image.center());
    h.press(end, false);
    assert_eq!(h.cursor, egui::CursorIcon::ResizeHorizontal);
    assert!(h.cursor_image.is_none());
    assert!(h.editor.document.crop_edit().unwrap().drag.is_none());
}

#[test]
fn move_and_resize_drags_keep_their_native_cursors_when_crossing_the_frame() {
    for resizing in [false, true] {
        let mut h = Harness::new(Default::default(), Orientation::default(), None);
        let before = h.frame(vec![]);
        let start = if resizing {
            before.image.max
        } else {
            before.image.center()
        };
        let end = before.image.max + egui::vec2(18., 18.);
        h.press(start, true);
        h.frame(vec![egui::Event::PointerMoved(end)]);
        assert_eq!(
            h.cursor,
            if resizing {
                egui::CursorIcon::ResizeNwSe
            } else {
                egui::CursorIcon::Grabbing
            }
        );
        assert!(h.cursor_image.is_none());
        assert!(matches!(
            h.editor.document.crop_edit().unwrap().drag,
            Some(CropDrag::Move { .. } | CropDrag::Resize { .. })
        ));
        let released = h.press(end, false);
        let gap = released.canvas.right() - released.image.right();
        assert!(gap > 9., "fixture needs space beyond the handle hit area");
        let point = released.image.right_center() + egui::vec2((9. + gap) * 0.5, 0.);
        h.frame(vec![egui::Event::PointerMoved(point)]);
        assert_rotation_cursor(&h, point, released.image.center());
    }
}

#[test]
fn release_ends_the_owned_crop_drag_even_when_canvas_input_becomes_disabled() {
    let mut h = Harness::new(Default::default(), Orientation::default(), None);
    let layout = h.frame(vec![]);
    h.press(layout.image.max, true);
    let end = layout.image.max - egui::vec2(25., 18.);
    h.frame(vec![egui::Event::PointerMoved(end)]);
    assert!(h.editor.document.crop_edit().unwrap().drag.is_some());
    h.enabled = false;
    h.press(end, false);
    assert!(h.editor.document.crop_edit().unwrap().drag.is_none());
    h.enabled = true;
    let layout = h.frame(vec![]);
    h.press(layout.image.center(), true);
    h.frame(vec![egui::Event::PointerMoved(
        layout.image.center() + egui::vec2(10., 8.),
    )]);
    assert!(matches!(
        h.editor.document.crop_edit().unwrap().drag,
        Some(CropDrag::Move { .. })
    ));
}

#[test]
fn rotation_cursor_respects_disabled_popup_and_canvas_exit_at_both_scales() {
    for scale in [1., 2.] {
        let mut h = Harness::new(Default::default(), Orientation::default(), None);
        h.context.set_pixels_per_point(scale);
        // Settle egui's pending zoom before fitting the crop to the viewport.
        let mut warmup = h.context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(600., 400.),
                )),
                ..Default::default()
            },
            |_| {},
        );
        warmup.textures_delta.clear();
        let before = h.frame(vec![]);
        let draft = h.editor.document.crop_edit().unwrap().draft;
        for point in [
            before.canvas.min + egui::vec2(2., 2.),
            before.canvas.max - egui::vec2(2., 2.),
        ] {
            h.frame(vec![egui::Event::PointerMoved(point)]);
            assert_rotation_cursor(&h, point, before.image.center());
        }
        let point = before.image.right_center() + egui::vec2(18., 0.);
        h.enabled = false;
        h.frame(vec![egui::Event::PointerMoved(point)]);
        h.press(point, true);
        h.frame(vec![egui::Event::PointerMoved(
            point + egui::vec2(10., 10.),
        )]);
        assert_eq!(h.cursor, egui::CursorIcon::Default);
        assert!(h.cursor_image.is_none());
        assert_eq!(h.editor.document.crop_edit().unwrap().draft, draft);
        assert!(h.editor.document.crop_edit().unwrap().drag.is_none());
        h.press(point, false);
        h.enabled = true;
        egui::Popup::open_id(&h.context, egui::Id::new("crop-input-owner"));
        h.frame(vec![egui::Event::PointerMoved(point)]);
        assert!(h.cursor_image.is_none());
        assert_eq!(h.cursor, egui::CursorIcon::Default);
        egui::Popup::close_all(&h.context);
        h.frame(vec![egui::Event::PointerMoved(point)]);
        assert_rotation_cursor(&h, point, before.image.center());
        h.frame(vec![egui::Event::PointerMoved(
            before.canvas.max + egui::vec2(2., 2.),
        )]);
        assert!(h.cursor_image.is_none());
        h.frame(vec![egui::Event::PointerGone]);
        assert!(h.cursor_image.is_none());
        h.frame(vec![egui::Event::PointerMoved(point)]);
        assert_rotation_cursor(&h, point, before.image.center());
        assert_eq!(h.editor.document.crop_edit().unwrap().draft, draft);
    }
}

struct Harness {
    editor: Editor,
    enabled: bool,
    modifiers: egui::Modifiers,
    density: f32,
    context: egui::Context,
    cursor: egui::CursorIcon,
    cursor_image: Option<egui::CustomCursorImage>,
    shapes: Vec<egui::epaint::ClippedShape>,
}

impl Harness {
    fn new(turns: crate::geometry::QuarterTurns, roll: Orientation, ratio: Option<f64>) -> Self {
        let mut editor = Editor::state();
        crate::editor::tests::with_registered_photo(&mut editor);
        let photo = editor.document.accepted().project.source_ids().next();
        editor.document.viewer.reset(photo);
        *editor
            .document
            .fixture()
            .project
            .input
            .scan_orientation_mut()
            .unwrap() = roll;
        *editor.photo_orientation_mut() = Orientation {
            turns,
            flip_horizontal: true,
            flip_vertical: false,
        };
        let tool = CropTool::new(
            Composition::new(AREA, roll, editor.photo_orientation()).unwrap(),
            editor.document.view().handle(),
            editor.document.editing.writer(),
            editor.document.auto_crop.suggestions(),
        );
        let visit = &mut editor.document.viewer.visit;
        visit.crop = tool.install(&visit.tools.handle()).unwrap();
        {
            let state = editor.document.crop_state().unwrap();
            let mut edit = state.borrow_mut();
            edit.draft = Crop::from_region(PATCH);
            edit.ratio = ratio;
        }
        Self {
            editor,
            enabled: true,
            modifiers: egui::Modifiers::NONE,
            density: 1.,
            context: egui::Context::default(),
            cursor: egui::CursorIcon::Default,
            cursor_image: None,
            shapes: Vec::new(),
        }
    }

    fn frame(&mut self, mut events: Vec<egui::Event>) -> CanvasLayout {
        events.insert(0, egui::Event::ModifiersChanged(self.modifiers));
        let mut result = None;
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600., 400.),
            )),
            events,
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(self.density);
        let mut output = self.context.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    if !self.enabled {
                        ui.disable();
                    }
                    let (canvas, response) =
                        ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                    let composition = Composition::with_crop(
                        AREA,
                        self.editor
                            .document
                            .accepted()
                            .project
                            .input
                            .scan_orientation(),
                        self.editor.photo_orientation(),
                        Some(self.editor.document.crop_edit().unwrap().draft),
                    )
                    .unwrap();
                    let crop = self.editor.document.crop_fixture();
                    let mut crop = crop.borrow_mut();
                    let mut layout = crop.viewport.layout_crop(
                        canvas.shrink(20.),
                        composition,
                        ui.ctx().pixels_per_point(),
                    );
                    layout.canvas = canvas;
                    let input_allowed = crate::editor::single_photo::canvas_input_allowed(
                        ui,
                        canvas,
                        &self.editor.workspace_input,
                    );
                    let layout = ui
                        .add_enabled_ui(input_allowed, |ui| {
                            crop.interact(ui, &response, layout, &self.editor.status.handle())
                        })
                        .inner;
                    crop.paint(ui, layout);
                    if input_allowed {
                        crop.rotation_cursor(ui, &response, layout);
                    }
                    result = Some(layout);
                });
        });
        self.cursor = output.platform_output.cursor_icon;
        self.cursor_image = output.platform_output.cursor_image.take();
        self.shapes = std::mem::take(&mut output.shapes);
        output.textures_delta.clear();
        result.unwrap()
    }

    fn press(&mut self, point: egui::Pos2, pressed: bool) -> CanvasLayout {
        self.frame(vec![
            egui::Event::PointerMoved(point),
            egui::Event::PointerButton {
                pos: point,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ])
    }
}

#[test]
fn dragging_image_moves_content_not_the_frame_through_exact_orientations() {
    for turns in [
        crate::geometry::QuarterTurns::Zero,
        crate::geometry::QuarterTurns::One,
        crate::geometry::QuarterTurns::Two,
        crate::geometry::QuarterTurns::Three,
    ] {
        for horizontal in [false, true] {
            for vertical in [false, true] {
                let mut h = Harness::new(
                    turns,
                    Orientation {
                        flip_horizontal: horizontal,
                        flip_vertical: vertical,
                        turns: crate::geometry::QuarterTurns::One,
                    },
                    None,
                );
                let before = h.frame(vec![]);
                let start = before.image.center();
                let end = start + egui::vec2(31., 24.);
                h.press(start, true);
                let after = h.frame(vec![egui::Event::PointerMoved(end)]);
                assert_eq!(after.image, before.image);
                assert_eq!(after.composition.size(), before.composition.size());
                let delta = before.source_point(end) - before.source_point(start);
                let wanted = Crop {
                    center: [
                        Crop::from_region(PATCH).center[0] - f64::from(delta.x),
                        Crop::from_region(PATCH).center[1] - f64::from(delta.y),
                    ],
                    size: [PATCH.width, PATCH.height],
                    angle: 0.,
                }
                .constrained(AREA)
                .unwrap();
                assert_eq!(h.editor.document.crop_edit().unwrap().draft, wanted);
                assert!(h.editor.photo_crop().is_none());
                h.press(end, false);
            }
        }
    }
}

#[test]
fn every_edge_and_corner_resizes_without_moving_its_opposite_anchor() {
    for turns in [
        crate::geometry::QuarterTurns::Zero,
        crate::geometry::QuarterTurns::One,
        crate::geometry::QuarterTurns::Two,
        crate::geometry::QuarterTurns::Three,
    ] {
        for horizontal in [false, true] {
            for vertical in [false, true] {
                for index in 0..8 {
                    let mut h = Harness::new(
                        turns,
                        Orientation {
                            flip_horizontal: horizontal,
                            flip_vertical: vertical,
                            turns: crate::geometry::QuarterTurns::Three,
                        },
                        None,
                    );
                    let before = h.frame(vec![]);
                    let (start, handle) = handles(before.image)[index];
                    let fixed = handles(before.image)
                        .into_iter()
                        .find(|(_, other)| *other == handle.map(|axis| -axis))
                        .unwrap()
                        .0;
                    let fixed_source = before.source_point(fixed);
                    h.press(start, true);
                    let end =
                        start - egui::vec2(f32::from(handle[0]) * 23., f32::from(handle[1]) * 17.);
                    let after = h.frame(vec![egui::Event::PointerMoved(end)]);
                    let cursor = [
                        egui::CursorIcon::ResizeNwSe,
                        egui::CursorIcon::ResizeNeSw,
                        egui::CursorIcon::ResizeNwSe,
                        egui::CursorIcon::ResizeNeSw,
                        egui::CursorIcon::ResizeHorizontal,
                        egui::CursorIcon::ResizeHorizontal,
                        egui::CursorIcon::ResizeVertical,
                        egui::CursorIcon::ResizeVertical,
                    ][index];
                    assert_eq!(h.cursor, cursor);
                    let new_fixed = handles(after.image)
                        .into_iter()
                        .find(|(_, other)| *other == handle.map(|axis| -axis))
                        .unwrap()
                        .0;
                    assert!(
                        after.source_point(new_fixed).distance(fixed_source) <= 1.01,
                        "{turns:?} {handle:?}: {fixed_source:?} -> {:?}",
                        after.source_point(new_fixed)
                    );
                    assert!(AREA.contains_region(after.area));
                    assert_ne!(after.area, PATCH);
                    assert!(h.editor.photo_crop().is_none());
                    h.press(end, false);
                    assert!(h.editor.document.crop_edit().unwrap().drag.is_none());
                    let released = h.frame(vec![]);
                    assert!((released.scale - after.scale).abs() < 1e-5);
                    assert!(released.image.min.distance(after.image.min) < 0.001);
                    assert!(released.image.max.distance(after.image.max) < 0.001);
                }
            }
        }
    }
}

#[test]
fn aspect_locked_edges_preserve_proportions_to_integer_pixel_precision() {
    for index in 0..8 {
        let mut h = Harness::new(
            crate::geometry::QuarterTurns::Zero,
            Orientation::default(),
            Some(1.5),
        );
        let before = h.frame(vec![]);
        let (start, handle) = handles(before.image)[index];
        h.press(start, true);
        let end = start - egui::vec2(f32::from(handle[0]) * 90., f32::from(handle[1]) * 60.);
        let after = h.frame(vec![egui::Event::PointerMoved(end)]);
        let [width, height] = after.composition.size();
        let [original_width, original_height] = before.composition.size();
        assert!(
            width < original_width && height < original_height,
            "a locked-aspect drag must shrink both dimensions: {handle:?}"
        );
        assert!((f64::from(width) - 1.5 * f64::from(height)).abs() <= 1.5);
        assert!(AREA.contains_region(after.area));
    }
}

#[test]
fn crop_omits_shared_navigation_during_its_drag_and_resumes_it_afterward() {
    let mut editor = Editor::state();
    crate::editor::tests::add_ready_fixture(&mut editor);
    editor.begin_crop();
    let normal = editor.document.view().viewport();
    crate::application::test_support::with_application(editor, |app| {
        let context = egui::Context::default();
        ui::configure_fonts(&context);
        let canvas = egui::Rect::from_min_size(egui::pos2(20., 20.), egui::vec2(400., 300.));
        let render = |events| {
            app.enter(|editor, cx| {
                let mut result = None;
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(500., 400.),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let response = ui.interact(
                            canvas,
                            ui.id().with("crop-navigation"),
                            egui::Sense::click_and_drag(),
                        );
                        result = editor.hosted_viewer(ui, &response, None, true, cx);
                    },
                );
                output.textures_delta.clear();
                result.unwrap()
            })
        };
        render(vec![]);
        let before = render(vec![egui::Event::PointerMoved(canvas.center())]);
        app.update(|editor| {
            let state = editor.document.crop_state().unwrap();
            let mut edit = state.borrow_mut();
            edit.drag = Some(CropDrag::Move {
                start: canvas.center(),
                crop: edit.draft,
                layout: before,
            });
        });
        let held = render(vec![egui::Event::Zoom(1.5)]);
        assert_eq!(held.scale, before.scale);
        app.update(|editor| editor.document.crop_state().unwrap().borrow_mut().drag = None);
        let released = render(vec![egui::Event::Zoom(1.5)]);
        assert!((released.scale - before.scale * 1.5).abs() < 1e-5);
        app.read(|editor| assert_eq!(editor.document.view().viewport(), normal));
    });
}
