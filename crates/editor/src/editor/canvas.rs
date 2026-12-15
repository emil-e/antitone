use super::*;
use crate::{rendering::preview::PhotographRequest, viewport::CanvasLayout};

pub(super) mod area;
pub(super) mod controls;
pub(super) mod interactive;
pub(super) mod navigation;
pub(super) mod original;
pub(super) mod outline;
pub(super) mod state;

#[cfg(test)]
mod tests;

pub(super) const PROXY_EDGE: u32 = 1024;
const CROP_WORKING_EDGE: u32 = 1024;

#[derive(Default)]
pub(super) struct Frame {
    pub input_id: Option<egui::Id>,
    pub layout: Option<(CanvasLayout, f32)>,
    pub displayed: Option<crate::rendering::preview::PaintedFrame>,
    original_requested: bool,
}

#[derive(Clone, Copy)]
pub(super) enum Zoom {
    ActualSize,
    StepIn,
    StepOut,
    ToggleFit,
}

pub(super) struct Viewer<'a> {
    pub ui: &'a mut egui::Ui,
    zoom: Option<Zoom>,
}

impl Viewer<'_> {
    pub fn show<T: tool::Tool + ?Sized>(
        &mut self,
        tool: &mut T,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
        paint: impl FnOnce(
            &mut T,
            &mut Surface<'_>,
            &mut Editor,
            &UiContext<'_, Editor>,
        ) -> Option<CanvasLayout>,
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
                    paint(
                        tool,
                        &mut Surface {
                            ui,
                            response: &response,
                            zoom_action: zoom,
                            selected,
                        },
                        editor,
                        cx,
                    )
                })
                .inner;
            if let Some(layout) = layout {
                editor.canvas_frame.layout = Some((layout, ui.ctx().pixels_per_point()));
            } else if let Some(error) = composition_error {
                canvas_message(ui, rect, error.to_string());
            } else if let Some(task) = editor.activities.view() {
                task.viewer(ui, rect);
            }
            layout
        })
    }
}

/// A canvas surface; its owner chooses which image to compose on it.
pub(super) struct Surface<'a> {
    pub ui: &'a mut egui::Ui,
    pub response: &'a egui::Response,
    zoom_action: Option<Zoom>,
    selected: Option<Composition>,
}

impl Surface<'_> {
    pub fn selected(&mut self) -> Option<Canvas<'_>> {
        let composition = self.selected?;
        Some(self.image(composition))
    }

    pub fn image(&mut self, composition: Composition) -> Canvas<'_> {
        Canvas {
            ui: self.ui,
            response: self.response,
            composition,
            zoom_action: self.zoom_action,
        }
    }

    pub fn photograph(
        &mut self,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        let mut image = self.selected()?;
        let ppp = image.ui.ctx().pixels_per_point();
        let layout = editor.canvas_layout(
            image.response.rect,
            image.composition,
            ppp,
            image.zoom_action,
        );
        let (layout, _) = editor.canvas_navigation(image.ui, image.response, layout, true);
        image.paint_image(editor, layout, false, cx);
        Some(layout)
    }
}

/// Photographic endpoint requested by a canvas consumer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ImageMode {
    Photograph,
    Crop,
    SourceSample,
}

impl ImageMode {
    pub fn is_sample(self) -> bool {
        self == Self::SourceSample
    }
    pub fn inspection(self, normal: bool) -> bool {
        match self {
            Self::Photograph | Self::Crop => normal,
            Self::SourceSample => true,
        }
    }
}

/// The selected image and native canvas interaction for one immediate-mode pass.
pub(super) struct Canvas<'a> {
    pub ui: &'a mut egui::Ui,
    pub response: &'a egui::Response,
    pub composition: Composition,
    zoom_action: Option<Zoom>,
}

impl Canvas<'_> {
    pub fn layout(
        &self,
        viewport: &mut Viewport,
        relayout: impl FnMut(&mut Viewport) -> CanvasLayout,
    ) -> CanvasLayout {
        layout_with_zoom(
            viewport,
            self.ui.ctx().pixels_per_point(),
            self.zoom_action,
            relayout,
        )
    }

    pub fn paint_image(
        &mut self,
        editor: &mut Editor,
        layout: CanvasLayout,
        source_outside_frame: bool,
        cx: &UiContext<'_, Editor>,
    ) -> bool {
        let image = if source_outside_frame {
            ImageMode::Crop
        } else {
            ImageMode::Photograph
        };
        self.paint(editor, layout, image, cx)
    }

    pub fn paint_source_sample(
        &mut self,
        editor: &mut Editor,
        layout: CanvasLayout,
        cx: &UiContext<'_, Editor>,
    ) -> bool {
        self.paint(editor, layout, ImageMode::SourceSample, cx)
    }

    fn paint(
        &mut self,
        editor: &mut Editor,
        layout: CanvasLayout,
        image: ImageMode,
        cx: &UiContext<'_, Editor>,
    ) -> bool {
        editor.document.visit.canvas.last_layout = Some((layout, self.ui.ctx().pixels_per_point()));
        if let Some((draw, paint)) = editor.canvas_image(self.ui, layout, image, cx) {
            self.ui
                .painter()
                .with_clip_rect(self.response.rect)
                .add(egui_wgpu::Callback::new_paint_callback(draw, paint));
            true
        } else {
            false
        }
    }
}

fn layout_with_zoom(
    viewport: &mut Viewport,
    pixels_per_point: f32,
    action: Option<Zoom>,
    mut relayout: impl FnMut(&mut Viewport) -> CanvasLayout,
) -> CanvasLayout {
    const ZOOM_STEP: f32 = 1.25;

    let mut layout = relayout(viewport);
    let magnification = match action {
        None => return layout,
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

// The working Crop view covers the native-axis source at a bounded pitch.
fn crop_working_frame(composition: Composition) -> Result<crate::frame_raster::FrameRaster, Error> {
    let area = composition.area();
    let bounds = [
        area.width.min(CROP_WORKING_EDGE),
        area.height.min(CROP_WORKING_EDGE),
    ];
    preview_frame(composition, bounds, true)
}

fn preview_frame(
    composition: Composition,
    proxy_size: [u32; 2],
    native_axes: bool,
) -> Result<crate::frame_raster::FrameRaster, Error> {
    let composition = if native_axes {
        // Crop artwork supplies the affine mapping; retain the source outside the draft frame.
        Composition::new(
            composition.area(),
            Orientation::default(),
            Orientation::default(),
        )?
    } else {
        composition
    };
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
    pub(super) fn prepare_selected_proxy(&mut self, cx: &UiContext<'_, Self>) {
        let canvas = &mut self.document.visit.canvas;
        let Some(ready) = &canvas.ready else { return };
        let Some(display) = self
            .source_services
            .as_ref()
            .map(|services| services.display.clone())
        else {
            return;
        };
        let source = ready.developed.clone();
        #[cfg(test)]
        let gate = canvas.proxy_gate.take();
        canvas.proxy_task = cx.spawn(move |cx| async move {
            let result = async {
                #[cfg(test)]
                if let Some(gate) = gate {
                    gate.await.map_err(|_| Error::Cancelled)??;
                }
                crate::background::run(move |stop| {
                    if stop.is_cancelled() {
                        return Err(Error::Cancelled);
                    }
                    display.developed_proxy(&source, PROXY_EDGE)
                })
                .await
                .map_err(|_| Error::Gpu("Canvas proxy worker panicked".into()))?
            }
            .await;
            cx.update(|editor| {
                let canvas = &mut editor.document.visit.canvas;
                canvas.proxy_task = None;
                match result {
                    Ok(proxy) => canvas.developed_proxy = Some(proxy),
                    Err(error) => canvas.proxy_error = Some(error),
                }
            });
        });
    }

    pub(super) fn refresh_canvas_preview(&mut self) {
        if self.document.visit.canvas.ready.is_none() {
            self.document.visit.working_view.clear();
        }
        self.validate_pending_preview();
    }

    pub(super) fn show_viewer(
        &mut self,
        ui: &mut egui::Ui,
        menu_zoom: Option<Zoom>,
        cx: &UiContext<'_, Self>,
    ) -> super::thumbnails::ThumbnailProvider {
        use viewer_ui::Mode;

        self.canvas_frame.original_requested = false;
        let bar_zoom = self.show_viewer_bar(ui, cx);
        let fullscreen = self.fullscreen.is_some();
        let demand = match self.document.viewer_mode {
            Mode::Lightbox if !self.document.project.sources.is_empty() => {
                ui::viewer_surface(ui, fullscreen, |ui| self.show_lightbox(ui, cx))
            }
            Mode::Photo | Mode::Lightbox => {
                let zoom = bar_zoom
                    .or(menu_zoom)
                    .or_else(|| self.photo_zoom_shortcut(ui));
                if self.has_hosted_tool() {
                    let mut viewer = Viewer { ui, zoom };
                    self.with_current_tool(|tool, editor| tool.canvas(&mut viewer, editor, cx));
                } else {
                    ui::viewer_surface(ui, fullscreen, |ui| self.viewer_canvas(ui, zoom, cx));
                }
                super::thumbnails::ThumbnailProvider::default()
            }
        };
        if !self.canvas_frame.original_requested {
            self.observe_original(None);
        }
        demand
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

    fn canvas_layout(
        &mut self,
        canvas: egui::Rect,
        composition: Composition,
        pixels_per_point: f32,
        zoom_action: Option<Zoom>,
    ) -> CanvasLayout {
        let viewport = &mut self.active_canvas_mut().viewport;
        layout_with_zoom(viewport, pixels_per_point, zoom_action, |viewport| {
            viewport.layout_composition(canvas, composition, pixels_per_point)
        })
    }

    fn canvas_navigation(
        &mut self,
        ui: &mut egui::Ui,
        response: &egui::Response,
        geometry: CanvasLayout,
        canvas_input: bool,
    ) -> (CanvasLayout, bool) {
        let pixels_per_point = ui.ctx().pixels_per_point();
        let (geometry, panning) = if !canvas_input {
            (geometry, false)
        } else {
            self.navigate(ui, response, geometry, pixels_per_point)
        };
        self.active_canvas_mut().last_layout = Some((geometry, pixels_per_point));
        (geometry, panning)
    }

    fn canvas_calculation(&mut self, image: ImageMode) -> Result<PhotographRequest, Error> {
        let bypass = image == ImageMode::Photograph && self.preview_bypasses_flat_field();
        if image.inspection(self.canvas_inspection()) {
            return self
                .source_parameters(self.source_exposure)
                .and_then(PhotographRequest::inspection)
                .map(|capture| {
                    let map = if bypass {
                        None
                    } else {
                        let correction = self.correction();
                        correction
                            .map()
                            .filter(|_| correction.error().is_none())
                            .cloned()
                    };
                    capture.with_inspection_correction(map)
                });
        }
        let mut recipe = self.view_recipe(self.input(), self.photo_settings())?;
        if bypass {
            recipe.neutral.correction = None;
        }
        Ok(PhotographRequest::Recipe(Arc::new(recipe)))
    }

    fn canvas_image(
        &mut self,
        ui: &mut egui::Ui,
        geometry: CanvasLayout,
        image: ImageMode,
        cx: &UiContext<'_, Self>,
    ) -> Option<(egui::Rect, SelectionPaint)> {
        let pixels_per_point = ui.ctx().pixels_per_point();
        let canvas = geometry.canvas;
        let source_outside_frame = image == ImageMode::Crop;
        let inspection = image.inspection(self.canvas_inspection());
        let composition = geometry.composition;
        // The camera proxy covers the full source, not the crop's bounding region.
        let rect = geometry.image.intersect(canvas);
        // An editing frame may be offscreen at explicit zoom; no refinement raster is requested.
        let physical_frame = if source_outside_frame {
            crop_working_frame(composition).ok()?
        } else {
            geometry.physical_frame_raster(pixels_per_point)
        };
        let normal = !source_outside_frame && !image.is_sample();
        let working = normal && self.document.visit.working_view.enabled();
        let capture = match self.canvas_calculation(image) {
            Ok(capture) => capture,
            Err(error) => {
                self.document.visit.working_view.clear();
                self.active_canvas_mut().preview.clear();
                let subject = if inspection {
                    "Source inspection"
                } else {
                    "Positive preview"
                };
                preview_error(ui, canvas, subject, &error);
                return None;
            }
        };
        let target = self.preview_target();
        let demand = if image.is_sample() {
            self.source_context().map(|source| {
                let area = geometry.visible_area();
                let frame =
                    (!composition.is_exact()).then(|| geometry.frame_raster(pixels_per_point));
                let output = frame.map_or_else(
                    || geometry.output_size(area, pixels_per_point),
                    |frame| frame.output,
                );
                original_view::Demand {
                    capture: capture.clone(),
                    target,
                    view: ViewRequest {
                        area,
                        output,
                        frame,
                    },
                    composition,
                    source,
                }
            })
        } else {
            None
        };
        let precision = demand.is_some();
        self.canvas_frame.original_requested = precision;
        self.observe_original(demand);
        let rendered = match self.working_view(physical_frame, &capture, ui.ctx(), cx) {
            Ok(view) => view,
            Err(error @ Error::InvalidCalibration { .. }) => {
                preview_error(ui, canvas, "Positive preview", &error);
                return None;
            }
            Err(error) => {
                self.document.visit.working_view.presentation_failed(error);
                self.document.visit.working_view.hold(target)
            }
        };
        if precision {
            self.request_original(ui.ctx(), cx);
        }
        let full_rect = geometry.screen_region(composition.area());
        let display_rect = if source_outside_frame {
            full_rect
        } else {
            geometry.image
        };
        let draw = if source_outside_frame {
            display_rect.intersect(canvas)
        } else if working {
            geometry.physical_draw(pixels_per_point)
        } else {
            rect
        };
        let rendered = rendered.filter(|rendered| {
            // Do not show the comparison frame behind a picker using the accepted map.
            rendered.capture().correction_map().is_some() == capture.correction_map().is_some()
                && (!source_outside_frame
                    || (rendered.frame().composition == physical_frame.composition
                        && rendered.frame().min == physical_frame.min
                        && rendered.frame().max == physical_frame.max
                        && rendered.matches_photograph(&capture)))
        });
        let tool = if precision {
            self.active_canvas().original.rendered()
        } else {
            None
        };
        let preferred = tool.or(rendered).and_then(|rendered| {
            let mapping = if source_outside_frame {
                geometry.uv(draw, composition.area())
            } else {
                rendered.mapping(if working {
                    physical_frame
                } else {
                    geometry.frame_raster(pixels_per_point)
                })
            };
            self.rendered_paint(rendered, mapping, ui.ctx().clone())
        });

        let paint = if let Some(paint) = preferred {
            self.active_canvas_mut().preview.clear();
            self.document.visit.pending_preview = None;
            Some(SelectionPaint::new(
                paint,
                self.active_canvas().selection_timing.clone(),
                false,
            ))
        } else {
            self.fallback_paint(geometry, &capture, source_outside_frame, ui.ctx(), cx)
        };
        let Some(paint) = paint else {
            let canvas = self.active_canvas();
            let working = &self.document.visit.working_view;
            ui.label(
                if canvas.proxy_task.is_some()
                    || canvas.preview.pending()
                    || (working.updating && working.error.is_none())
                {
                    "Loading preview…"
                } else {
                    "Preview unavailable"
                },
            );
            return None;
        };
        let size =
            [draw.width(), draw.height()].map(|v| (v * pixels_per_point).round().max(1.) as u32);
        self.canvas_frame.displayed = paint.displayed(size);
        Some((draw, paint))
    }

    fn fallback_paint(
        &mut self,
        geometry: CanvasLayout,
        capture: &PhotographRequest,
        source_outside_frame: bool,
        context: &egui::Context,
        cx: &UiContext<'_, Self>,
    ) -> Option<SelectionPaint> {
        let visit = &self.document.visit;
        let cached = visit.pending_preview.as_ref();
        let proxy = cached
            .map(|preview| &preview.proxy)
            .or(visit.canvas.developed_proxy.as_ref())?
            .clone();
        let cached_proxy = cached.is_some();
        let paint =
            self.preview_paint(&proxy, geometry, capture, source_outside_frame, context, cx)?;
        let timing = self.active_canvas().selection_timing.clone();
        Some(SelectionPaint::new(paint, timing, cached_proxy))
    }

    fn rendered_paint(
        &mut self,
        rendered: Arc<crate::rendering::preview::DisplayFrame>,
        mapping: crate::geometry::TextureMapping,
        context: egui::Context,
    ) -> Option<ImagePaint> {
        let presentation = match &self.presentation {
            Ok(presentation) => presentation,
            Err(error) => {
                self.document
                    .visit
                    .working_view
                    .presentation_failed(error.clone());
                return None;
            }
        };
        let queue = self.document.visit.working_view.queue()?.clone();
        match ImagePaint::display_frame(
            presentation,
            rendered.clone(),
            mapping,
            queue.clone(),
            context.clone(),
        ) {
            Ok(paint) => Some(paint),
            Err(error) => {
                self.document.visit.working_view.presentation_failed(error);
                let retained = rendered.retained_mapping();
                ImagePaint::display_frame(presentation, rendered, retained, queue, context).ok()
            }
        }
    }

    /// Grade the camera proxy through the physical-view renderer. Crop editing retains the
    /// whole source and maps it beneath the draft frame; other previews compose before grading.
    fn preview_paint(
        &mut self,
        proxy: &crate::rendering::preview::GpuProxy,
        geometry: CanvasLayout,
        capture: &PhotographRequest,
        source_outside_frame: bool,
        context: &egui::Context,
        cx: &UiContext<'_, Self>,
    ) -> Option<ImagePaint> {
        if capture.correction_map().is_some() && self.correction().pending() {
            self.active_canvas_mut().preview.clear();
            return None;
        }
        let working = &self.document.visit.working_view;
        let queue = working.queue()?.clone();
        let kernels = working
            .kernels
            .get()
            .filter(|_| !matches!(&working.error, Some(Error::GpuOutOfMemory(_))))
            .cloned();
        let frame = preview_frame(geometry.composition, proxy.size(), source_outside_frame).ok()?;
        let demand = canvas_view::PreviewDemand {
            proxy: proxy.clone(),
            frame,
            capture: capture.clone(),
            target: self.preview_target(),
        };
        let rendered = self
            .active_canvas_mut()
            .preview
            .request_frame(demand, kernels, &queue, cx)?;
        let mapping = if source_outside_frame {
            let area = frame.composition.area();
            let draw = geometry.screen_region(area).intersect(geometry.canvas);
            geometry.uv(draw, area)
        } else {
            preview_mapping(geometry.image, geometry.image.intersect(geometry.canvas))
        };
        self.rendered_paint(rendered, mapping, context.clone())
    }

    pub(super) fn viewer_canvas(
        &mut self,
        ui: &mut egui::Ui,
        zoom_action: Option<Zoom>,
        cx: &UiContext<'_, Self>,
    ) {
        ui.push_id("viewer-canvas", |ui| {
            self.canvas_contents(ui, zoom_action, cx)
        });
    }

    fn canvas_contents(
        &mut self,
        ui: &mut egui::Ui,
        zoom_action: Option<Zoom>,
        cx: &UiContext<'_, Self>,
    ) {
        self.canvas_frame = Frame::default();
        let available = ui
            .available_rect_before_wrap()
            .intersect(ui.clip_rect())
            .size()
            .max(egui::vec2(1., 1.));
        let empty = self.document.project.sources.is_empty();
        let sense = if empty {
            egui::Sense::hover()
        } else {
            egui::Sense::click_and_drag()
        };
        let (canvas, response) = ui.allocate_exact_size(available, sense);

        let pixels_per_point = ui.ctx().pixels_per_point();
        let canvas_input = !empty && self.canvas_input_allowed(ui, canvas);
        self.canvas_frame.input_id = canvas_input.then_some(response.id);
        let composition = match self.selected_composition() {
            Ok(Some(composition)) => composition,
            Err(error) => {
                canvas_message(ui, canvas, error);
                return;
            }
            Ok(None) => {
                if let Some(view) = self.activities.view() {
                    view.viewer(ui, canvas);
                } else if self.interaction_blocked() {
                    canvas_message(ui, canvas, "Working…");
                } else if empty {
                    self.empty_viewer(ui, canvas, cx);
                } else {
                    let message = if self.document.visit.source.pending() {
                        "Loading photo…"
                    } else if self.document.visit.current_source.is_some() {
                        "Photo unavailable"
                    } else {
                        "No photo selected"
                    };
                    canvas_message(ui, canvas, message);
                }
                return;
            }
        };
        let geometry = self.canvas_layout(canvas, composition, pixels_per_point, zoom_action);
        let (geometry, _) = self.canvas_navigation(ui, &response, geometry, canvas_input);
        self.canvas_frame.layout = Some((geometry, pixels_per_point));
        if let Some((draw, paint)) = self.canvas_image(ui, geometry, ImageMode::Photograph, cx) {
            ui.painter()
                .with_clip_rect(canvas)
                .add(egui_wgpu::Callback::new_paint_callback(draw, paint));
        }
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
    pub source: Ready,
    pub proxy: crate::rendering::preview::GpuProxy,
}

#[derive(Default)]
pub(super) struct SourceView {
    pub ready: Option<ReferenceImage>,
    original: original_view::OriginalView,
    preview: canvas_view::Preview,
    #[cfg(test)]
    pub paint_observer: Option<Arc<SelectionTiming>>,
}

impl SourceView {
    pub fn source(&self) -> Option<source::Context> {
        let ready = &self.ready.as_ref()?.source;
        Some(source::Context {
            source: ready.developed.clone(),
            reference: ready.reference.clone(),
            correction: Default::default(),
        })
    }
    #[cfg(test)]
    pub fn test_original(&self) -> &original_view::OriginalView {
        &self.original
    }
    #[cfg(test)]
    pub fn test_original_mut(&mut self) -> &mut original_view::OriginalView {
        &mut self.original
    }

    pub fn paint(
        &mut self,
        canvas: &mut Canvas<'_>,
        layout: CanvasLayout,
        editor: &mut Editor,
        services: Option<&source::Services>,
        cx: &UiContext<'_, Editor>,
    ) -> bool {
        let Some(ReferenceImage {
            source: ready,
            proxy,
        }) = &self.ready
        else {
            return false;
        };
        let preview = ready
            .developed
            .metadata()
            .source_preview(ready.developed.white_balance());
        let capture = match editor
            .source_preview_parameters(preview, editor.source_exposure)
            .and_then(PhotographRequest::inspection)
        {
            Ok(capture) => capture,
            Err(error) => {
                canvas
                    .ui
                    .label(format!("Source inspection unavailable: {error}"));
                return false;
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
            target: editor.preview_target(),
            view,
            composition,
            source: self.source().expect("prepared source"),
        });
        if let Some(services) = services {
            self.original
                .request_with(Some(services), &mut editor.status, canvas.ui.ctx(), cx);
        }
        let original = self.original.rendered();
        let draw = layout.image.intersect(layout.canvas);
        let presentation = match &editor.presentation {
            Ok(presentation) => presentation,
            Err(error) => {
                editor.status = error.to_string();
                canvas.ui.label("Preview unavailable");
                return false;
            }
        };
        let visible = if let Some(rendered) = original {
            self.preview.clear();
            let mapping = rendered.mapping(layout.frame_raster(ppp));
            Some((rendered, mapping))
        } else {
            let frame = match preview_frame(composition, proxy.size(), false) {
                Ok(frame) => frame,
                Err(error) => {
                    editor.status = error.to_string();
                    return false;
                }
            };
            let working = &editor.document.visit.working_view;
            let demand = canvas_view::PreviewDemand {
                proxy: proxy.clone(),
                frame,
                capture,
                target: editor.preview_target(),
            };
            let queue = services
                .map(|services| &services.queue)
                .or_else(|| working.queue());
            queue.and_then(|queue| {
                let rendered = self.preview.request_frame(
                    demand,
                    working.kernels.get().cloned(),
                    queue,
                    cx,
                )?;
                Some((rendered, preview_mapping(layout.image, draw)))
            })
        };
        let paint = visible.and_then(|(rendered, mapping)| {
            ImagePaint::display_frame(
                presentation,
                rendered,
                mapping,
                editor.document.visit.working_view.queue()?.clone(),
                canvas.ui.ctx().clone(),
            )
            .map_err(|error| editor.status = error.to_string())
            .ok()
        });
        let Some(paint) = paint else {
            canvas.ui.label(if self.preview.pending() {
                "Loading preview…"
            } else {
                "Preview unavailable"
            });
            return false;
        };
        let size = [draw.width(), draw.height()].map(|v| (v * ppp).round().max(1.) as u32);
        editor.canvas_frame.displayed = paint.displayed(size);
        #[cfg(test)]
        let paint = SelectionPaint::new(paint, self.paint_observer.clone(), false);
        canvas
            .ui
            .painter()
            .with_clip_rect(layout.canvas)
            .add(egui_wgpu::Callback::new_paint_callback(draw, paint));
        true
    }
}
