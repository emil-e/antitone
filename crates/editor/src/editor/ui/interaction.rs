use crate::editor::workspace_input::WorkspaceInput;
use egui::{Context, Key, Modifiers, Response, Ui};

pub(in crate::editor) fn surrender_keyboard_focus(context: &Context) {
    context.memory_mut(|memory| {
        if let Some(id) = memory.focused() {
            memory.surrender_focus(id);
        }
    });
}

pub(in crate::editor) fn focused_delete(response: &Response, workspace: &WorkspaceInput) -> bool {
    if !response.enabled() || !response.has_focus() || !workspace.shortcuts_allowed(&response.ctx) {
        return false;
    }
    response.ctx.input_mut(|input| {
        let delete = input.consume_key(Modifiers::NONE, Key::Delete);
        let backspace = input.consume_key(Modifiers::NONE, Key::Backspace);
        delete || backspace
    })
}

/// egui 0.36 retains cancelled text for a second lost-focus pass; reject both writes.
pub(in crate::editor) fn numeric_cancelled(ui: &Ui, response: &Response) -> bool {
    let id = response.id.with("cancelled-numeric-edit");
    let cancelled = ui
        .ctx()
        .data_mut(|data| data.remove_temp::<bool>(id))
        .unwrap_or(false);
    let cancelling = ui.input(|input| input.key_pressed(egui::Key::Escape))
        && (response.lost_focus() || ui.memory(|memory| memory.had_focus_last_frame(response.id)));
    if cancelling {
        ui.ctx().data_mut(|data| data.insert_temp(id, true));
    }
    cancelled || cancelling
}

pub(super) fn control_active(ui: &Ui, response: &Response) -> bool {
    let keyboard = response.has_focus()
        && (ui.ctx().text_edit_focused()
            || ui.input(|input| {
                [
                    egui::Key::ArrowLeft,
                    egui::Key::ArrowRight,
                    egui::Key::ArrowUp,
                    egui::Key::ArrowDown,
                ]
                .into_iter()
                .any(|key| input.key_down(key))
            }));
    response.enabled()
        && ((response.is_pointer_button_down_on()
            && ui.input(|input| input.pointer.primary_down()))
            || response.dragged_by(egui::PointerButton::Primary)
            || keyboard)
}

pub(super) fn control_started(ui: &Ui, response: &Response) -> bool {
    response.gained_focus()
        || (response.is_pointer_button_down_on()
            && ui.input(|input| input.pointer.primary_pressed()))
}

/// Interaction reported by a value widget; feature code validates and publishes its value.
#[derive(Clone, Copy)]
pub(in crate::editor) struct ControlResponse {
    pub id: egui::Id,
    pub active: bool,
    /// Starts a distinct undo gesture, not an editing reservation.
    pub started: bool,
    pub cancelled: bool,
    pub changed: bool,
    pub enabled: bool,
}

impl ControlResponse {
    /// A checkbox or other instantaneous widget has no unfinished gesture to retain.
    pub(in crate::editor) fn discrete(response: &Response) -> Self {
        Self {
            id: response.id,
            active: false,
            started: false,
            cancelled: false,
            changed: response.changed(),
            enabled: response.enabled(),
        }
    }

    pub(in crate::editor) fn action(id: egui::Id, changed: bool) -> Self {
        Self {
            id,
            active: false,
            started: false,
            cancelled: false,
            changed,
            enabled: true,
        }
    }

    pub(in crate::editor) fn idle(id: egui::Id) -> Self {
        Self {
            enabled: false,
            ..Self::action(id, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::ui::test_support::{pointer, wide_row};

    #[test]
    fn discrete_widget_responses_preserve_availability_without_retaining_an_edit() {
        for enabled in [true, false] {
            let context = egui::Context::default();
            let mut checked = false;
            let mut draw = |events| {
                let mut result = None;
                let mut output = context.run_ui(
                    egui::RawInput {
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        let widget =
                            ui.add_enabled(enabled, egui::Checkbox::new(&mut checked, "Enable"));
                        result = Some((ControlResponse::discrete(&widget), widget));
                    },
                );
                output.textures_delta.clear();
                result.unwrap()
            };
            let (idle, widget) = draw(vec![]);
            assert_eq!(idle.id, widget.id);
            assert_eq!(idle.enabled, enabled);
            assert!(!idle.changed && !idle.active && !idle.cancelled);
            draw(pointer(widget.rect.center(), true));
            let (clicked, _) = draw(pointer(widget.rect.center(), false));
            assert_eq!(clicked.changed, enabled);
            assert!(!clicked.active && !clicked.cancelled);
            assert_eq!(checked, enabled, "enabled fixture is a positive control");
        }
    }

    #[test]
    fn control_activity_ends_when_the_widget_is_hidden_or_disabled() {
        let context = egui::Context::default();
        let mut value = 0.;
        let mut render = |visible: bool, enabled: bool, events| {
            let mut slider = None;
            let mut active = false;
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(315., 200.),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    if visible {
                        slider = Some(
                            ui.add_enabled_ui(enabled, |ui| wide_row().show(ui, &mut value).slider)
                                .inner,
                        );
                    }
                    active = slider
                        .as_ref()
                        .is_some_and(|response| control_active(ui, response));
                },
            );
            output.textures_delta.clear();
            (slider, active)
        };
        let (slider, active) = render(true, true, vec![]);
        assert!(!active);
        let point = slider.unwrap().rect.center();
        assert!(render(true, true, pointer(point, true)).1);
        assert!(render(true, true, vec![]).1);
        assert!(!render(false, true, vec![]).1);
        assert!(!render(true, false, vec![]).1);
        assert!(!render(true, true, pointer(point, false)).1);
    }
}
