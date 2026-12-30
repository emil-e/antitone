use super::{
    SourceId,
    context::Context,
    roll_order::RollOrder,
    roll_selection::{CardResponse, PhotoCardAction, select_active_shortcut, take_navigation_step},
    thumbnails,
    tool::RollPreview,
    ui::{ContactSheetLayout, Reveal, focused_delete},
    viewer::Viewer,
    workspace_input::WorkspaceInput,
};
use std::ops::Range;

mod drag;
use drag::Drag;

#[derive(Default)]
pub(super) struct Filmstrip {
    reveal: Reveal,
    focus_photo: Option<SourceId>,
    drag: Option<Drag>,
}

pub(super) struct Options<'a> {
    pub layout: ContactSheetLayout,
    pub order: &'a RollOrder,
    pub can_remove: bool,
    pub preview: &'a RollPreview,
}

#[derive(Default)]
pub(super) struct Response {
    pub card: CardResponse,
    pub remove: bool,
}

impl Filmstrip {
    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn cancel_drag(&mut self) {
        self.drag = None;
    }

    pub fn handle_drag_shortcuts(
        &mut self,
        context: &egui::Context,
        workspace_available: bool,
    ) -> bool {
        if self.drag.is_none() {
            return false;
        }
        if workspace_available
            && context
                .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.cancel_drag();
            context.request_repaint();
            context.stop_dragging();
        }
        true
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        viewer: &mut Viewer,
        thumbnails: &mut thumbnails::Pass<'_>,
        input: &WorkspaceInput,
        cx: &Context<'_>,
        options: Options<'_>,
    ) -> Response {
        let Some(document) = viewer.roll() else {
            return Response::default();
        };
        let project = &document.project;
        let mut response = Response::default();
        let mut select = None;
        let mut drop_slot = None;
        let Options {
            layout,
            order,
            can_remove,
            preview,
        } = options;
        let can_drag = ui.is_enabled() && order.available(cx);
        if !can_drag
            || self
                .drag
                .as_ref()
                .is_some_and(|drag| !drag.current(project.source_ids()))
        {
            self.cancel_drag();
        }

        let target = viewer
            .selection()
            .active()
            .filter(|_| self.drag.is_none())
            .and_then(|id| {
                let index = viewer.selection().active_index(project)?;
                let start = index as f32 * layout.pitch();
                Some((id, start, start + layout.size().x))
            });
        let focus_photo = self.focus_photo.take();
        visible_cards(
            ui,
            layout,
            project.sources.len(),
            &mut self.reveal,
            target,
            |ui, content, indices| {
                let pitch = layout.pitch();
                for index in indices {
                    let source = &project.sources[index];
                    let id = source.id;
                    let active = viewer.selection().active() == Some(id);
                    let selected = viewer.selection().contains(id);
                    let card = layout.begin(
                        ui,
                        content.min + egui::vec2(index as f32 * pitch, 0.),
                        ui.id().with(id.0),
                        selected,
                        active,
                        ui.is_enabled().then(|| {
                            if can_drag {
                                egui::Sense::click_and_drag()
                            } else {
                                egui::Sense::click()
                            }
                        }),
                    );

                    let starts_drag =
                        can_drag && card.response.drag_started_by(egui::PointerButton::Primary);
                    let path = document.source_path(id).expect("filmstrip locator");
                    let contents = thumbnails::card::Card {
                        image: thumbnails.lookup(source),
                        warning: preview
                            .warnings
                            .iter()
                            .find(|(source, _)| *source == id)
                            .map(|(_, reason)| reason.clone()),
                        outline: preview
                            .outlines
                            .iter()
                            .find(|(source, _)| *source == id)
                            .map(|(_, points)| points),
                    };
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let drag_preview = starts_drag
                        .then(|| contents.image.camera_preview.clone())
                        .flatten();
                    let error = contents.show(ui, &card, &name);

                    let card_response = card.response;
                    if focus_photo == Some(id) && card_response.enabled() {
                        card_response.request_focus();
                    }
                    let drag = &mut self.drag;
                    if starts_drag {
                        *drag = Some(Drag::new(
                            project.source_ids().collect(),
                            id,
                            viewer.selection(),
                            name.into_owned(),
                            drag_preview,
                        ));
                    } else if drag.is_none() {
                        if let Some(action) = PhotoCardAction::on_click(&card_response) {
                            select = Some((index, action));
                        }
                        if card_response.secondary_clicked() && !selected {
                            select = Some((index, PhotoCardAction::Select(egui::Modifiers::NONE)));
                        }
                    }
                    if drag.as_ref().is_some_and(|drag| drag.contains(id)) {
                        ui.painter().rect_filled(
                            card_response.rect,
                            4.,
                            egui::Color32::from_black_alpha(100),
                        );
                    }

                    let dragging = drag.is_some();
                    if !dragging
                        && card_response.enabled()
                        && card_response.has_focus()
                        && input.shortcuts_allowed(ui.ctx())
                    {
                        select_active_shortcut(viewer, ui.ctx());
                        if can_remove && focused_delete(&card_response, input) {
                            response.remove = true;
                        } else if select.is_none()
                            && let Some(step) = take_navigation_step(ui.ctx())
                            && let Some(index) = index.checked_add_signed(step)
                            && let Some(target) = project.sources.get(index)
                        {
                            select = Some((index, PhotoCardAction::Select(egui::Modifiers::NONE)));
                            self.focus_photo = Some(target.id);
                        }
                    }
                    response.remove |= card_menu(&card_response, dragging, selected && can_remove);
                    if !dragging {
                        let help = error.unwrap_or_else(|| path.display().to_string());
                        card_response
                            .on_hover_text(&help)
                            .on_disabled_hover_text(help);
                    }
                }
                drop_slot = drag_feedback(&mut self.drag, ui, content, pitch);
            },
        );
        if let Some(slot) = drop_slot
            && let Some(drag) = self.drag.take()
        {
            order.move_photos(&drag.order, &drag.moved, slot, cx);
            ui.ctx().request_repaint();
        }
        if let Some((index, action)) = select {
            response.card = action.apply(index, viewer, cx);
            ui.ctx().request_repaint();
        }
        response
    }
}

fn visible_cards(
    ui: &mut egui::Ui,
    layout: ContactSheetLayout,
    count: usize,
    reveal: &mut Reveal,
    target: Option<(SourceId, f32, f32)>,
    body: impl FnOnce(&mut egui::Ui, egui::Rect, Range<usize>),
) {
    let mut scroll = egui::ScrollArea::horizontal().animated(false);
    if let Some(offset) = reveal.offset(target, false) {
        scroll = scroll.horizontal_scroll_offset(offset);
    }
    let output = scroll.show_viewport(ui, |ui, viewport| {
        let pitch = layout.pitch();
        let width = (count as f32 * pitch).max(ui.available_width());
        let (content, _) =
            ui.allocate_exact_size(egui::vec2(width, layout.size().y), egui::Sense::hover());
        let first = (viewport.min.x / pitch).floor().max(0.) as usize;
        let last = (viewport.max.x / pitch).ceil().max(0.) as usize;
        body(ui, content, first..last.min(count));
    });
    reveal.observe(output.state.offset.x, output.inner_rect.width());
}

fn drag_feedback(
    active: &mut Option<Drag>,
    ui: &egui::Ui,
    content: egui::Rect,
    pitch: f32,
) -> Option<usize> {
    let drag = active.as_ref()?;
    let (focused, released, held) = ui.input(|input| {
        (
            input.focused,
            input.pointer.button_released(egui::PointerButton::Primary),
            input.pointer.primary_down(),
        )
    });
    if focused
        && (released || held)
        && let Some(slot) = drag.position(ui, content, pitch)
    {
        if released {
            return Some(slot);
        }
        drag.paint(ui, content, pitch, slot);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
    }
    if !held || !focused {
        *active = None;
        ui.ctx().request_repaint();
    }
    None
}

fn card_menu(response: &egui::Response, dragging: bool, can_remove: bool) -> bool {
    let mut remove = false;
    response.context_menu(|ui| {
        // Popup UIs do not inherit the card's disabled parent.
        if !response.enabled() || dragging {
            ui.disable();
        }
        if ui
            .add_enabled(can_remove, egui::Button::new("Remove selected photos…"))
            .clicked()
        {
            remove = true;
            ui.close();
        }
    });
    remove
}
