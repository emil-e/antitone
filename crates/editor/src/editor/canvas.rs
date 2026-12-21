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

/// The output and submission record borrowed for this paint. A standalone
/// surface needs neither a filmstrip cache nor selection instrumentation.
pub(super) struct Target<'a, 'scope> {
    output: preview::Output<'a, 'scope>,
    frame: &'a mut Frame,
    selection: Option<Selection<'a>>,
    source_exposure: f64,
    source_white_balance: crate::raw::SourceWhiteBalance,
}

struct Selection<'a> {
    visit: std::sync::Weak<()>,
    pending: &'a mut Option<thumbnails::SelectedPreview>,
    timing: Option<Arc<SelectionTiming>>,
    inspect: bool,
    cache: &'a crate::source::SourceCache,
    correction: Option<correction::Handle>,
}

enum Subject {
    Photograph,
    Edited(Result<PhotographRequest, Error>),
    Inspection,
}

impl Selection<'_> {
    fn matches(&self, viewer: &viewer::Handle) -> bool {
        viewer
            .lifetime()
            .is_some_and(|visit| visit.ptr_eq(&self.visit))
    }
}

impl<'a, 'scope> Target<'a, 'scope> {
    pub(super) fn new(output: preview::Output<'a, 'scope>, frame: &'a mut Frame) -> Self {
        Self {
            output,
            frame,
            selection: None,
            source_exposure: 0.,
            source_white_balance: Default::default(),
        }
    }

    pub(super) fn paint_source(
        self,
        view: &mut SourceView,
        canvas: &mut Canvas<'_>,
        layout: CanvasLayout,
        status: &status::Handle,
    ) {
        self.frame.displayed = view.paint(
            canvas,
            layout,
            self.source_exposure,
            self.source_white_balance,
            self.output,
            status,
        );
    }

    pub(super) fn composition(&self, viewer: &viewer::Handle) -> Option<Composition> {
        let provisional = self
            .selection
            .as_ref()
            .filter(|s| s.matches(viewer))
            .and_then(|s| s.pending.as_ref())
            .map(thumbnails::SelectedPreview::area);
        viewer.composition(provisional)
    }

    pub(super) fn paint(
        self,
        viewer: &viewer::Handle,
        canvas: &mut Canvas<'_>,
        view: ImageView,
    ) -> bool {
        self.submit(viewer, canvas, view, Subject::Photograph)
    }

    pub(super) fn paint_inspection(
        self,
        viewer: &viewer::Handle,
        canvas: &mut Canvas<'_>,
        view: ImageView,
    ) -> bool {
        self.submit(viewer, canvas, view, Subject::Inspection)
    }

    pub(super) fn paint_photograph(
        self,
        viewer: &viewer::Handle,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        photograph: Result<crate::image_recipe::ImageRecipe, Error>,
    ) -> bool {
        let capture = photograph.map(|recipe| PhotographRequest::Recipe(Arc::new(recipe)));
        self.submit(viewer, canvas, view, Subject::Edited(capture))
    }

    fn inspection_request(
        &self,
        viewer: &viewer::Handle,
        selection: Option<&Selection<'_>>,
    ) -> Result<PhotographRequest, Error> {
        let (input, preview) = viewer.inspection_input(selection.map(|s| s.cache))?;
        let parameters = controls::source_preview_parameters(
            &input,
            preview,
            self.source_exposure,
            self.source_white_balance,
        )?;
        let request = PhotographRequest::inspection(parameters)?;
        let map = match selection {
            Some(selection) => {
                let Some(handle) = &selection.correction else {
                    return Ok(request);
                };
                let correction = handle.resolve(input.flat_field()).map_err(Error::Gpu)?;
                correction
                    .map()
                    .filter(|_| correction.error().is_none())
                    .cloned()
            }
            None => input.flat_field().map(|settings| settings.map.clone()),
        };
        Ok(request.with_inspection_correction(map))
    }

    fn submit(
        mut self,
        viewer: &viewer::Handle,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        subject: Subject,
    ) -> bool {
        // A tool may paint a different viewer into this surface. Only the
        // selected visit can use or retire its provisional upload.
        let selection = self.selection.take().filter(|s| s.matches(viewer));
        let subject = if selection.as_ref().is_some_and(|s| s.inspect) {
            Subject::Inspection
        } else {
            subject
        };
        let (subject, capture) = match subject {
            Subject::Inspection => (
                "Source inspection",
                self.inspection_request(viewer, selection.as_ref()),
            ),
            Subject::Photograph => (
                "Positive preview",
                viewer
                    .photograph()
                    .map(|recipe| PhotographRequest::Recipe(Arc::new(recipe))),
            ),
            Subject::Edited(request) => ("Positive preview", request),
        };
        let cached = selection
            .as_ref()
            .and_then(|s| s.pending.as_ref())
            .map(|p| &p.proxy);
        let result = viewer.image(canvas.ui.ctx(), view, cached, capture, self.output);
        self.frame.displayed = match result {
            Ok(Some(drawable)) => match selection {
                Some(selection) => {
                    let cached = drawable.cached_proxy;
                    if !cached {
                        *selection.pending = None;
                    }
                    drawable.paint(canvas, |image| {
                        SelectionPaint::new(image, selection.timing, cached)
                    })
                }
                None => drawable.paint(canvas, |image| image),
            },
            Ok(None) => {
                if view.visible().is_positive() {
                    canvas.ui.label(if viewer.updating() {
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
        self.frame.displayed.is_some()
    }
}

impl Editor {
    fn show_canvas(
        &mut self,
        ui: &mut egui::Ui,
        zoom: Option<Zoom>,
        cx: &UiContext<'_, Self>,
    ) -> Option<CanvasLayout> {
        self.update_mask_access();
        let zoom = zoom.or_else(|| {
            self.canvas_frame
                .preserve_anchor
                .then_some(Zoom::PreserveAnchor)
        });
        let fullscreen = self.fullscreen.is_some();
        self.canvas_frame = Frame::default();
        ui::viewer_surface(ui, fullscreen, |ui| {
            let size = ui
                .available_rect_before_wrap()
                .intersect(ui.clip_rect())
                .size()
                .max(egui::vec2(1., 1.));
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
            let selected = self.selected_composition();
            let (selected, composition_error) = match selected {
                Ok(selected) => (selected, None),
                Err(error) => (None, Some(error)),
            };
            let enabled = self.canvas_input_allowed(ui, rect);
            self.canvas_frame.input_id = enabled.then_some(response.id);
            let layout = ui
                .add_enabled_ui(enabled, |ui| {
                    let mut canvas = Canvas::new(ui, &response, zoom);
                    if self.has_hosted_tool() {
                        self.document
                            .tools
                            .handle()
                            .canvas(&mut canvas, selected, self, cx)
                    } else {
                        Some(self.show_photograph(&mut canvas, selected?, cx))
                    }
                })
                .inner;
            if let Some(layout) = layout {
                self.canvas_frame.layout = Some((layout, ui.ctx().pixels_per_point()));
            } else if let Some(error) = composition_error {
                canvas_message(ui, rect, error.to_string());
            } else if let Some(task) = self.activities.view() {
                task.viewer(ui, rect);
            } else if !self.has_hosted_tool() {
                let message = if self.interaction_blocked() {
                    "Working…"
                } else if self.document.viewer.loading() {
                    "Loading photo…"
                } else if self.document.viewer.id().is_some() {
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

impl Editor {
    pub(super) fn preview_status(&self) -> Option<(ui::ContextualStatus, Error)> {
        if let Some((status, error)) = self.preview_failure_status() {
            return Some((status, error));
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

    pub(super) fn preview_failure_status(&self) -> Option<(ui::ContextualStatus, Error)> {
        let displayed = self.canvas_frame.displayed.is_some();
        let error = self.document.viewer.failure(displayed)?;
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
        let empty = self.document.accepted().project.sources.is_empty();
        match self.document.viewer_mode {
            Mode::Lightbox if !empty => {
                ui::viewer_surface(ui, fullscreen, |ui| self.show_lightbox(ui, cx))
            }
            Mode::Photo | Mode::Lightbox => {
                let zoom = bar_zoom
                    .or(menu_zoom)
                    .or_else(|| self.photo_zoom_shortcut(ui));
                if !self.has_hosted_tool() && empty {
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
        if self.document.viewer.id() == Some(source.id) {
            return self.document.viewer.framing(area);
        }
        Composition::with_crop(
            area,
            self.document.project_snapshot().input.scan_orientation(),
            self.document.accepted().photo_orientation_for(source),
            source.crop,
        )
    }

    fn selected_composition(&self) -> Result<Option<Composition>, Error> {
        self.selected_canvas_area()
            .map(|area| self.document.viewer.framing(area))
            .transpose()
    }

    pub(super) fn show_photograph(
        &mut self,
        canvas: &mut Canvas<'_>,
        composition: Composition,
        cx: &UiContext<'_, Self>,
    ) -> CanvasLayout {
        let layout = self.document.viewer.navigate(canvas, composition);
        self.paint_canvas(canvas, layout.view(), cx);
        layout
    }

    pub(super) fn paint_canvas(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        cx: &UiContext<'_, Self>,
    ) -> bool {
        if !self.document.source && self.document.flat.preview_bypassed() {
            let photograph = self.document.photograph().map(|mut recipe| {
                recipe.neutral.correction = None;
                recipe
            });
            return self.paint_photograph(canvas, view, photograph, cx);
        }
        let viewer = self.document.viewer.handle();
        self.canvas_target(cx).paint(&viewer, canvas, view)
    }

    pub(super) fn canvas_target<'scope>(
        &mut self,
        cx: &UiContext<'scope, Self>,
    ) -> Target<'_, 'scope> {
        self.target(cx, self.document.source)
    }

    fn target<'scope>(
        &mut self,
        cx: &UiContext<'scope, Self>,
        inspect: bool,
    ) -> Target<'_, 'scope> {
        let correction = (!self.document.flat.preview_bypassed())
            .then(|| self.document.correction.handle(self.correction_cache()));
        let output = self
            .display
            .output(self.document.target(), self.allow_close, cx.executor());
        let mut target = Target::new(output, &mut self.canvas_frame);
        target.source_exposure = self.source_exposure;
        target.source_white_balance = self.source_white_balance;
        target.selection = Some(Selection {
            visit: self.document.viewer.lifetime(),
            pending: &mut self.document.visit.pending_preview,
            timing: self.document.visit.selection_timing.clone(),
            inspect,
            cache: &self.document.cache,
            correction,
        });
        target
    }

    pub(super) fn paint_photograph(
        &mut self,
        canvas: &mut Canvas<'_>,
        view: ImageView,
        photograph: Result<crate::image_recipe::ImageRecipe, Error>,
        cx: &UiContext<'_, Self>,
    ) -> bool {
        let viewer = self.document.viewer.handle();
        self.target(cx, false)
            .paint_photograph(&viewer, canvas, view, photograph)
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

    fn paint<'scope>(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: CanvasLayout,
        exposure: f64,
        white_balance: crate::raw::SourceWhiteBalance,
        output: preview::Output<'_, 'scope>,
        status: &status::Handle,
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
            self.original
                .request_with(Some(renderer), status, canvas.ui.ctx(), &output.executor);
        }
        let original = self.original.rendered();
        let draw = layout.image.intersect(layout.canvas);
        let presentation = match &output.display.presentation {
            Ok(presentation) => presentation,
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
        let paint = SelectionPaint::new(paint, self.paint_observer.clone(), false);
        canvas
            .painter()
            .add(egui_wgpu::Callback::new_paint_callback(draw, paint));
        displayed
    }
}
