//! Immediate-mode layout and optional navigation on an egui surface.
use crate::{
    geometry::Composition,
    rendering::OutputTarget,
    viewport::{CanvasLayout, Viewport},
};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(crate) enum Zoom {
    Fit,
    PreserveAnchor,
    ActualSize,
    StepIn,
    StepOut,
    ToggleFit,
}

type Layout = fn(&mut Viewport, egui::Rect, Composition, f32) -> CanvasLayout;

/// The effective colour target and the window's linear compositing space.
#[derive(Clone, Copy)]
pub(crate) struct Destination {
    pub target: OutputTarget,
    pub linear_srgb_to_composite: glam::DMat3,
}

impl From<OutputTarget> for Destination {
    fn from(target: OutputTarget) -> Self {
        Self {
            target,
            linear_srgb_to_composite: glam::DMat3::IDENTITY,
        }
    }
}

/// One pass over an allocated region. The caller retains the viewport between passes.
pub(crate) struct Canvas<'a> {
    pub ui: &'a mut egui::Ui,
    pub response: &'a egui::Response,
    pub destination: Destination,
    zoom: Option<Zoom>,
    layout: Layout,
}

impl<'a> Canvas<'a> {
    pub fn new(
        ui: &'a mut egui::Ui,
        response: &'a egui::Response,
        zoom: Option<Zoom>,
        destination: impl Into<Destination>,
    ) -> Self {
        Self {
            ui,
            response,
            destination: destination.into(),
            zoom,
            layout: Viewport::layout_composition,
        }
    }

    pub fn painter(&self) -> egui::Painter {
        self.ui.painter().with_clip_rect(self.response.rect)
    }

    /// Use the same geometry for initial placement, zoom commands and pointer navigation.
    pub fn set_layout(&mut self, layout: Layout) {
        self.layout = layout;
    }

    /// Apply any pending zoom command once, even when pointer navigation is omitted.
    pub fn layout(&mut self, viewport: &mut Viewport, composition: Composition) -> CanvasLayout {
        let ppp = self.ui.ctx().pixels_per_point();
        layout_with_zoom(viewport, ppp, self.zoom.take(), |viewport| {
            self.relayout(viewport, composition)
        })
    }

    /// Standard navigation. An explicit pan takes precedence over ordinary dragging.
    pub fn navigate(&self, viewport: &mut Viewport, layout: CanvasLayout) -> (CanvasLayout, bool) {
        let (layout, panning) = self.navigate_explicit(viewport, layout);
        if panning {
            return (layout, true);
        }
        self.navigate_primary(viewport, layout)
    }

    /// Wheel, touch, Space-drag and middle-button navigation. The returned flag
    /// says whether a pan owns the drag, even if the image already fits.
    pub fn navigate_explicit(
        &self,
        viewport: &mut Viewport,
        mut layout: CanvasLayout,
    ) -> (CanvasLayout, bool) {
        let ui = &*self.ui;
        if !ui.is_enabled() {
            return (layout, false);
        }

        let response = self.response;
        let ppp = ui.ctx().pixels_per_point();
        let (zoom, translation, touch, pointer, space) = ui.input(|input| {
            (
                input.zoom_delta(),
                input.translation_delta(),
                input.multi_touch(),
                input.pointer.hover_pos(),
                input.key_down(egui::Key::Space),
            )
        });
        let inside = response.hovered()
            || touch.is_some_and(|touch| layout.canvas.contains(touch.center_pos));
        if inside {
            if zoom != 1.
                && let Some(anchor) = touch
                    .map(|t| t.center_pos - t.translation_delta)
                    .or(pointer)
            {
                viewport.zoom_at(layout, ppp, layout.scale * ppp * zoom, anchor);
                layout = self.relayout(viewport, layout.composition);
            }
            if translation != egui::Vec2::ZERO && viewport.zoom.is_some() {
                viewport.pan(layout, ppp, translation);
                layout = self.relayout(viewport, layout.composition);
            }
        }

        if response.dragged_by(egui::PointerButton::Middle)
            || space && response.dragged_by(egui::PointerButton::Primary)
        {
            return self.pan_drag(viewport, layout);
        }
        if inside && space {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        (layout, false)
    }

    /// Delegate ordinary primary clicks and drags that the caller did not handle.
    pub fn navigate_primary(
        &self,
        viewport: &mut Viewport,
        mut layout: CanvasLayout,
    ) -> (CanvasLayout, bool) {
        let ui = &*self.ui;
        let response = self.response;
        if !ui.is_enabled()
            || ui.input(|input| input.key_down(egui::Key::Space))
            || response.dragged_by(egui::PointerButton::Middle)
        {
            return (layout, false);
        }

        let can_drag = |viewport: &Viewport, layout| {
            response.sense.senses_drag() && viewport.zoom.is_some() && viewport.can_pan(layout)
        };
        if response.dragged_by(egui::PointerButton::Primary) && can_drag(viewport, layout) {
            return self.pan_drag(viewport, layout);
        }
        if response.sense.senses_click()
            && response.clicked_by(egui::PointerButton::Primary)
            && let Some(point) = response
                .interact_pointer_pos()
                .filter(|p| layout.image.contains(*p))
        {
            if viewport.zoom.is_none() {
                viewport.zoom_at(layout, ui.ctx().pixels_per_point(), 1., point);
            } else {
                viewport.fit();
            }
            layout = self.relayout(viewport, layout.composition);
        }

        if response.hovered() {
            if can_drag(viewport, layout) {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
            } else if response.sense.senses_click()
                && response
                    .hover_pos()
                    .is_some_and(|point| layout.image.contains(point))
            {
                ui.ctx().set_cursor_icon(if viewport.zoom.is_none() {
                    egui::CursorIcon::ZoomIn
                } else {
                    egui::CursorIcon::ZoomOut
                });
            }
        }
        (layout, false)
    }

    fn pan_drag(&self, viewport: &mut Viewport, mut layout: CanvasLayout) -> (CanvasLayout, bool) {
        if viewport.can_pan(layout) {
            viewport.pan(
                layout,
                self.ui.ctx().pixels_per_point(),
                self.response.drag_delta(),
            );
            layout = self.relayout(viewport, layout.composition);
        }
        self.ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        (layout, true)
    }

    fn relayout(&self, viewport: &mut Viewport, composition: Composition) -> CanvasLayout {
        (self.layout)(
            viewport,
            self.response.rect,
            composition,
            self.ui.ctx().pixels_per_point(),
        )
    }
}

fn layout_with_zoom(
    viewport: &mut Viewport,
    pixels_per_point: f32,
    action: Option<Zoom>,
    mut relayout: impl FnMut(&mut Viewport) -> CanvasLayout,
) -> CanvasLayout {
    const ZOOM_STEP: f32 = 1.25;

    match action {
        Some(Zoom::Fit) => viewport.fit(),
        Some(Zoom::PreserveAnchor) => viewport.preserve_anchor(),
        _ => {}
    }
    let mut layout = relayout(viewport);
    let magnification = match action {
        None | Some(Zoom::Fit | Zoom::PreserveAnchor) => return layout,
        Some(Zoom::ActualSize) => 1.,
        Some(Zoom::StepIn) => layout.scale * pixels_per_point * ZOOM_STEP,
        Some(Zoom::StepOut) => layout.scale * pixels_per_point * (1. / ZOOM_STEP),
        Some(Zoom::ToggleFit) => {
            let mut fit = Viewport::default();
            let fitted = relayout(&mut fit);
            // Check both size and position: a crop can pan at the fitted scale.
            let edge_deltas = [
                layout.image.min - fitted.image.min,
                layout.image.max - fitted.image.max,
            ];
            if edge_deltas
                .into_iter()
                .any(|delta| delta.abs().max_elem() * pixels_per_point > 0.5)
            {
                *viewport = fit;
                return fitted;
            }
            layout = fitted;
            1.
        }
    };

    viewport.zoom_at(
        layout,
        pixels_per_point,
        magnification,
        layout.canvas.center(),
    );
    relayout(viewport)
}
