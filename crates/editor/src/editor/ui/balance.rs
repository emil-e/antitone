use super::{
    ControlResponse, ParameterRow, SectionTool,
    icons::Icon,
    interaction::{control_active, control_cancelled},
};
use crate::color::{Balance, FILM_WB_LIMIT, ap1_to_cones, opponent, opponent_coordinates};
use egui::{Color32, Response, Ui};
use glam::{DMat2, DMat3, DVec2, DVec3};

#[derive(Clone, Copy)]
pub enum ColorControl {
    GammaBalance,
    WhiteBalance,
    FilmWb,
}

// Resolve orientation: blue at 3 o'clock, yellow at 9; RGB/CMY proceed clockwise.
fn resolve_orientation() -> DMat2 {
    let c = 3.0_f64.sqrt() / 2.;
    DMat2::from_cols(DVec2::new(-c, 0.5), DVec2::new(0.5, c))
}

fn hue_direction(sector: f64) -> DVec2 {
    let angle = std::f64::consts::PI / 6. + sector * std::f64::consts::PI / 3.;
    resolve_orientation() * DVec2::new(angle.cos(), angle.sin())
}

impl ColorControl {
    fn limit(self) -> f64 {
        match self {
            Self::FilmWb => FILM_WB_LIMIT,
            Self::GammaBalance | Self::WhiteBalance => 1.,
        }
    }

    fn matrix(self) -> DMat2 {
        let coordinate_to_rgb = match self {
            Self::GammaBalance => DMat2::IDENTITY,
            Self::WhiteBalance | Self::FilmWb => {
                // Differential AP1 neutral-white response to log Bradford-cone gains.
                let cones = ap1_to_cones();
                let response = cones.inverse() * DMat3::from_diagonal(cones * DVec3::ONE);
                DMat2::from_cols(
                    opponent_coordinates(response * opponent(1., 0.)),
                    opponent_coordinates(response * opponent(0., 1.)),
                )
            }
        };
        resolve_orientation() * coordinate_to_rgb
    }

    fn scale(self) -> f64 {
        let matrix = self.matrix();
        self.limit()
            * [DVec2::new(1., 1.), DVec2::new(1., -1.)]
                .map(|direction| (matrix * direction).length())
                .into_iter()
                .fold(0., f64::max)
    }

    pub fn position(self, value: Balance) -> DVec2 {
        let limit = DVec2::splat(self.limit());
        let coordinates = DVec2::new(value.warmth, value.tint).clamp(-limit, limit);
        self.matrix() * coordinates / self.scale()
    }

    pub fn coordinates(self, position: DVec2) -> Balance {
        let limit = DVec2::splat(self.limit());
        let coordinates = (self.matrix().inverse() * position * self.scale()).clamp(-limit, limit);
        Balance {
            warmth: coordinates.x,
            tint: coordinates.y,
        }
    }
}

pub(in crate::editor) fn balance_pick_tool(
    can_pick: bool,
    subject: &'static str,
) -> SectionTool<'static> {
    SectionTool {
        icon: Icon::Pick,
        enabled: can_pick,
        name: subject,
        help: "Set balance from a neutral patch.",
    }
}

pub(in crate::editor) fn white_balance_picker(enabled: bool) -> SectionTool<'static> {
    balance_pick_tool(enabled, "Pick neutral for white balance")
}

pub(in crate::editor) fn white_balance_section(
    ui: &mut Ui,
    id: &str,
    value: &mut Balance,
    kind: ColorControl,
    editable: bool,
    picker: Option<SectionTool<'_>>,
) -> ([ControlResponse; 4], bool) {
    let changed = *value != Balance::default();
    let (body, action) = super::section_parameters(
        ui,
        id,
        "White balance",
        super::SectionHeader {
            summary: &format!("Warmth {:+.2} · Tint {:+.2}", value.warmth, value.tint),
            changed,
            reset: Some(changed && editable),
            tool: picker,
            default_open: Some(true),
        },
        |ui| {
            ui.add_enabled_ui(editable, |ui| {
                BalanceControl::new("balance", kind).show(ui, value)
            })
            .inner
        },
    );
    let mut responses = [ControlResponse::idle(ui.id()); 4];
    if let Some(body) = body {
        responses[..3].copy_from_slice(&body);
    }
    if action.reset {
        *value = Balance::default();
        responses[3] = ControlResponse::action(ui.make_persistent_id((id, "reset")), true);
    }
    (responses, action.tool)
}

const BALANCE_WHEEL_GAP: f32 = 6.;

fn wheel_size(available: f32) -> f32 {
    (available * 0.22).clamp(58., 76.)
}

type WheelDrags = egui::cache::FramePublisher<egui::Id, WheelDrag>;

#[derive(Clone, Copy, Default)]
struct WheelDrag {
    /// Pointer position of the last applied motion; only new travel becomes a delta, so an
    /// unchanged pointer in a repeated layout pass is not applied twice.
    pointer: egui::Pos2,
}

/// Hue ring with a position marker; always dragged relatively so radius only affects reach.
fn wheel(ui: &mut Ui, kind: ColorControl, value: &mut Balance, size: f32) -> (Response, bool) {
    let (rect, response) =
        ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::click_and_drag());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Image,
            response.enabled(),
            match kind {
                ColorControl::GammaBalance => "Gamma balance wheel",
                ColorControl::WhiteBalance | ColorControl::FilmWb => "White balance wheel",
            },
        )
    });
    let center = rect.center();
    let radius = size * 0.5 - 2.;

    let colors = [
        Color32::RED,
        Color32::MAGENTA,
        Color32::BLUE,
        Color32::CYAN,
        Color32::GREEN,
        Color32::YELLOW,
    ];

    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(center, ui.visuals().extreme_bg_color);
    for index in 0..=72 {
        let sector = index as f32 / 12.;
        let direction = hue_direction(f64::from(sector));
        let direction = egui::vec2(direction.x as f32, -direction.y as f32);

        let left = colors[index / 12 % 6].to_array();
        let right = colors[(index / 12 + 1) % 6].to_array();
        let fraction = sector.fract();
        let interpolate_channel = |channel: usize| {
            (f32::from(left[channel]) * (1. - fraction) + f32::from(right[channel]) * fraction)
                .round() as u8
        };
        let mut color = Color32::from_rgb(
            interpolate_channel(0),
            interpolate_channel(1),
            interpolate_channel(2),
        );
        if !ui.is_enabled() {
            color = color.gamma_multiply(0.3);
        }

        mesh.colored_vertex(center + direction * radius, color);
        if index > 0 {
            mesh.add_triangle(0, index as u32, index as u32 + 1);
        }
    }

    ui.painter().add(egui::Shape::mesh(mesh));
    ui.painter().circle_stroke(
        center,
        radius,
        egui::Stroke::new(1., ui.visuals().weak_text_color()),
    );

    let mut drag = ui.memory_mut(|memory| {
        memory
            .caches
            .cache::<WheelDrags>()
            .get(&response.id)
            .copied()
    });
    let cancelled = control_cancelled(ui, &response);
    let enabled = response.enabled() && !cancelled;
    let pointer_down = enabled && response.is_pointer_button_down_on();

    if enabled && let Some(pointer) = response.interact_pointer_pos() {
        let (shift, pressed, origin) = ui.input(|input| {
            (
                input.modifiers.shift,
                input.pointer.any_pressed(),
                input.pointer.press_origin(),
            )
        });

        if pointer_down && (pressed || drag.is_none()) {
            drag = Some(WheelDrag {
                pointer: origin.unwrap_or(pointer),
            });
        }

        if let Some(state) = &drag
            && (response.dragged() || response.drag_stopped())
        {
            let delta = (pointer - state.pointer) / radius;
            if delta != egui::Vec2::ZERO {
                let delta = DVec2::new(f64::from(delta.x), -f64::from(delta.y));
                *value =
                    kind.coordinates(kind.position(*value) + delta * if shift { 0.1 } else { 1. });
            }
        }

        if pointer_down
            && response.dragged()
            && let Some(state) = &mut drag
        {
            state.pointer = pointer;
        }
    }

    if pointer_down && let Some(drag) = drag {
        ui.memory_mut(|memory| memory.caches.cache::<WheelDrags>().set(response.id, drag));
    }

    if response.double_clicked() {
        *value = Balance::default();
    }

    let position = kind.position(*value);
    ui.painter().circle_filled(
        center + egui::vec2(position.x as f32, -position.y as f32) * radius,
        4.,
        ui.visuals().text_color(),
    );
    let response = response.on_hover_text(
        "Drag to shift the balance; hold Shift for finer motion. Double-click resets.",
    );
    (response, cancelled)
}

/// Two numeric axes and a relative colour wheel, composed with ordinary egui layout.
pub(in crate::editor) struct BalanceControl {
    id: egui::Id,
    kind: ColorControl,
}

impl BalanceControl {
    pub fn new(id: impl egui::AsId, kind: ColorControl) -> Self {
        Self {
            id: egui::Id::new(id),
            kind,
        }
    }

    /// Align the leading parameter with the axes, and its tools with the wheel.
    pub(in crate::editor) fn leading_row<R>(
        &self,
        ui: &mut Ui,
        tools: [SectionTool<'_>; 2],
        parameter: impl FnOnce(&mut Ui) -> R,
    ) -> (R, [bool; 2]) {
        let height = super::INSPECTOR_ROW_HEIGHT;
        // ParameterRow includes trailing space. Align the tools to the row
        // itself rather than centring them against the padded column.
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), height),
            egui::Layout::left_to_right(egui::Align::Min),
            |ui| {
                let size = wheel_size(ui.available_width());
                ui.spacing_mut().item_spacing.x = BALANCE_WHEEL_GAP;
                let column = ui.available_width() - size - BALANCE_WHEEL_GAP;
                let value = ui
                    .vertical(|ui| {
                        ui.set_width(column);
                        parameter(ui)
                    })
                    .inner;
                // Centre both controls over the wheel without rounding past its edge.
                let gap = super::ToolBar::GAP;
                let inset = ((ui.available_width() - 2. * height - gap) * 0.5).floor();
                ui.spacing_mut().item_spacing.x = gap;
                ui.add_space(inset);
                (value, tools.map(|tool| tool.show(ui, height).clicked()))
            },
        )
        .inner
    }

    pub fn show(self, ui: &mut Ui, value: &mut Balance) -> [ControlResponse; 3] {
        ui.push_id(self.id, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = BALANCE_WHEEL_GAP;
                let size = wheel_size(ui.available_width());
                let column = (ui.available_width() - size - BALANCE_WHEEL_GAP).max(120.);
                let axes = ui
                    .vertical(|ui| {
                        ui.set_width(column);
                        let limit = self.kind.limit();
                        let warmth = ParameterRow::new("warmth", "Warmth", -limit..=limit)
                            .default_value(0.)
                            .show(ui, &mut value.warmth);
                        let tint = ParameterRow::new("tint", "Tint", -limit..=limit)
                            .default_value(0.)
                            .show(ui, &mut value.tint);
                        [warmth.edit, tint.edit]
                    })
                    .inner;
                let before = *value;
                let (response, cancelled) = wheel(ui, self.kind, value, size);
                let wheel = ControlResponse {
                    id: response.id,
                    active: control_active(ui, &response),
                    enabled: response.enabled(),
                    cancelled,
                    changed: *value != before,
                };
                [axes[0], axes[1], wheel]
            })
            .inner
        })
        .inner
    }
}

#[cfg(test)]
mod tests;
