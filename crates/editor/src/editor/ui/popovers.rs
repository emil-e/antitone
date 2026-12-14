use egui::{
    Align, Context, Id, LayerId, Layout, Popup, PopupCloseBehavior, RectAlign, Response, Ui,
};

pub(in crate::editor) fn command_menu<T>(
    anchor: &Response,
    align: RectAlign,
    body: impl FnOnce(&mut Ui) -> Option<T>,
) -> Option<T> {
    show(anchor, Popup::menu(anchor).align(align), |ui| {
        let choice = body(ui);
        if choice.is_some() {
            ui.close();
        }
        choice
    })
    .flatten()
}

pub(in crate::editor) fn control_popover<T>(
    anchor: &Response,
    body: impl FnOnce(&mut Ui) -> T,
) -> Option<T> {
    let popup = Popup::from_toggle_button_response(anchor)
        .layout(Layout::top_down(Align::Min))
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    show(anchor, popup, body)
}

fn show<T>(anchor: &Response, popup: Popup<'_>, body: impl FnOnce(&mut Ui) -> T) -> Option<T> {
    let context = &anchor.ctx;
    let id = Popup::default_response_id(anchor);
    let focus_id = id.with("keyboard-focus");
    if !anchor.enabled() {
        Popup::close_id(context, id);
        context.data_mut(|data| data.remove::<Option<Id>>(focus_id));
        return None;
    }

    let was_open = Popup::is_id_open(context, id);
    let previous = context
        .data_mut(|data| data.remove_temp::<Option<Id>>(focus_id))
        .flatten()
        .filter(|_| was_open);
    let keyboard_open = anchor.clicked() && !anchor.clicked_by(egui::PointerButton::Primary);
    // The background intercepts pointer input but must not take a Tab stop from the controls.
    let response = popup.sense(egui::Sense::CLICK).show(body);
    let open = Popup::is_id_open(context, id);
    if open && (keyboard_open || previous.is_some()) {
        if let Some(focused) = focused_here(context, anchor, id) {
            context.data_mut(|data| data.insert_temp(focus_id, Some(focused)));
        }
    } else if !open
        && let Some(previous) = previous
        && !context.input(|input| input.pointer.any_click())
        && context.memory(|memory| memory.had_focus_last_frame(previous))
        && (context.memory(|memory| memory.focused().is_none())
            || focused_here(context, anchor, id).is_some())
    {
        // Escape can clear focus before the popup runs. Restore only its own keyboard focus;
        // an outside click or focus that already left the popup belongs to the destination.
        anchor.request_focus();
    }
    response.map(|response| response.inner)
}

fn focused_here(context: &Context, anchor: &Response, popup: Id) -> Option<Id> {
    let popup_layer = LayerId::new(egui::Order::Foreground, popup);
    context.memory(|memory| memory.focused()).filter(|id| {
        *id == anchor.id
            || context
                .read_response(*id)
                .is_some_and(|response| response.layer_id == popup_layer)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::ui::test_support::{frame, key, pointer};
    use egui::{Event, Key, Pos2};

    fn draw(
        context: &Context,
        command: bool,
        enabled: bool,
        events: Vec<Event>,
    ) -> (Response, Option<Response>, Response) {
        frame(context, 450., true, events, |ui| {
            let outside = ui.text_edit_singleline(&mut String::new());
            let anchor = ui.add_enabled(enabled, egui::Button::new("Launch"));
            let inside = if command {
                // Expose the item's response independently of whether it was chosen.
                let mut inside = None;
                command_menu(&anchor, RectAlign::BOTTOM_START, |ui| {
                    let item = ui.button("Choose");
                    let chosen = item.clicked();
                    inside = Some(item);
                    chosen.then_some(())
                });
                inside
            } else {
                control_popover(&anchor, |ui| ui.button("Edit"))
            };
            (anchor, inside, outside)
        })
        .0
    }

    fn click(point: Pos2) -> Vec<Event> {
        [true, false]
            .into_iter()
            .flat_map(|pressed| pointer(point, pressed))
            .collect()
    }

    #[test]
    fn command_choices_close_but_control_clicks_keep_the_popover_open() {
        for command in [true, false] {
            let context = Context::default();
            let (anchor, _, _) = draw(&context, command, true, vec![]);
            let id = Popup::default_response_id(&anchor);
            draw(&context, command, true, click(anchor.rect.center()));
            let (_, inside, outside) = draw(&context, command, true, vec![]);
            let inside = inside.expect("launcher opened the popup");
            let (_, clicked, _) = draw(&context, command, true, click(inside.rect.center()));
            assert!(clicked.unwrap().clicked());
            assert_eq!(Popup::is_id_open(&context, id), !command);

            if !command {
                let (_, _, clicked) = draw(&context, command, true, click(outside.rect.center()));
                assert!(clicked.clicked());
                assert!(!Popup::is_id_open(&context, id));
                assert!(clicked.has_focus());

                anchor.request_focus();
                draw(&context, command, true, key(Key::Enter));
                let (_, inside, outside) = draw(&context, command, true, vec![]);
                assert!(inside.is_some());
                let (_, _, clicked) = draw(&context, command, true, click(outside.rect.center()));
                assert!(!Popup::is_id_open(&context, id));
                assert!(
                    clicked.has_focus(),
                    "outside dismissal must not take focus back"
                );
            }
        }
    }

    #[test]
    fn escape_returns_keyboard_focus_to_the_launcher_but_not_to_a_disabled_one() {
        for command in [true, false] {
            let context = Context::default();
            let (anchor, _, _) = draw(&context, command, true, vec![]);
            anchor.request_focus();
            draw(&context, command, true, key(Key::Enter));
            draw(&context, command, true, vec![]);
            let (_, inside, _) = draw(&context, command, true, key(Key::Tab));
            let inside = inside.expect("keyboard opened the popup");
            assert!(
                inside.has_focus(),
                "Tab should reach the first popup control"
            );
            draw(&context, command, true, key(Key::Escape));
            assert!(!Popup::is_any_open(&context));
            assert!(anchor.has_focus());

            draw(&context, command, true, key(Key::Enter));
            assert!(Popup::is_any_open(&context));
            if command {
                draw(&context, command, true, vec![]);
                draw(&context, command, true, key(Key::Tab));
                let (_, choice, _) = draw(&context, command, true, key(Key::Enter));
                assert!(choice.unwrap().clicked());
                assert!(!Popup::is_any_open(&context));
                assert!(
                    anchor.has_focus(),
                    "keyboard selection should return to the launcher"
                );
                draw(&context, command, true, key(Key::Enter));
                assert!(Popup::is_any_open(&context));
            }
            draw(&context, command, false, vec![]);
            assert!(!Popup::is_any_open(&context));
        }
    }
}
