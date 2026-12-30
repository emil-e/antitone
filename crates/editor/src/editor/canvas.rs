use super::*;
use crate::{
    canvas::{Canvas, Zoom},
    rendering::preview::PaintedFrame,
    viewport::CanvasLayout,
};

pub(super) mod area;
pub(super) mod controls;
mod fallback;
pub(super) mod interactive;
pub(super) mod outline;
pub(super) mod preview;
mod request;

pub(super) use request::ImageRequest;
#[cfg(test)]
pub(super) use request::ImageSource;

#[cfg(test)]
mod tests;

/// The last canvas paint. The toolbar reads it before painting; scopes read it afterward.
#[derive(Default)]
pub(super) struct Frame {
    pub input_id: Option<egui::Id>,
    pub layout: Option<(CanvasLayout, f32)>,
    pub image: View,
}

/// A tool can lay out an image before any of its pixels are drawable.
pub(super) struct Paint {
    pub layout: CanvasLayout,
    pub image: View,
}

/// The selected preview can lag behind this pass's requested photograph.
#[derive(Default)]
pub(super) struct View {
    pub requested: Option<ImageRequest>,
    pub displayed: Option<PaintedFrame>,
}

impl Editor {
    #[cfg(test)]
    pub(super) fn canvas_layout(&self) -> Option<(CanvasLayout, f32)> {
        self.document.viewer.visit.canvas_frame.layout
    }

    #[cfg(test)]
    pub(super) fn displayed_frame(&self) -> Option<PaintedFrame> {
        self.document
            .viewer
            .visit
            .canvas_frame
            .image
            .displayed
            .clone()
    }

    fn show_canvas(
        &mut self,
        ui: &mut egui::Ui,
        zoom: Option<Zoom>,
        cx: &UiContext<'_, Self>,
    ) -> Option<CanvasLayout> {
        let fullscreen = self.fullscreen.is_some();
        ui::viewer_surface(ui, fullscreen, |ui| {
            let size = ui
                .available_rect_before_wrap()
                .intersect(ui.clip_rect())
                .size()
                .max(egui::vec2(1., 1.));
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            let enabled = self.canvas_input_allowed(ui, rect);
            self.document.viewer.visit.canvas_frame = Frame {
                input_id: enabled.then_some(response.id),
                ..Default::default()
            };
            let paint: Result<_, Error> = ui
                .add_enabled_ui(enabled, |ui| {
                    let mut canvas = Canvas::new(
                        ui,
                        &response,
                        zoom,
                        self.display.destination(self.document.target()),
                    );
                    if self.has_hosted_tool() {
                        let tools = self.document.tools.handle();
                        let paint = tools.canvas(&mut canvas, &self.context(cx));
                        // A tool can paint its own image even with invalid photo framing.
                        if paint.is_none() {
                            self.document.view().drawable_composition()?;
                        }
                        return Ok(paint);
                    }
                    let selected = self.document.view().drawable_composition()?;
                    Ok(selected.map(|frame| self.show_photograph(&mut canvas, frame, cx)))
                })
                .inner;
            if let Ok(Some(Paint { layout, image })) = paint {
                let density = ui.ctx().pixels_per_point();
                let frame = &mut self.document.viewer.visit.canvas_frame;
                frame.layout = Some((layout, density));
                frame.image = image;
                return Some(layout);
            } else if let Err(error) = paint {
                canvas_message(ui, rect, error.to_string());
            } else if let Some(task) = self.activities.view() {
                task.viewer(ui, rect);
            } else if !self.has_hosted_tool() {
                let message = if self.interaction_blocked() {
                    "Working…"
                } else if self.document.view().loading() {
                    "Loading photo…"
                } else if self.document.view().id().is_some() {
                    "Photo unavailable"
                } else {
                    "No photo selected"
                };
                canvas_message(ui, rect, message);
            }
            None
        })
    }
}

fn preview_frame(
    composition: Composition,
    proxy_size: [u32; 2],
) -> Result<crate::frame_raster::FrameRaster, Error> {
    let area = composition.area();
    let scale = (f64::from(proxy_size[0]) / f64::from(area.width))
        .min(f64::from(proxy_size[1]) / f64::from(area.height));
    let mut frame = crate::frame_raster::FrameRaster::full(composition)?;
    frame.output = composition
        .size()
        .map(|v| (f64::from(v) * scale).round().max(1.) as u32);
    Ok(frame)
}

fn canvas_message(ui: &egui::Ui, rect: egui::Rect, message: impl ToString) {
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        message,
        egui::FontId::proportional(14.),
        ui.visuals().text_color(),
    );
}

impl Editor {
    pub(super) fn preview_status(&self) -> Option<(ui::ContextualStatus, Error)> {
        if let Some((status, error)) = self.preview_failure_status() {
            return Some((status, error));
        }
        let issue = match &self.document.viewer.visit.canvas_frame.image.displayed {
            Some(frame) => self.display.renderer.as_ref()?.preview_issue(frame.view()),
            None => self.project_treatment_issue(),
        }?;
        let message = format!("{} — preview omits it", issue.summary());
        Some((
            ui::ContextualStatus::new(ui::StatusLevel::Warning, message),
            issue.cause().clone(),
        ))
    }

    pub(super) fn preview_failure_status(&self) -> Option<(ui::ContextualStatus, Error)> {
        let displayed = self
            .document
            .viewer
            .visit
            .canvas_frame
            .image
            .displayed
            .is_some();
        let error = self.document.view().failure(displayed)?;
        let preview = if displayed {
            "Preview not updated — showing previous image"
        } else {
            "Preview unavailable"
        };
        let reason = match error {
            Error::GpuOutOfMemory(_) => "not enough graphics memory",
            _ => "calculation failed",
        };
        Some((
            ui::ContextualStatus::new(ui::StatusLevel::Error, format!("{preview}: {reason}")),
            error,
        ))
    }

    pub(super) fn show_lightbox(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        thumbnails: &mut super::thumbnails::Pass<'_>,
    ) {
        let context = self.context(cx);
        let response = self.document.lightbox.show(
            ui,
            &mut self.document.viewer,
            thumbnails,
            &self.workspace_input,
            &context,
        );
        self.apply_card_response(response);
    }

    pub(super) fn show_viewer(
        &mut self,
        ui: &mut egui::Ui,
        menu_zoom: Option<Zoom>,
        cx: &UiContext<'_, Self>,
        thumbnails: &mut super::thumbnails::Pass<'_>,
    ) {
        use viewer_ui::Mode;

        let bar_zoom = self.show_viewer_bar(ui, cx);
        // The toolbar can itself open a tool. Stay in Single Photo after it closes.
        if self.has_hosted_tool() {
            self.set_view_mode(Mode::Photo);
        }
        let fullscreen = self.fullscreen.is_some();
        let empty = self.document.accepted().project.sources.is_empty();
        match self.viewer_mode {
            Mode::Lightbox if !empty => {
                ui::viewer_surface(ui, fullscreen, |ui| self.show_lightbox(ui, cx, thumbnails))
            }
            Mode::Photo | Mode::Lightbox => {
                let zoom = bar_zoom
                    .or(menu_zoom)
                    .or_else(|| self.photo_zoom_shortcut(ui));
                if !self.has_hosted_tool() && empty {
                    self.document.viewer.visit.canvas_frame = Frame::default();
                    ui::viewer_surface(ui, fullscreen, |ui| {
                        let rect = ui.available_rect_before_wrap().intersect(ui.clip_rect());
                        if let Some(task) = self.activities.view() {
                            task.viewer(ui, rect);
                        } else if self.interaction_blocked() {
                            canvas_message(ui, rect, "Working…");
                        } else {
                            self.empty_viewer(ui, rect, cx);
                        }
                    });
                } else {
                    self.show_canvas(ui, zoom, cx);
                }
            }
        }
    }

    #[cfg(test)]
    pub(super) fn hosted_viewer(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        zoom_action: Option<Zoom>,
        enabled: bool,
        cx: &UiContext<'_, Self>,
    ) -> Option<CanvasLayout> {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(response.rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        if !enabled || !ui.is_enabled() {
            child.disable();
        }
        self.show_canvas(&mut child, zoom_action, cx)
    }

    fn show_photograph(
        &self,
        canvas: &mut Canvas<'_>,
        composition: Composition,
        cx: &UiContext<'_, Self>,
    ) -> Paint {
        let layout = self.document.view().navigate(canvas, composition);
        let viewer = self.document.view().handle();
        let mut request = viewer.request();
        if let Ok(request) = &mut request {
            self.document.flat.apply_preview_bypass(request);
        }
        let image = viewer.paint_request(canvas, layout.view(), request, &cx.executor());
        Paint { layout, image }
    }

    fn empty_viewer(&mut self, ui: &mut egui::Ui, canvas: egui::Rect, cx: &UiContext<'_, Self>) {
        let label = "Add Scans…";
        let size = egui::vec2(122., 80.).min(canvas.size());
        let bounds = egui::Rect::from_center_size(canvas.center(), size);
        let mut controls = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(bounds)
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        ui::style_standalone_action(&mut controls);
        let button = egui::Button::new("")
            .frame(true)
            .min_size(size)
            .corner_radius(10);
        let response = controls.add_enabled(self.file_command_available(), button);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), label)
        });
        controls.shrink_clip_rect(response.rect);
        let ink = controls.style().interact(&response).fg_stroke.color;
        let caption =
            controls
                .painter()
                .layout_no_wrap(label.into(), ui::instrument_font(15.), ink);
        let icon_size = 30.;
        let gap = 5.;
        let center = response.rect.center();
        let top = center.y - (icon_size + gap + caption.size().y) * 0.5;
        ui::Icon::Add.paint_at_size(
            &controls,
            egui::pos2(center.x, top + icon_size * 0.5),
            icon_size,
            egui::Stroke::new(3., ink),
        );
        let caption_pos = egui::pos2(center.x - caption.size().x * 0.5, top + icon_size + gap);
        controls.painter().galley(caption_pos, caption, ink);

        if response.clicked() {
            self.file_action(FileAction::Add, cx);
        }
    }
}

fn draw_size(draw: egui::Rect, pixels_per_point: f32) -> [u32; 2] {
    [draw.width(), draw.height()].map(|v| (v * pixels_per_point).round().max(1.) as u32)
}
