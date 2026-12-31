//! A visit lends its photographic view, tool host and last paint to Single Photo.
use super::{
    canvas::{Frame, Paint, canvas_message},
    context::Context,
    flat::FlatField,
    tool::ToolHost,
    ui,
    viewer::PhotoView,
    workspace_input::WorkspaceInput,
};
use crate::{
    Error,
    canvas::{Canvas, Destination, Zoom},
    geometry::Composition,
    viewport::CanvasLayout,
};

mod controls;
#[cfg(test)]
mod tests;
pub(super) use controls::Response;

pub(super) struct SinglePhoto<'a> {
    pub view: &'a PhotoView,
    pub tools: &'a ToolHost,
    pub frame: &'a mut Frame,
    pub flat: &'a FlatField,
    pub input: &'a WorkspaceInput,
}

impl SinglePhoto<'_> {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        zoom: Option<Zoom>,
        destination: Destination,
        cx: &Context<'_>,
    ) -> Option<CanvasLayout> {
        let zoom = zoom.or_else(|| self.zoom_shortcut(ui.ctx()));
        let size = ui
            .available_rect_before_wrap()
            .intersect(ui.clip_rect())
            .size()
            .max(egui::vec2(1., 1.));
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let enabled = canvas_input_allowed(ui, rect, self.input);
        *self.frame = Frame {
            input_id: enabled.then_some(response.id),
            ..Default::default()
        };
        let paint: Result<_, Error> = ui
            .add_enabled_ui(enabled, |ui| {
                let mut canvas = Canvas::new(ui, &response, zoom, destination);
                if self.tools.occupied() {
                    let tools = self.tools.handle();
                    let paint = tools.canvas(&mut canvas, cx);
                    // A tool can paint its own image even with invalid photo framing.
                    if paint.is_none() {
                        self.view.drawable_composition()?;
                    }
                    return Ok(paint);
                }
                let selected = self.view.drawable_composition()?;
                Ok(selected.map(|frame| self.show_photograph(&mut canvas, frame, cx)))
            })
            .inner;
        if let Ok(Some(Paint { layout, image })) = paint {
            let density = ui.ctx().pixels_per_point();
            self.frame.layout = Some((layout, density));
            self.frame.image = image;
            return Some(layout);
        } else if let Err(error) = paint {
            canvas_message(ui, rect, error.to_string());
        } else if let Some(task) = cx.activities().view() {
            task.viewer(ui, rect);
        } else if !self.tools.occupied() {
            let message = if cx.has_modal() {
                "Working…"
            } else if self.view.loading() {
                "Loading photo…"
            } else if self.view.id().is_some() {
                "Photo unavailable"
            } else {
                "No photo selected"
            };
            canvas_message(ui, rect, message);
        }
        None
    }

    fn show_photograph(
        &self,
        canvas: &mut Canvas<'_>,
        composition: Composition,
        cx: &Context<'_>,
    ) -> Paint {
        let layout = self.view.navigate(canvas, composition);
        let viewer = self.view.handle();
        let mut request = viewer.request();
        if let Ok(request) = &mut request {
            self.flat.apply_preview_bypass(request);
        }
        let image = viewer.paint_request(canvas, layout.view(), request, &cx.executor());
        Paint { layout, image }
    }
}

pub(super) fn canvas_input_allowed(
    ui: &egui::Ui,
    canvas: egui::Rect,
    input: &WorkspaceInput,
) -> bool {
    if input.is_blocked() || egui::Popup::is_any_open(ui.ctx()) {
        return false;
    }
    let positions = ui.ctx().input(|input| {
        [
            input.pointer.hover_pos(),
            input.pointer.press_origin(),
            input.multi_touch().map(|touch| touch.center_pos),
        ]
    });
    positions.into_iter().flatten().all(|position| {
        !(canvas.contains(position)
            && ui
                .ctx()
                .layer_id_at(position)
                .is_some_and(|layer| layer != ui.layer_id()))
    })
}

impl Frame {
    pub(super) fn preview_status(
        &self,
        view: &PhotoView,
        renderer: Option<&crate::rendering::preview::PreviewRenderer>,
        project_issue: impl FnOnce() -> Option<crate::rendering::preview::TreatmentIssue>,
    ) -> Option<(ui::ContextualStatus, Error)> {
        if let Some((status, error)) = self.preview_failure_status(view) {
            return Some((status, error));
        }
        let issue = match &self.image.displayed {
            Some(frame) => renderer?.preview_issue(frame.view()),
            None => project_issue(),
        }?;
        let message = format!("{} — preview omits it", issue.summary());
        Some((
            ui::ContextualStatus::new(ui::StatusLevel::Warning, message),
            issue.cause().clone(),
        ))
    }

    pub(super) fn preview_failure_status(
        &self,
        view: &PhotoView,
    ) -> Option<(ui::ContextualStatus, Error)> {
        let displayed = self.image.displayed.is_some();
        let error = view.failure(displayed)?;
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
}
