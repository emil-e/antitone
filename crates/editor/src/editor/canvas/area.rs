use crate::canvas::Canvas;
use crate::{
    coverage::Coverage,
    geometry::Composition,
    viewport::{CanvasLayout, PickDrag, Viewport},
};
use egui::{CursorIcon, Key, PointerButton, Pos2, Response};

#[derive(Default)]
pub(in crate::editor) struct AreaDrag(Option<PickDrag>);

#[derive(Clone, Copy)]
pub(in crate::editor) enum Selection {
    /// A patch click or a drag starting on the image.
    ImageSample,
    /// A drag may start anywhere in the canvas, including the margin.
    CanvasArea,
}

pub(in crate::editor) enum AreaChange {
    Patch(Coverage),
    Area(Coverage),
}

pub(in crate::editor) struct AreaView<'a> {
    pub layout: CanvasLayout,
    response: &'a Response,
    selecting: bool,
}

impl<'a> AreaView<'a> {
    pub fn new(
        canvas: &mut Canvas<'a>,
        viewport: &mut Viewport,
        composition: Composition,
        blocked: bool,
    ) -> Self {
        let layout = canvas.layout(viewport, composition);
        let (layout, panning) = canvas.navigate_explicit(viewport, layout);
        let selecting = canvas.ui.is_enabled()
            && !blocked
            && !panning
            && !canvas.ui.input(|input| input.key_down(Key::Space));
        Self {
            layout,
            response: canvas.response,
            selecting,
        }
    }

    pub fn select(
        &self,
        drag: &mut AreaDrag,
        region: Option<Coverage>,
        selection: Selection,
    ) -> Option<AreaChange> {
        let change = if self.selecting {
            self.update(drag, region, selection)
        } else {
            None
        };
        // A disabled canvas may not get drag_stopped; physical release still retires capture.
        if !self
            .response
            .ctx
            .input(|input| input.pointer.primary_down())
        {
            drag.0 = None;
        }
        change
    }

    fn update(
        &self,
        drag: &mut AreaDrag,
        region: Option<Coverage>,
        selection: Selection,
    ) -> Option<AreaChange> {
        let response = self.response;
        let image_only = matches!(selection, Selection::ImageSample);
        let point = response.interact_pointer_pos();
        if image_only
            && response.clicked_by(PointerButton::Primary)
            && let Some(point) = point.filter(|point| self.layout.image.contains(*point))
        {
            return Some(AreaChange::Patch(self.layout.pick_patch(point, 32)));
        }
        if response.drag_started_by(PointerButton::Primary) {
            drag.0 = response
                .ctx
                .input(|input| input.pointer.press_origin())
                .filter(|point| !image_only || self.layout.image.contains(*point))
                .map(|point| PickDrag::begin(self.layout, point, region));
        }
        if response.dragged_by(PointerButton::Primary)
            && let (Some(drag), Some(point)) = (drag.0, point)
        {
            return Some(AreaChange::Area(drag.update(self.layout, point)));
        }
        None
    }

    pub fn show_cursor(&self, drag: &AreaDrag, region: Option<Coverage>) {
        let response = self.response;
        if self.selecting
            && (response.hovered() || response.dragged())
            && let Some(point) = response.ctx.input(|input| input.pointer.hover_pos())
        {
            response.ctx.set_cursor_icon(picker_cursor(
                self.layout,
                point,
                region,
                drag.0,
                response.dragged_by(PointerButton::Primary),
            ));
        }
    }
}

pub(super) fn picker_cursor(
    layout: CanvasLayout,
    point: Pos2,
    region: Option<Coverage>,
    active: Option<PickDrag>,
    dragging: bool,
) -> CursorIcon {
    let drag = if dragging {
        active.unwrap_or_else(|| PickDrag::begin(layout, point, region))
    } else {
        PickDrag::begin(layout, point, region)
    };
    match drag {
        PickDrag::New(_) => CursorIcon::Crosshair,
        PickDrag::Move { .. } if dragging => CursorIcon::Grabbing,
        PickDrag::Move { .. } => CursorIcon::Grab,
        PickDrag::Resize { fixed, .. } => {
            let delta = point - layout.screen_frame_point(fixed);
            if delta.x * delta.y >= 0. {
                CursorIcon::ResizeNwSe
            } else {
                CursorIcon::ResizeNeSw
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Harness {
        context: egui::Context,
        viewport: Viewport,
        drag: AreaDrag,
        selection: Selection,
    }

    impl Harness {
        fn new(selection: Selection) -> Self {
            let mut harness = Self {
                context: Default::default(),
                viewport: Default::default(),
                drag: Default::default(),
                selection,
            };
            harness.frame(vec![], false);
            harness
        }

        fn frame(
            &mut self,
            events: Vec<egui::Event>,
            blocked: bool,
        ) -> (CanvasLayout, Option<AreaChange>) {
            let composition = Composition::new(
                crate::raw::Rect {
                    x: 0,
                    y: 0,
                    width: 400,
                    height: 160,
                },
                Default::default(),
                Default::default(),
            )
            .unwrap();
            let mut result = None;
            let mut output = self.context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(640., 480.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if blocked {
                        ui.disable();
                    }
                    let (_, response) =
                        ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                    let mut canvas =
                        Canvas::new(ui, &response, None, crate::rendering::OutputTarget::Srgb);
                    let view = AreaView::new(&mut canvas, &mut self.viewport, composition, blocked);
                    result = Some((
                        view.layout,
                        view.select(&mut self.drag, None, self.selection),
                    ));
                },
            );
            output.textures_delta.clear();
            result.unwrap()
        }
    }

    fn button(point: Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(point),
            egui::Event::PointerButton {
                pos: point,
                button: PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    #[test]
    fn picker_cursors_share_rectangle_hit_testing_and_consumed_click_does_not_change_view() {
        let mut h = Harness::new(Selection::ImageSample);
        h.viewport.zoom = Some(2.);
        let geometry = h.frame(vec![], false).0;
        let region = crate::raw::Rect {
            x: 160,
            y: 48,
            width: 80,
            height: 64,
        };
        let screen = geometry.screen_region(region);
        let region = Coverage::rectangle(region);
        assert_eq!(
            picker_cursor(geometry, screen.min, Some(region), None, false),
            egui::CursorIcon::ResizeNwSe
        );
        assert_eq!(
            picker_cursor(geometry, screen.right_top(), Some(region), None, false),
            egui::CursorIcon::ResizeNeSw
        );
        assert_eq!(
            picker_cursor(geometry, screen.center(), Some(region), None, false),
            egui::CursorIcon::Grab
        );
        assert_eq!(
            picker_cursor(
                geometry,
                screen.center(),
                Some(region),
                Some(PickDrag::begin(geometry, screen.center(), Some(region))),
                true
            ),
            egui::CursorIcon::Grabbing
        );
        let zoom = h.viewport.zoom;
        h.frame(button(geometry.canvas.center(), true), false);
        let click = h.frame(button(geometry.canvas.center(), false), false).1;
        assert!(matches!(click, Some(AreaChange::Patch(_))));
        assert_eq!(h.viewport.zoom, zoom);
    }

    #[test]
    fn sampling_clicks_propose_patches_and_only_canvas_areas_capture_margin_drags() {
        for (selection, samples) in [
            (Selection::ImageSample, true),
            (Selection::CanvasArea, false),
        ] {
            let mut harness = Harness::new(selection);
            let layout = harness.frame(vec![], false).0;
            let center = layout.image.center();
            let margin = egui::pos2(center.x - 70., layout.image.top() - 24.);
            assert!(layout.canvas.contains(margin) && !layout.image.contains(margin));

            harness.frame(button(center, true), false);
            let click = harness.frame(button(center, false), false).1;
            if samples {
                let Some(AreaChange::Patch(patch)) = click else {
                    panic!("a sample click must propose a patch");
                };
                assert_eq!(patch.area(), 1024.);
            } else {
                assert!(
                    click.is_none(),
                    "a canvas-area click must not edit the outline"
                );
            }

            harness.frame(button(margin, true), false);
            let drag = harness
                .frame(vec![egui::Event::PointerMoved(center)], false)
                .1;
            if samples {
                assert!(
                    drag.is_none(),
                    "drag admission must use the press origin, not the current point"
                );
            } else {
                let Some(AreaChange::Area(area)) = drag else {
                    panic!("canvas area lost a drag from the margin into the image");
                };
                assert!(area.area() > 1024.);
            }
        }
    }

    #[test]
    fn a_release_while_blocked_retires_an_owned_drag() {
        let mut harness = Harness::new(Selection::ImageSample);
        let layout = harness.frame(vec![], false).0;
        let start = layout.image.center();
        let end = start + egui::vec2(70., 60.);
        harness.frame(button(start, true), false);
        let drag = harness.frame(vec![egui::Event::PointerMoved(end)], false).1;
        assert!(matches!(drag, Some(AreaChange::Area(_))));
        assert!(harness.drag.0.is_some());

        let release = harness.frame(button(end, false), true).1;
        assert!(release.is_none());
        assert!(harness.drag.0.is_none());
    }
}
