use super::*;
use crate::{
    canvas::{Canvas, Zoom},
    rendering::preview::PhotographRequest,
    viewport::{CanvasLayout, ImageView},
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

pub(super) struct Viewer<'a> {
    pub ui: &'a mut egui::Ui,
    zoom: Option<Zoom>,
}

impl Viewer<'_> {
    pub fn show(
        &mut self,
        editor: &mut Editor,
        paint: impl FnOnce(&mut Canvas<'_>, Option<Composition>, &mut Editor) -> Option<CanvasLayout>,
    ) -> Option<CanvasLayout> {
        let zoom = self.zoom;
        let fullscreen = editor.fullscreen.is_some();
        editor.canvas_frame = Frame::default();
        ui::viewer_surface(self.ui, fullscreen, |ui| {
            let size = ui
                .available_rect_before_wrap()
                .intersect(ui.clip_rect())
                .size()
                .max(egui::vec2(1., 1.));
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            let selected = editor.selected_composition();
            let (selected, composition_error) = match selected {
                Ok(selected) => (selected, None),
                Err(error) => (None, Some(error)),
            };
            let enabled = editor.canvas_input_allowed(ui, rect);
            editor.canvas_frame.input_id = enabled.then_some(response.id);
            let layout = ui
                .add_enabled_ui(enabled, |ui| {
                    paint(&mut Canvas::new(ui, &response, zoom), selected, editor)
                })
                .inner;
            if let Some(layout) = layout {
                editor.canvas_frame.layout = Some((layout, ui.ctx().pixels_per_point()));
            } else if let Some(error) = composition_error {
                canvas_message(ui, rect, error.to_string());
            } else if let Some(task) = editor.activities.view() {
                task.viewer(ui, rect);
            } else if !editor.has_hosted_tool() {
                let message = if editor.interaction_blocked() {
                    "Working…"
                } else if editor.document.visit.source.pending() {
                    "Loading photo…"
                } else if editor.document.visit.current_source.is_some() {
                    "Photo unavailable"
                } else {
                    "No photo selected"
                };
                canvas_message(ui, rect, message);
            }
            layout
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

fn preview_error(ui: &mut egui::Ui, canvas: egui::Rect, subject: &str, error: &Error) {
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(canvas)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    )
    .label(format!("{subject} unavailable: {error}"));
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

pub(super) fn report_status<'scope>(
    cx: &UiContext<'scope, Editor>,
) -> impl FnOnce(String) + 'scope {
    let cx = cx.clone();
    move |message| {
        cx.update(|editor| editor.status = message);
    }
}

impl Editor {
    pub(super) fn prepare_selected_proxy(
        &mut self,
        cached: Option<Arc<crate::scan::CameraPixels>>,
        cx: &UiContext<'_, Self>,
    ) {
        self.validate_pending_preview();
        let visit = &mut self.document.visit;
        let Some(ready) = &visit.source.ready else {
            return;
        };
        if let Some(preview) = &visit.pending_preview {
            visit.preview.set_proxy(preview.proxy.clone());
            return;
        }
        let key = ready.key.clone();
        let cx = cx.clone();
        visit.preview.prepare_proxy(
            ready.developed.clone(),
            cached,
            &cx.executor(),
            move |pixels| {
                cx.update(|editor| editor.document.thumbnails.seed_proxy(key, pixels));
            },
        );
    }

    pub(super) fn preview_status(&self) -> Option<(ui::ContextualStatus, Error)> {
        if let Some((status, error)) = self.preview_failure_status() {
            return Some((status, error.clone()));
        }
        let issue = match &self.canvas_frame.displayed {
            Some(frame) => self.display.renderer.as_ref()?.preview_issue(frame.view()),
            None => self.project_display_issue(),
        }?;
        let message = format!("{} — preview omits it", issue.summary());
        Some((
            ui::ContextualStatus::new(ui::StatusLevel::Warning, message),
            issue.cause().clone(),
        ))
    }

    pub(super) fn preview_failure_status(&self) -> Option<(ui::ContextualStatus, &Error)> {
        let displayed = self.canvas_frame.displayed.is_some();
        let error = self.document.visit.preview.failure(displayed)?;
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

        let bar_zoom = self.show_viewer_bar(ui, cx);
        let fullscreen = self.fullscreen.is_some();
        match self.document.viewer_mode {
            Mode::Lightbox if !self.document.project.sources.is_empty() => {
                ui::viewer_surface(ui, fullscreen, |ui| self.show_lightbox(ui, cx))
            }
            Mode::Photo | Mode::Lightbox => {
                let zoom = bar_zoom
                    .or(menu_zoom)
                    .or_else(|| self.photo_zoom_shortcut(ui))
                    .or(self
                        .canvas_frame
                        .preserve_anchor
                        .then_some(Zoom::PreserveAnchor));
                let mut viewer = Viewer { ui, zoom };
                if self.has_hosted_tool() {
                    self.with_current_tool(|tool, editor| tool.canvas(&mut viewer, editor, cx));
                } else if self.document.project.sources.is_empty() {
                    self.canvas_frame = Frame::default();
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
                    viewer.show(self, |canvas, selected, editor| {
                        Some(editor.show_photograph(canvas, selected?, cx))
                    });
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
        let mut viewer = Viewer {
            ui: &mut child,
            zoom: zoom_action,
        };
        self.with_current_tool(|tool, editor| tool.canvas(&mut viewer, editor, cx))
            .flatten()
    }

    /// The accepted source framing before any active crop draft, picker or review override.
    pub(super) fn source_composition(
        &self,
        source: &Source,
        area: crate::geometry::SourceRegion,
    ) -> Result<Composition, Error> {
        let photo_orientation = if self.document.visit.current_source == Some(source.id) {
            self.photo_orientation()
        } else {
            self.document.photo_orientation_for(source)
        };
        let crop = if self.document.visit.current_source == Some(source.id) {
            self.photo_crop()
        } else {
            source.crop
        };
        Composition::with_crop(
            area,
            self.document.project.input.scan_orientation(),
            photo_orientation,
            crop,
        )
    }

    pub(super) fn normal_canvas_composition(&self, area: Rect) -> Result<Composition, Error> {
        Composition::with_crop(
            area,
            self.document.project.input.scan_orientation(),
            self.photo_orientation(),
            self.photo_crop(),
        )
    }

    fn selected_composition(&self) -> Result<Option<Composition>, Error> {
        self.selected_canvas_area()
            .map(|area| self.normal_canvas_composition(area))
            .transpose()
    }

    #[cfg(test)]
    pub(super) fn canvas_composition(&mut self, area: Rect) -> Composition {
        let normal = self.normal_canvas_composition(area).unwrap();
        if self.current_tool().is_none() {
            normal
        } else {
            self.with_current_tool(|tool, _| tool.composition(normal))
                .unwrap()
        }
    }

    pub(super) fn show_photograph(
        &mut self,
        canvas: &mut Canvas<'_>,
        composition: Composition,
        cx: &UiContext<'_, Self>,
    ) -> CanvasLayout {
        let viewport = &mut self.document.visit.viewport;
        let layout = canvas.layout(viewport, composition);
        let (layout, _) = canvas.navigate(viewport, layout);
        self.paint_canvas(canvas, layout.view(), cx);
        layout
    }

    pub(super) fn paint_canvas(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        cx: &UiContext<'_, Self>,
    ) -> bool {
        if self.document.source {
            return self.paint_inspection(canvas, view, cx);
        }
        let photograph = self.document.photograph().map(|mut recipe| {
            if self.preview_bypasses_flat_field() {
                recipe.neutral.correction = None;
            }
            recipe
        });
        self.paint_photograph(canvas, view, photograph, cx)
    }

    pub(super) fn paint_inspection(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        cx: &UiContext<'_, Self>,
    ) -> bool {
        let capture = self
            .source_parameters(self.source_exposure)
            .and_then(PhotographRequest::inspection)
            .map(|capture| {
                if self.preview_bypasses_flat_field() {
                    return capture;
                }
                let correction = self.correction();
                let map = correction
                    .map()
                    .filter(|_| correction.error().is_none())
                    .cloned();
                capture.with_inspection_correction(map)
            });
        self.paint_request(canvas, view, "Source inspection", capture, cx)
    }

    pub(super) fn paint_photograph(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        photograph: Result<crate::image_recipe::ImageRecipe, Error>,
        cx: &UiContext<'_, Self>,
    ) -> bool {
        let capture = photograph.map(|recipe| PhotographRequest::Recipe(Arc::new(recipe)));
        self.paint_request(canvas, view, "Positive preview", capture, cx)
    }

    fn paint_request(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        subject: &str,
        capture: Result<PhotographRequest, Error>,
        cx: &UiContext<'_, Self>,
    ) -> bool {
        let capture = match capture {
            Ok(capture) => capture,
            Err(error) => {
                self.document.visit.preview.clear();
                preview_error(canvas.ui, view.layout.canvas, subject, &error);
                return false;
            }
        };
        let (preview, pixels, output) = self.preview_parts(cx);
        let result = preview.image(canvas.ui.ctx(), view, pixels, capture, output);
        self.canvas_frame.displayed = match result {
            Ok(Some(drawable)) => {
                let cached = drawable.cached_proxy;
                let visit = &mut self.document.visit;
                if !cached {
                    visit.pending_preview = None;
                }
                drawable.paint(canvas, |image| {
                    SelectionPaint::new(image, visit.selection_timing.clone(), cached)
                })
            }
            Ok(None) => {
                if view.visible().is_positive() {
                    canvas
                        .ui
                        .label(if self.document.visit.preview.updating(false) {
                            "Loading preview…"
                        } else {
                            "Preview unavailable"
                        });
                }
                None
            }
            Err(error) => {
                preview_error(canvas.ui, view.layout.canvas, subject, &error);
                None
            }
        };
        self.canvas_frame.displayed.is_some()
    }

    pub(super) fn preview_parts<'a, 'scope>(
        &'a mut self,
        cx: &UiContext<'scope, Self>,
    ) -> (
        &'a mut preview::PhotoPreview,
        preview::Pixels<'a>,
        preview::Output<'a, 'scope>,
    ) {
        let output = self
            .display
            .output(self.document.target(), self.allow_close, cx.executor());
        let visit = &mut self.document.visit;
        let pixels = preview::Pixels {
            native: visit.source.ready.as_ref().map(|photo| &photo.developed),
            cached: visit.pending_preview.as_ref().map(|pending| &pending.proxy),
        };
        (&mut visit.preview, pixels, output)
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
            self.file_action(FileAction::Add, ui.ctx(), cx);
        }
    }
}

/// Reference tools admit a drawable reference from their own independent acquisition.
pub(super) struct ReferenceImage {
    pub path: PathBuf,
    pub source: Arc<crate::scan::DevelopedSource>,
    pub proxy: crate::rendering::preview::GpuProxy,
}

#[derive(Default)]
pub(super) struct SourceView {
    pub ready: Option<ReferenceImage>,
    original: original_view::OriginalView,
    preview: fallback::Preview,
    #[cfg(test)]
    pub paint_observer: Option<Arc<SelectionTiming>>,
}

impl SourceView {
    #[cfg(test)]
    pub fn test_original(&self) -> &original_view::OriginalView {
        &self.original
    }
    #[cfg(test)]
    pub fn test_original_mut(&mut self) -> &mut original_view::OriginalView {
        &mut self.original
    }

    pub fn paint<'scope>(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: CanvasLayout,
        exposure: f64,
        white_balance: crate::raw::SourceWhiteBalance,
        output: preview::Output<'_, 'scope>,
        (status, report): (&mut String, impl FnOnce(String) + 'scope),
    ) -> Option<crate::rendering::preview::PaintedFrame> {
        let ReferenceImage { source, proxy, .. } = self.ready.as_ref()?;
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
            target: output.target,
            view,
            composition,
            source: source.clone(),
        });
        if let Some(renderer) = &output.display.renderer {
            self.original.request_with(
                Some(renderer),
                status,
                canvas.ui.ctx(),
                &output.executor,
                report,
            );
        }
        let original = self.original.rendered();
        let draw = layout.image.intersect(layout.canvas);
        let presentation = match &output.display.presentation {
            Ok(presentation) => presentation,
            Err(error) => {
                *status = error.to_string();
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
                    *status = error.to_string();
                    return None;
                }
            };
            let demand = fallback::Demand {
                proxy: proxy.clone(),
                frame,
                capture,
                target: output.target,
            };
            self.preview
                .request_frame(demand, output.display.renderer.clone(), &output.executor)
                .map(|rendered| (rendered, preview_mapping(layout.image, draw)))
        };
        let paint = visible.and_then(|(rendered, mapping)| {
            ImagePaint::display_frame(
                presentation,
                rendered,
                mapping,
                output.display.renderer.as_ref()?.queue().clone(),
                canvas.ui.ctx().clone(),
            )
            .map_err(|error| *status = error.to_string())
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
        let paint = SelectionPaint::new(paint, self.paint_observer.clone(), false);
        canvas
            .painter()
            .add(egui_wgpu::Callback::new_paint_callback(draw, paint));
        displayed
    }
}
