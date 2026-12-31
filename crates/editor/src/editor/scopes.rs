//! Scope controls and GPU traces for one instrument panel.
use super::{canvas::ImageRequest, ui};
use crate::{
    application::Executor,
    rendering::{OutputTarget, preview::PreviewRenderer},
    scopes::{Basis, Plot, Settings, references},
};
use std::sync::Arc;

mod paint;
mod reduction;
use paint::{TraceChannel, TracePaint};
use reduction::Reduction;

/// Share of the column width given to the scope plot; the rest stays with the stage controls.
pub(super) const DEFAULT_HEIGHT_RATIO: f32 = 0.6;

const MAX_ZOOM_STEP: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScopeKind {
    Vector,
    Balance,
    Waveform,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VectorMode {
    Display,
    Scene,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Waveform {
    Rgb,
    Luma,
}

pub(super) struct Scopes {
    pub(super) visible: bool,
    kind: ScopeKind,
    vector: VectorMode,
    vector_monochrome: bool,
    balance_monochrome: bool,
    waveform: Waveform,
    luma_monochrome: bool,
    zoom_step: usize,
    wheel_remainder: f32,
    pub(super) height_ratio: f32,
    reduction: Result<Reduction, String>,
}

impl Default for Scopes {
    fn default() -> Self {
        Self {
            visible: true,
            kind: ScopeKind::Vector,
            vector: VectorMode::Display,
            vector_monochrome: false,
            balance_monochrome: false,
            waveform: Waveform::Rgb,
            luma_monochrome: false,
            zoom_step: 0,
            wheel_remainder: 0.,
            height_ratio: DEFAULT_HEIGHT_RATIO,
            reduction: Err("No GPU device".into()),
        }
    }
}

pub(super) struct Slot {
    painter: egui::Painter,
    plot: egui::Rect,
    trace_well: egui::Rect,
    response: egui::Response,
}

impl Scopes {
    pub(super) fn new(renderer: Arc<PreviewRenderer>) -> Self {
        Self {
            reduction: Reduction::new(renderer),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn status(
        &self,
        input: &ImageRequest,
        settings: Settings,
    ) -> Option<Result<(), String>> {
        self.reduction.as_ref().unwrap().status(input, settings)
    }

    #[cfg(test)]
    pub(super) fn reduction_count(&self) -> u64 {
        self.reduction.as_ref().unwrap().reductions
    }

    #[cfg(test)]
    pub(super) fn trace(&self) -> Option<&wgpu::Buffer> {
        self.reduction.as_ref().unwrap().trace()
    }

    pub(super) fn settings(&self, target: OutputTarget) -> Settings {
        let plot = match self.kind {
            ScopeKind::Vector => match self.vector {
                VectorMode::Display => Plot::Vector,
                VectorMode::Scene => Plot::SceneVector,
            },
            ScopeKind::Balance => Plot::Balance,
            ScopeKind::Waveform => match self.waveform {
                Waveform::Rgb => Plot::Rgb,
                Waveform::Luma => Plot::Luma,
            },
        };
        Settings {
            target,
            plot,
            amplification: if plot.is_vector() { self.gain() } else { 1 },
        }
    }

    fn gain(&self) -> u32 {
        1 << self.zoom_step
    }

    fn header(&mut self, ui: &mut egui::Ui) {
        use ui::{INSPECTOR_ROW_HEIGHT, SegmentLayout, Segments, icons};

        let row_height = INSPECTOR_ROW_HEIGHT;
        let selector = Segments {
            choices: &[
                (ScopeKind::Vector, icons::Icon::Vectorscope, "Vectorscope"),
                (ScopeKind::Balance, icons::Icon::BalanceScope, "Balance"),
                (ScopeKind::Waveform, icons::Icon::Waveform, "Waveform"),
            ],
            height: row_height,
            layout: SegmentLayout::Compact,
        };
        icons::row_at(ui, row_height, |ui| {
            let was_visible = self.visible;
            let gap = ui.spacing().item_spacing.x;
            let tools_width = row_height + selector.width(ui) + 3. * gap;
            let heading_width = if was_visible {
                (ui.available_width() - tools_width).max(1.)
            } else {
                ui.available_width()
            };
            ui::section_disclosure(ui, "Scopes", &mut self.visible, heading_width);
            if was_visible != self.visible {
                ui.ctx().request_repaint();
            }
            if !was_visible || !self.visible {
                return;
            }

            self.options(ui);
            ui.add_space(gap);
            selector.show(ui, &mut self.kind);
        });
    }

    fn options(&mut self, ui: &mut egui::Ui) {
        let name = match self.kind {
            ScopeKind::Vector => "Vectorscope settings",
            ScopeKind::Balance => "Balance settings",
            ScopeKind::Waveform => "Waveform settings",
        };
        let button = ui::icons::button_at(
            ui,
            ui::icons::Icon::Inspection,
            true,
            name,
            name,
            ui::INSPECTOR_ROW_HEIGHT,
        );
        ui::control_popover(&button, |ui| {
            egui::Frame::new()
                .inner_margin(4)
                .show(ui, |ui| self.option_rows(ui));
        });
    }

    fn option_rows(&mut self, ui: &mut egui::Ui) {
        use ui::{Icon, SegmentLayout, Segments};

        ui.spacing_mut().item_spacing.y = 8.;
        let monochrome = match self.kind {
            ScopeKind::Vector => {
                ui.set_width(192.);
                Segments {
                    choices: &[
                        (VectorMode::Display, Icon::Rendering, "Display"),
                        (VectorMode::Scene, Icon::Photo, "Scene"),
                    ],
                    height: ui::INSPECTOR_ROW_HEIGHT,
                    layout: SegmentLayout::Fill,
                }
                .show(ui, &mut self.vector)
                .on_hover_text(
                    "Display measures the preview target. Scene measures log colour before film effects and rendering.",
                );
                &mut self.vector_monochrome
            }
            ScopeKind::Balance => &mut self.balance_monochrome,
            ScopeKind::Waveform => {
                ui.set_width(192.);
                Segments {
                    choices: &[
                        (Waveform::Rgb, Icon::Colour, "RGB"),
                        (Waveform::Luma, Icon::Monochrome, "Luma"),
                    ],
                    height: ui::INSPECTOR_ROW_HEIGHT,
                    layout: SegmentLayout::Fill,
                }
                .show(ui, &mut self.waveform);
                if self.waveform == Waveform::Rgb {
                    return;
                }
                &mut self.luma_monochrome
            }
        };
        ui.checkbox(monochrome, "Monochrome");
    }

    fn zoom_by(&mut self, steps: isize) {
        self.zoom_step = self
            .zoom_step
            .saturating_add_signed(steps)
            .min(MAX_ZOOM_STEP);
    }

    fn wheel_zoom(&mut self, ui: &egui::Ui, plot: egui::Rect) {
        if self.kind != ScopeKind::Vector || !ui.is_enabled() || !ui.rect_contains_pointer(plot) {
            self.wheel_remainder = 0.;
            return;
        }

        ui.input(|input| {
            for event in &input.raw.events {
                let egui::Event::MouseWheel {
                    unit,
                    delta,
                    phase,
                    modifiers,
                } = event
                else {
                    continue;
                };
                if !modifiers.is_none() || delta.x.abs() > delta.y.abs() {
                    continue;
                }
                if *phase == egui::TouchPhase::Start {
                    self.wheel_remainder = 0.;
                }
                // A wheel line is one step. Accumulate high-resolution point input
                // instead of zooming a full step for every trackpad event.
                let steps = match unit {
                    egui::MouseWheelUnit::Point => delta.y / 32.,
                    egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => delta.y,
                } + self.wheel_remainder;
                self.zoom_by(steps as isize);
                self.wheel_remainder =
                    if matches!(phase, egui::TouchPhase::End | egui::TouchPhase::Cancel)
                        || (self.zoom_step == 0 && steps < 0.)
                        || (self.zoom_step == MAX_ZOOM_STEP && steps > 0.)
                    {
                        0.
                    } else {
                        steps.fract()
                    };
            }
        });
    }

    fn zoom_rail(&mut self, ui: &mut egui::Ui, plot: egui::Rect) -> egui::Rect {
        use ui::{INSPECTOR_ROW_HEIGHT, icons};

        let size = INSPECTOR_ROW_HEIGHT;
        let inset = 3.;
        let rail = egui::Rect::from_min_max(
            egui::pos2(plot.right() - size - inset, plot.top() + inset),
            plot.right_bottom() - egui::Vec2::splat(inset),
        );
        let mut rail_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("vector-zoom")
                .max_rect(rail)
                .layout(egui::Layout::top_down(egui::Align::Center)),
        );
        rail_ui.set_clip_rect(ui.clip_rect().intersect(plot));
        rail_ui.spacing_mut().item_spacing.y = 0.;

        let zoom_in = icons::button_at(
            &mut rail_ui,
            icons::Icon::ZoomIn,
            self.zoom_step < MAX_ZOOM_STEP,
            "Zoom in on vectorscope",
            "Zoom in on vectorscope",
            size,
        )
        .clicked();
        rail_ui.label(ui::instrument_readout(&format!("{}×", self.gain()), 11.));
        let zoom_out = icons::button_at(
            &mut rail_ui,
            icons::Icon::ZoomOut,
            self.zoom_step > 0,
            "Zoom out on vectorscope",
            "Zoom out on vectorscope",
            size,
        )
        .clicked();
        if zoom_in || zoom_out {
            self.zoom_by(if zoom_in { 1 } else { -1 });
            self.wheel_remainder = 0.;
            ui.ctx().request_repaint();
        }

        egui::Rect::from_min_max(plot.min, egui::pos2(rail.left() - inset, plot.bottom()))
    }

    pub(super) fn layout(&mut self, ui: &mut egui::Ui, reserved_height: f32) -> Option<Slot> {
        egui::Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .inner_margin(4)
            .show(ui, |ui| self.panel(ui, reserved_height))
            .inner
    }

    fn panel(&mut self, ui: &mut egui::Ui, reserved_height: f32) -> Option<Slot> {
        self.header(ui);
        if !self.visible {
            self.wheel_remainder = 0.;
            return None;
        }
        let width = ui.available_width();
        // Keep a usable inspector scroll region below the independent scope chrome.
        let max_height =
            (ui.available_height() - reserved_height - 8. - ui.spacing().item_spacing.y).max(96.);
        let height = (width * self.height_ratio).clamp(96., max_height);
        let (plot, response) =
            ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
        let plot_response = response;
        ui.painter()
            .rect_filled(plot, 3., egui::Color32::from_gray(6));
        self.wheel_zoom(ui, plot);
        let trace_well = if self.kind == ScopeKind::Vector {
            self.zoom_rail(ui, plot)
        } else {
            plot
        };

        let (divider, response) =
            ui.allocate_exact_size(egui::vec2(width, 6.), egui::Sense::click_and_drag());
        let response = response
            .on_hover_cursor(egui::CursorIcon::ResizeVertical)
            .on_hover_text("Drag to resize scopes; double-click to reset.");
        if response.double_clicked() {
            self.height_ratio = DEFAULT_HEIGHT_RATIO;
            ui.ctx().request_repaint();
        } else if response.dragged() && response.drag_delta().y != 0. {
            self.height_ratio = (height + response.drag_delta().y).clamp(96., max_height) / width;
            ui.ctx().request_repaint();
        }
        let stroke = egui::Stroke::new(
            1.,
            egui::Color32::from_gray(if response.hovered() || response.dragged() {
                120
            } else {
                65
            }),
        );
        ui.painter()
            .line_segment([divider.left_center(), divider.right_center()], stroke);
        ui.painter().line_segment(
            [
                divider.center() - egui::vec2(12., 0.),
                divider.center() + egui::vec2(12., 0.),
            ],
            egui::Stroke::new(2., stroke.color),
        );
        Some(Slot {
            painter: ui.painter().with_clip_rect(ui.clip_rect()),
            plot,
            trace_well,
            response: plot_response,
        })
    }

    /// Layout precedes the viewer; evaluation follows the requested photograph,
    /// even if the viewer is still showing an earlier frame.
    pub(super) fn paint(
        &mut self,
        slot: Option<Slot>,
        input: Option<&ImageRequest>,
        executor: &Executor<'_>,
    ) {
        let Some((slot, input)) = slot.zip(input) else {
            if let Ok(reduction) = &mut self.reduction {
                reduction.clear();
            }
            return;
        };
        let settings = self.settings(input.target());
        let reduction = match &mut self.reduction {
            Ok(reduction) => reduction,
            Err(error) => {
                scope_notice(
                    &slot.painter,
                    slot.trace_well,
                    "Scopes unavailable".into(),
                    egui::Color32::LIGHT_RED,
                    egui::Align2::CENTER_CENTER,
                );
                slot.response.on_hover_text(error.as_str());
                return;
            }
        };
        let result = reduction.show(input, settings, executor);
        let painter = slot.painter.with_clip_rect(slot.plot);
        let paint = result.as_ref().ok().and_then(Option::as_ref);
        let mut trace = slot.trace_well.shrink(2.);
        match settings.plot {
            Plot::Balance => balance(&painter, trace, paint, self.balance_monochrome),
            Plot::Vector | Plot::SceneVector => {
                let side = trace.height().min(trace.width());
                let center_x = slot.plot.center().x.min(trace.right() - side * 0.5);
                trace = egui::Rect::from_center_size(
                    egui::pos2(center_x, trace.center().y),
                    egui::Vec2::splat(side),
                );
                draw_trace(
                    &painter,
                    trace,
                    paint,
                    if settings.plot == Plot::SceneVector {
                        TraceChannel::SceneVector
                    } else {
                        TraceChannel::DisplayVector
                    },
                    self.vector_monochrome,
                );
                vector_graticule(&painter, trace, settings);
            }
            Plot::Rgb | Plot::Luma => {
                trace.min.x += if settings.target.is_hdr() { 44. } else { 24. };
                // Leave room for the endpoint labels.
                trace.min.y += 4.;
                trace.max.y -= 4.;
                let (channel, monochrome) = if settings.plot == Plot::Luma {
                    (TraceChannel::Luma, self.luma_monochrome)
                } else {
                    (TraceChannel::Rgb, false)
                };
                draw_trace(&painter, trace, paint, channel, monochrome);
                waveform_graticule(&painter, trace, settings.target);
            }
        }
        if let Err(error) = result
            && scope_notice(
                &slot.painter,
                slot.trace_well,
                error.clone(),
                egui::Color32::LIGHT_RED,
                egui::Align2::LEFT_BOTTOM,
            )
        {
            slot.response.on_hover_text(error);
        }
    }
}

fn draw_trace(
    painter: &egui::Painter,
    rect: egui::Rect,
    paint: Option<&TracePaint>,
    channel: TraceChannel,
    monochrome: bool,
) {
    if let Some(paint) = paint {
        painter.add(egui_wgpu::Callback::new_paint_callback(
            rect,
            paint.channel(channel, monochrome),
        ));
    }
}

fn balance(
    painter: &egui::Painter,
    rect: egui::Rect,
    paint: Option<&TracePaint>,
    monochrome: bool,
) {
    use crate::scopes::{BALANCE_EV, BALANCE_TINT, BALANCE_WARMTH};
    use egui::{Align2, Color32, Stroke, pos2};

    let left = rect.left() + 14.;
    let right = rect.right() - 10.;
    let tick = |index: i32| egui::lerp(left..=right, (index + 2) as f32 / 4.);
    // A neutral photograph can occupy just the row beneath the zero line.
    let grid = Stroke::new(1., Color32::from_rgba_unmultiplied(90, 82, 116, 128));
    let zero = Stroke::new(1., Color32::from_rgba_unmultiplied(152, 138, 202, 144));
    let ink = Color32::from_gray(174);
    let row_height = (rect.height() - 14.) * 0.5;
    for (row, (label, extent, channel)) in [
        ("Warmth", BALANCE_WARMTH, TraceChannel::Warmth),
        ("Tint", BALANCE_TINT, TraceChannel::Tint),
    ]
    .into_iter()
    .enumerate()
    {
        let y = rect.top() + row as f32 * row_height;
        let area = egui::Rect::from_min_max(pos2(left, y + 14.), pos2(right, y + row_height - 2.));
        painter.text(
            pos2(left, y + 6.),
            Align2::LEFT_CENTER,
            label,
            ui::instrument_font(10.),
            Color32::LIGHT_GRAY,
        );
        painter.text(
            pos2(right, y + 6.),
            Align2::RIGHT_CENTER,
            format!("±{extent:.1}"),
            ui::instrument_font(10.),
            ink,
        );
        draw_trace(painter, area, paint, channel, monochrome);
        for i in -2..=2 {
            let x = tick(i);
            painter.line_segment(
                [pos2(x, area.top()), pos2(x, area.bottom())],
                if i == 0 { zero } else { grid },
            );
        }
        painter.line_segment([area.left_center(), area.right_center()], zero);
        for (text, y) in [("+", area.top() + 5.), ("−", area.bottom() - 5.)] {
            painter.text(
                pos2(left - 8., y),
                Align2::CENTER_CENTER,
                text,
                ui::instrument_font(10.),
                ink,
            );
        }
    }
    for i in -2..=2 {
        let ev = f64::from(i) * BALANCE_EV / 2.;
        let label = if i == 0 {
            "0 EV".to_owned()
        } else {
            format!("{ev:+.0}").replace('-', "−")
        };
        painter.text(
            pos2(tick(i), rect.bottom() - 6.),
            Align2::CENTER_CENTER,
            label,
            ui::instrument_font(10.),
            ink,
        );
    }
}

fn scope_notice(
    painter: &egui::Painter,
    plot: egui::Rect,
    text: String,
    color: egui::Color32,
    align: egui::Align2,
) -> bool {
    // Exceptional feedback overlays the plot; only truncated messages need hover details.
    let painter = painter.with_clip_rect(plot);
    let mut job = egui::text::LayoutJob::simple(
        text,
        egui::FontId::proportional(10.),
        color,
        plot.width() - 8.,
    );
    job.wrap.max_rows = 3;
    job.wrap.break_anywhere = true;
    let galley = painter.layout_job(job);
    let rect = align.align_size_within_rect(galley.size(), plot.shrink(4.));
    painter.rect_filled(rect.expand(2.), 2., egui::Color32::from_gray(6));
    let truncated = galley.elided;
    painter.galley(rect.min, galley, color);
    truncated
}

fn waveform_graticule(painter: &egui::Painter, rect: egui::Rect, target: OutputTarget) {
    let stroke = egui::Stroke::new(1., egui::Color32::from_rgb(82, 72, 110));
    let maximum = target.peak_nits() as f32;
    for level in [0., 0.25, 0.5, 0.75, 1.] {
        let y = egui::lerp(rect.bottom()..=rect.top(), level);
        let value = (level * maximum) as u32;
        let label = if target.is_hdr() && level == 1. {
            format!("{value} nit")
        } else {
            value.to_string()
        };
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            stroke,
        );
        painter.text(
            egui::pos2(rect.left() - 3., y),
            egui::Align2::RIGHT_CENTER,
            label,
            egui::FontId::proportional(9.),
            egui::Color32::GRAY,
        );
    }
}

fn vector_graticule(painter: &egui::Painter, rect: egui::Rect, settings: Settings) {
    let stroke = egui::Stroke::new(1., egui::Color32::from_rgb(82, 72, 110));
    let painter = painter.with_clip_rect(rect);
    let scale = rect.width() as f64 / (2. * settings.half_extent());
    let center = rect.center();
    painter.line_segment([rect.left_center(), rect.right_center()], stroke);
    painter.line_segment([rect.center_top(), rect.center_bottom()], stroke);
    for radius in [0.25, 0.5] {
        painter.circle_stroke(center, (radius * scale) as f32, stroke);
    }
    if settings.plot == Plot::SceneVector {
        let axes = crate::color::white_balance_axes();
        for (direction, label) in [(axes.x_axis, "+W"), (axes.y_axis, "+T")] {
            painter.line_segment(
                [
                    direction_on_rim(rect, -direction, 4.),
                    direction_on_rim(rect, direction, 20.),
                ],
                egui::Stroke::new(1., egui::Color32::from_rgb(112, 90, 60)),
            );
            painter.text(
                direction_on_rim(rect, direction, 10.),
                egui::Align2::CENTER_CENTER,
                label,
                ui::instrument_font(10.),
                egui::Color32::from_rgb(232, 183, 109),
            );
        }
        return;
    }
    let basis = Basis::new(settings.target);
    if !settings.target.is_hdr() {
        let skin_end = direction_on_rim(rect, basis.skin_reference_direction(), 8.);
        painter.extend(egui::Shape::dashed_line(
            &[center, skin_end],
            egui::Stroke::new(1., egui::Color32::from_rgb(160, 123, 68)),
            4.,
            4.,
        ));
    }
    for (_, rgb) in references() {
        let direction = basis.vector(rgb);
        let color = egui::Color32::from_rgb(
            (80. + 150. * rgb.x) as u8,
            (80. + 150. * rgb.y) as u8,
            (80. + 150. * rgb.z) as u8,
        );
        let point = direction * scale;
        let position = center + egui::vec2(point.x as f32, -point.y as f32);
        let marker = egui::Rect::from_center_size(position, egui::vec2(5., 5.));
        if rect.contains_rect(marker) {
            painter.rect_stroke(
                marker,
                0.,
                egui::Stroke::new(1., color),
                egui::StrokeKind::Inside,
            );
        }
    }
}

fn direction_on_rim(rect: egui::Rect, direction: glam::DVec2, inset: f32) -> egui::Pos2 {
    let screen = egui::vec2(direction.x as f32, -direction.y as f32);
    let half = rect.size() * 0.5 - egui::Vec2::splat(inset);
    let scale = (half.x / screen.x.abs()).min(half.y / screen.y.abs());
    rect.center() + screen * scale
}

#[cfg(test)]
mod tests;
