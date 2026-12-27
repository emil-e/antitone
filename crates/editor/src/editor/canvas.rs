use super::*;
use crate::{
    canvas::{Canvas, Zoom},
    rendering::preview::PhotographRequest,
    viewport::CanvasLayout,
};

pub(super) mod area;
pub(super) mod controls;
mod fallback;
pub(super) mod interactive;
pub(super) mod original;
pub(super) mod outline;
pub(super) mod preview;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Frame {
    pub input_id: Option<egui::Id>,
    pub layout: Option<(CanvasLayout, f32)>,
    pub displayed: Option<crate::rendering::preview::PaintedFrame>,
    pub preserve_anchor: bool,
}

/// A tool can lay out an image before any of its pixels are drawable.
pub(super) struct Paint {
    pub layout: CanvasLayout,
    pub displayed: Option<crate::rendering::preview::PaintedFrame>,
}

impl Editor {
    pub(super) fn canvas_layout(&self) -> Option<(CanvasLayout, f32)> {
        self.document.presentation.canvas_frame.borrow().layout
    }

    pub(super) fn displayed_frame(&self) -> Option<crate::rendering::preview::PaintedFrame> {
        self.document
            .presentation
            .canvas_frame
            .borrow()
            .displayed
            .clone()
    }

    fn show_canvas(
        &mut self,
        ui: &mut egui::Ui,
        zoom: Option<Zoom>,
        cx: &UiContext<'_, Self>,
    ) -> Option<CanvasLayout> {
        let preserve_anchor = self
            .document
            .presentation
            .canvas_frame
            .take()
            .preserve_anchor;
        let zoom = zoom.or(preserve_anchor.then_some(Zoom::PreserveAnchor));
        let fullscreen = self.fullscreen.is_some();
        ui::viewer_surface(ui, fullscreen, |ui| {
            let size = ui
                .available_rect_before_wrap()
                .intersect(ui.clip_rect())
                .size()
                .max(egui::vec2(1., 1.));
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            let enabled = self.canvas_input_allowed(ui, rect);
            self.document
                .presentation
                .canvas_frame
                .borrow_mut()
                .input_id = enabled.then_some(response.id);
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
            if let Ok(Some(Paint { layout, displayed })) = paint {
                let density = ui.ctx().pixels_per_point();
                let mut frame = self.document.presentation.canvas_frame.borrow_mut();
                frame.layout = Some((layout, density));
                frame.displayed = displayed;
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

fn preview_mapping(image: egui::Rect, draw: egui::Rect) -> crate::geometry::TextureMapping {
    use crate::geometry::TextureMapping;
    if draw == image {
        return TextureMapping::IDENTITY;
    }
    let extent = image.size();
    let origin = (draw.min - image.min) / extent;
    let max = (draw.max - image.min) / extent;
    TextureMapping {
        origin: [origin.x, origin.y],
        x_axis: [max.x - origin.x, 0.],
        y_axis: [0., max.y - origin.y],
    }
}

impl Editor {
    pub(super) fn preview_status(&self) -> Option<(ui::ContextualStatus, Error)> {
        if let Some((status, error)) = self.preview_failure_status() {
            return Some((status, error));
        }
        let issue = match self.displayed_frame() {
            Some(frame) => self.display.renderer.as_ref()?.preview_issue(frame.view()),
            None => self.project_display_issue(),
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
            .presentation
            .canvas_frame
            .borrow()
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

    pub(super) fn show_viewer(
        &mut self,
        ui: &mut egui::Ui,
        menu_zoom: Option<Zoom>,
        cx: &UiContext<'_, Self>,
    ) -> super::thumbnails::ThumbnailProvider {
        use viewer_ui::Mode;

        if self.has_hosted_tool() && self.showing_lightbox() {
            self.set_view_mode(Mode::Photo);
        }
        let bar_zoom = self.show_viewer_bar(ui, cx);
        let fullscreen = self.fullscreen.is_some();
        let empty = self.document.accepted().project.sources.is_empty();
        match self.document.presentation.viewer_mode.get() {
            Mode::Lightbox if !empty => {
                ui::viewer_surface(ui, fullscreen, |ui| self.show_lightbox(ui, cx))
            }
            Mode::Photo | Mode::Lightbox => {
                let zoom = bar_zoom
                    .or(menu_zoom)
                    .or_else(|| self.photo_zoom_shortcut(ui));
                if !self.has_hosted_tool() && empty {
                    self.document.presentation.clear_canvas();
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
                super::thumbnails::ThumbnailProvider::default()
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

    /// The accepted source framing before any active crop draft, picker or review override.
    pub(super) fn source_composition(
        &self,
        source: &Source,
        area: crate::geometry::SourceRegion,
    ) -> Result<Composition, Error> {
        if self.document.view().id() == Some(source.id) {
            return self.document.view().framing(area);
        }
        Composition::with_crop(
            area,
            self.document.project_snapshot().input.scan_orientation(),
            self.document.accepted().photo_orientation_for(source),
            source.crop,
        )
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
        let displayed = viewer.paint_request(canvas, layout.view(), request, &cx.executor());
        Paint { layout, displayed }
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

/// Reference tools admit a drawable reference from their own independent acquisition.
pub(super) struct ReferenceImage {
    pub path: PathBuf,
    pub source: Arc<crate::scan::DevelopedSource>,
    pub proxy: Arc<crate::rendering::preview::GpuSourceProxy>,
}

pub(super) struct SourceView {
    pub ready: Option<ReferenceImage>,
    renderer: Option<Arc<crate::rendering::preview::PreviewRenderer>>,
    presentation: Result<crate::rendering::preview::Presentation, Error>,

    original: original_view::OriginalView,
    preview: fallback::Preview,
    #[cfg(test)]
    pub paint_observer: Option<Arc<SelectionTiming>>,
}

impl SourceView {
    #[cfg(test)]
    pub(super) fn new(display: &preview::Display) -> Self {
        Self::from_preview(&display.photo_preview())
    }

    pub(super) fn from_preview(preview: &preview::PhotoPreview) -> Self {
        Self {
            ready: None,
            renderer: preview.renderer(),
            presentation: preview.presentation.clone(),

            original: Default::default(),
            preview: Default::default(),
            #[cfg(test)]
            paint_observer: None,
        }
    }

    pub(super) fn renderer(&self) -> Option<Arc<crate::rendering::preview::PreviewRenderer>> {
        self.renderer.clone()
    }

    #[cfg(test)]
    pub fn test_original(&self) -> &original_view::OriginalView {
        &self.original
    }
    #[cfg(test)]
    pub fn test_original_mut(&mut self) -> &mut original_view::OriginalView {
        &mut self.original
    }

    pub(super) fn paint(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: CanvasLayout,
        viewing: viewer::SourceViewing,
        cx: &context::Context<'_>,
    ) -> Option<crate::rendering::preview::PaintedFrame> {
        let ReferenceImage { source, proxy, .. } = self.ready.as_ref()?;
        let viewer::SourceViewing {
            exposure,
            white_balance,
        } = viewing;
        let status = cx.status_handle();
        let executor = cx.executor();
        let preview = source.metadata().source_preview(source.white_balance());
        let capture = match crate::photographic::parameters::ProcessingParameters::source_preview(
            exposure,
            preview.transform(white_balance),
        )
        .and_then(PhotographRequest::inspection)
        {
            Ok(capture) => capture,
            Err(error) => {
                canvas
                    .ui
                    .label(format!("Source inspection unavailable: {error}"));
                return None;
            }
        };
        let ppp = canvas.ui.ctx().pixels_per_point();
        let composition = layout.composition;
        let view = ViewRequest {
            area: layout.visible_area(),
            output: layout.output_size(layout.visible_area(), ppp),
            frame: None,
        };
        self.original.observe(original_view::Demand {
            capture: capture.clone(),
            target: canvas.destination.target,
            view,
            composition,
            source: source.clone(),
        });
        if let Some(renderer) = &self.renderer {
            self.original
                .request_with(Some(renderer), &status, canvas.ui.ctx(), &executor);
        }
        let original = self.original.rendered();
        let draw = layout.image.intersect(layout.canvas);
        let presentation = match &mut self.presentation {
            Ok(presentation) => {
                presentation.set_composite(canvas.destination.linear_srgb_to_composite);
                presentation
            }
            Err(error) => {
                status.set(error.to_string());
                canvas.ui.label("Preview unavailable");
                return None;
            }
        };
        let visible = if let Some(rendered) = original {
            self.preview.clear();
            let mapping = rendered.mapping(layout.frame_raster(ppp));
            Some((rendered, mapping))
        } else {
            let frame = match preview_frame(composition, proxy.size()) {
                Ok(frame) => frame,
                Err(error) => {
                    status.set(error.to_string());
                    return None;
                }
            };
            let demand = fallback::Demand {
                proxy: proxy.clone(),
                frame,
                capture,
                target: canvas.destination.target,
            };
            self.preview
                .request_frame(demand, self.renderer.clone(), &executor)
                .map(|rendered| (rendered, preview_mapping(layout.image, draw)))
        };
        let paint = visible.and_then(|(rendered, mapping)| {
            ImagePaint::display_frame(
                presentation,
                rendered,
                mapping,
                self.renderer.as_ref()?.queue().clone(),
                canvas.ui.ctx().clone(),
            )
            .map_err(|error| status.set(error.to_string()))
            .ok()
        });
        let Some(paint) = paint else {
            canvas.ui.label(if self.preview.pending() {
                "Loading preview…"
            } else {
                "Preview unavailable"
            });
            return None;
        };
        let size = [draw.width(), draw.height()].map(|v| (v * ppp).round().max(1.) as u32);
        let displayed = paint.displayed(size);
        #[cfg(test)]
        let paint = match self.paint_observer.clone() {
            Some(observer) => paint.on_paint(move || observer.painted(preview::PaintStage::Ready)),
            None => paint,
        };
        canvas
            .painter()
            .add(egui_wgpu::Callback::new_paint_callback(draw, paint));
        displayed
    }
}
