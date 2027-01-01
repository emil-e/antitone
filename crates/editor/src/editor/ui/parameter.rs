use super::{
    ControlResponse, INSPECTOR_ROW_HEIGHT, PARAMETER_GAP, PARAMETER_NUMERIC_WIDTH,
    PARAMETER_SLIDER_HEIGHT, icons,
    inspector::name_label,
    interaction::{control_active, control_cancelled},
    numeric_cancelled,
};
use egui::{Response, Ui};
use std::{cell::RefCell, ops::RangeInclusive};

const PARAMETER_COLUMN_GAP: f32 = 8.;
pub(in crate::editor) const DEFAULT_EXPOSURE: f64 = 0.;

/// An inspector value row. Identity is independent of the displayed name.
/// Features supply value semantics; spacing and gestures belong to the component.
#[derive(Clone)]
pub(in crate::editor) struct ParameterRow<'a> {
    id: egui::Id,
    label: &'a str,
    intrinsic_label: bool,
    range: RangeInclusive<f64>,
    slider_range: Option<RangeInclusive<f64>>,
    default_value: Option<f64>,
    step: f64,
    speed: Option<f64>,
    decimals: usize,
    logarithmic: bool,
    unit: Option<&'a str>,
    help: Option<&'a str>,
    slider_help: Option<&'a str>,
    step_names: Option<&'a [&'a str]>,
}

pub(in crate::editor) struct ParameterResponse {
    pub slider: Response,
    pub numeric: Response,
    pub label: Response,
    pub edit: ControlResponse,
}

impl ParameterRow<'static> {
    pub(in crate::editor) fn exposure() -> Self {
        let limit = crate::processing::MAX_EXPOSURE;
        Self::new("exposure", "Exposure", -limit..=limit)
            .default_value(DEFAULT_EXPOSURE)
            .slider_range(-3.0..=3.0)
            .step(0.05)
            .speed(0.01)
            .unit("EV")
            .slider_help(
                "Slider: ±3 EV; type a value for up to ±16 EV. Shift-drag for finer steps.",
            )
    }
}

impl<'a> ParameterRow<'a> {
    pub fn new(id: impl egui::AsId, label: &'a str, range: RangeInclusive<f64>) -> Self {
        Self {
            id: egui::Id::new(id),
            label,
            intrinsic_label: false,
            range,
            slider_range: None,
            default_value: None,
            step: 0.01,
            speed: None,
            decimals: 2,
            logarithmic: false,
            unit: None,
            help: None,
            slider_help: None,
            step_names: None,
        }
    }

    /// Named whole steps. The value is a zero-based index, not the displayed number.
    pub fn choices(id: impl egui::AsId, label: &'a str, names: &'a [&'a str]) -> Self {
        assert!(names.len() >= 2);
        let mut row = Self::new(id, label, 0.0..=(names.len() - 1) as f64)
            .step(1.)
            .speed(0.1)
            .decimals(0);
        row.step_names = Some(names);
        row
    }

    /// Let a standalone row use the full label instead of aligning its track with other rows.
    pub fn intrinsic_label(mut self) -> Self {
        self.intrinsic_label = true;
        self
    }

    /// Enables name gestures and the numeric context-menu reset.
    pub fn default_value(mut self, value: f64) -> Self {
        self.default_value = Some(value);
        self
    }

    pub fn slider_range(mut self, range: RangeInclusive<f64>) -> Self {
        self.slider_range = Some(range);
        self
    }

    /// Keyboard/track increment and numeric drag speed, unless overridden with `speed`.
    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    pub fn speed(mut self, speed: f64) -> Self {
        self.speed = Some(speed);
        self
    }

    pub fn decimals(mut self, decimals: usize) -> Self {
        self.decimals = decimals;
        self
    }

    pub fn logarithmic(mut self, logarithmic: bool) -> Self {
        self.logarithmic = logarithmic;
        self
    }

    pub fn unit(mut self, unit: &'a str) -> Self {
        self.unit = Some(unit);
        self
    }

    pub fn help(mut self, help: &'a str) -> Self {
        self.help = Some(help);
        self
    }

    pub fn slider_help(mut self, help: &'a str) -> Self {
        self.slider_help = Some(help);
        self
    }

    pub fn show(self, ui: &mut Ui, value: &mut f64) -> ParameterResponse {
        let mut response = parameter_row(ui, &self, value);
        response.slider = response.slider.labelled_by(response.label.id);
        response.numeric = response.numeric.labelled_by(response.label.id);
        response
    }
}

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
struct TrackInteraction {
    slider: egui::Id,
    precision_start: Option<f64>,
}

fn parameter_name(ui: &mut Ui, row: &ParameterRow<'_>) -> Response {
    let label = if row.intrinsic_label {
        ui.add(egui::Label::new(row.label).truncate().selectable(false))
    } else {
        name_label(ui, row.label)
    };
    if let Some(help) = row.help {
        label.clone().on_hover_text(help);
    }
    label
}

/// The name is a hover-only label, so reading the pointer avoids making every name a tab stop.
fn name_reset_gesture(ui: &Ui, label: &Response) -> bool {
    ui.input(|input| {
        let over_name = input
            .pointer
            .interact_pos()
            .is_some_and(|position| label.rect.contains(position));
        over_name
            && (input
                .pointer
                .button_double_clicked(egui::PointerButton::Primary)
                || (input.modifiers.alt && input.pointer.any_click()))
    })
}

/// The track: absolute drag normally, slow relative travel when the press began with Shift.
fn track(ui: &mut Ui, row: &ParameterRow<'_>, value: &mut f64, width: f32) -> (Response, bool) {
    let shift = ui.input(|input| input.modifiers.shift) && row.step_names.is_none();
    let step = if shift { row.step * 0.1 } else { row.step };
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = width;
        ui.spacing_mut().interact_size.y = PARAMETER_SLIDER_HEIGHT;
        let interaction_id = ui.make_persistent_id("track-interaction");
        type Tracks = egui::cache::FramePublisher<egui::Id, TrackInteraction>;
        let previous = ui.memory_mut(|memory| {
            memory
                .caches
                .cache::<Tracks>()
                .get(&interaction_id)
                .copied()
        });
        let range = row
            .slider_range
            .clone()
            .unwrap_or_else(|| row.range.clone());

        // Egui hit-tests the previous pass. Resolve the gesture before Slider uses the
        // value to paint the thumb and publish its accessibility state.
        let mut precision_start = None;
        let mut precision_value = None;
        let mut cancelled = None;
        if let Some(previous) = previous
            && let Some(response) = ui.ctx().read_response(previous.slider)
        {
            cancelled = Some(control_cancelled(ui, &response));
            let start = if response.drag_started() {
                shift.then_some(*value)
            } else {
                previous.precision_start
            };
            if let Some(start) = start {
                // A precision release must not apply the absolute pointer position.
                if response.interact_pointer_pos().is_some() {
                    precision_value = Some(*value);
                }
                if response.is_pointer_button_down_on() && cancelled == Some(false) {
                    precision_start = Some(start);
                    let span = range.end() - range.start();
                    let travel = response.total_drag_delta().map_or(0., |delta| delta.x);
                    // Keep typed values outside the track range available to precise motion.
                    let adjusted = start + f64::from(travel) * span / f64::from(width) * 0.1;
                    precision_value = Some(adjusted.clamp(*row.range.start(), *row.range.end()));
                    ui.ctx().set_cursor_icon(egui::CursorIcon::None);
                }
            }
        }

        let slider = egui::Slider::from_get_set(range, |candidate| {
            if let Some(candidate) = candidate
                && cancelled != Some(true)
            {
                *value = precision_value.unwrap_or(candidate);
            }
            *value
        })
        .clamping(egui::SliderClamping::Edits)
        .show_value(false)
        .logarithmic(row.logarithmic)
        .smart_aim(false)
        .step_by(step);
        let response = ui
            .add(slider)
            .on_hover_text(row.slider_help.unwrap_or("Shift-drag for finer steps."));
        ui.memory_mut(|memory| {
            memory.caches.cache::<Tracks>().set(
                interaction_id,
                TrackInteraction {
                    slider: response.id,
                    precision_start,
                },
            );
        });
        let cancelled = cancelled.unwrap_or_else(|| control_cancelled(ui, &response));
        (response, cancelled)
    })
    .inner
}

fn choice_index(value: f64, names: &[&str]) -> usize {
    (value.round() as usize).min(names.len() - 1)
}

fn numeric_field(ui: &mut Ui, row: &ParameterRow<'_>, value: &mut f64, height: f32) -> Response {
    let previous = *value;
    let decimals = row.decimals;
    let numeric = ui
        .push_id("numeric", |ui| {
            ui.spacing_mut().button_padding.x = 2.;
            let formatter = ui.style().number_formatter.clone();
            let displayed = RefCell::new(String::new());
            let mut field = egui::DragValue::new(value)
                .speed(row.speed.unwrap_or(row.step))
                .range(row.range.clone())
                .clamp_existing_to_range(false)
                .min_decimals(2.min(decimals))
                .max_decimals(decimals)
                .update_while_editing(false)
                .custom_formatter(|value, precision| {
                    let text = match row.step_names {
                        // DragValue formats keyboard increments before enforcing its range.
                        Some(names) => names[choice_index(value, names)].to_owned(),
                        None => formatter.format(value, precision),
                    };
                    displayed.borrow_mut().clone_from(&text);
                    text
                })
                .custom_parser(|text| {
                    // DragValue parses on blur even if the user left the text untouched.
                    if text == displayed.borrow().as_str() {
                        return None;
                    }
                    if let Some(names) = row.step_names {
                        return names
                            .iter()
                            .position(|name| *name == text.trim())
                            .map(|i| i as f64);
                    }
                    text.chars()
                        .filter(|c| !c.is_whitespace())
                        .map(|c| if c == '−' { '-' } else { c })
                        .collect::<String>()
                        .parse()
                        .ok()
                });
            if let Some(unit) = row.unit {
                field = field.suffix(egui::RichText::new(format!(" {unit}")).small().weak());
            }
            // Precise text may expand; anchor it inward instead of widening the inspector.
            ui.allocate_ui_with_layout(
                egui::vec2(PARAMETER_NUMERIC_WIDTH, height),
                egui::Layout::right_to_left(egui::Align::Center).with_main_justify(true),
                |ui| {
                    // DragValue also uses speed for keyboard and accessibility increments.
                    // Keep the slower pointer sensitivity only during a drag.
                    if row.step_names.is_some() && !ui.ctx().is_being_dragged(ui.next_auto_id()) {
                        field = field.speed(1.);
                    }
                    ui.add(field)
                },
            )
            .inner
        })
        .inner;
    if numeric_cancelled(ui, &numeric) {
        *value = previous;
    }
    numeric
}

fn parameter_row(ui: &mut Ui, row: &ParameterRow<'_>, value: &mut f64) -> ParameterResponse {
    ui.push_id(row.id, |ui| {
        let previous = *value;
        let mut reset = false;
        let ((slider, slider_cancelled), numeric, label, slider_value, numeric_value) =
            icons::row_at(ui, INSPECTOR_ROW_HEIGHT, |ui| {
                ui.spacing_mut().item_spacing.x = PARAMETER_COLUMN_GAP;
                let label = parameter_name(ui, row);
                reset = row.default_value.is_some() && name_reset_gesture(ui, &label);

                let reserved = PARAMETER_COLUMN_GAP + PARAMETER_NUMERIC_WIDTH;
                let width = (ui.available_width() - reserved).max(1.);
                let mut slider_value = previous;
                let slider = ui
                    .push_id("track", |ui| track(ui, row, &mut slider_value, width))
                    .inner;

                let mut numeric_value = previous;
                let numeric = numeric_field(ui, row, &mut numeric_value, INSPECTOR_ROW_HEIGHT - 2.);
                if row.default_value.is_some() {
                    numeric.clone().context_menu(|ui| {
                        if ui.button("Reset to default").clicked() {
                            reset = true;
                            ui.close();
                        }
                    });
                }
                (slider, numeric, label, slider_value, numeric_value)
            })
            .inner;

        let number = numeric.has_focus()
            || numeric.is_pointer_button_down_on()
            || numeric.dragged()
            || numeric.drag_stopped()
            || numeric_value != previous;
        let selected = if number { &numeric } else { &slider };
        let mut response = ControlResponse {
            id: selected.id,
            active: control_active(ui, selected),
            enabled: selected.enabled(),
            cancelled: if number {
                control_cancelled(ui, &numeric)
            } else {
                slider_cancelled
            },
            changed: false,
        };
        if response.enabled && !response.cancelled {
            *value = if number { numeric_value } else { slider_value };
            if let Some(names) = row.step_names {
                *value = choice_index(*value, names) as f64;
            }
            response.changed = *value != previous
                || (!number
                    && slider.is_pointer_button_down_on()
                    && !ui.input(|input| input.modifiers.shift));
        }
        if reset
            && ui.is_enabled()
            && let Some(default) = row.default_value
        {
            *value = default;
            response = ControlResponse::action(ui.id().with("reset"), true);
        }
        ui.add_space(PARAMETER_GAP);
        ParameterResponse {
            slider,
            numeric,
            label,
            edit: response,
        }
    })
    .inner
}
