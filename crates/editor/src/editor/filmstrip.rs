use super::{
    Editor, FileAction, SourceId, UiContext,
    roll_order::{self, Drag, Sort, View},
    roll_selection::{PhotoCardAction, take_navigation_step},
    thumbnails,
    tool::RollPreview,
    ui::{CONTROL_HEIGHT, ContactSheetLayout, Icon, Reveal, ToolBar, focused_delete, icons},
};
use std::ops::Range;

pub(super) const MIN_HEIGHT: f32 = 52.;
pub(super) const MAX_HEIGHT: f32 = 240.;
pub(super) const PANEL_ID: &str = "thumbnail-filmstrip";

#[derive(Default)]
pub(super) struct State {
    reveal: Reveal,
    focus_photo: Option<SourceId>,
}

impl Editor {
    pub(super) fn show_filmstrip(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) -> thumbnails::ThumbnailProvider {
        if self.fullscreen.is_some() {
            self.document.roll_order.cancel_drag(ui.ctx());
            return thumbnails::ThumbnailProvider::begin(self, Default::default(), ui.ctx());
        }
        let preview = self
            .with_current_tool(|tool, editor| tool.roll_preview(editor))
            .unwrap_or_default();
        show_preview(self, ui, preview, cx)
    }

    #[cfg(test)]
    pub(super) fn hidden_filmstrip(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        self.document.roll_order.cancel_drag(ui.ctx());
        thumbnails::ThumbnailProvider::default().publish_demand(self, ui.ctx(), cx);
    }

    #[cfg(test)]
    pub(super) fn filmstrip(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        self.show_filmstrip(ui, cx)
            .publish_demand(self, ui.ctx(), cx);
    }
}

fn show_preview(
    editor: &mut Editor,
    ui: &mut egui::Ui,
    mut preview: RollPreview,
    cx: &UiContext<'_, Editor>,
) -> thumbnails::ThumbnailProvider {
    let mut thumbnails =
        thumbnails::ThumbnailProvider::begin(editor, std::mem::take(&mut preview.images), ui.ctx());
    let actions = show_cards(editor, ui, &mut thumbnails, &preview);
    if actions.remove {
        editor.request_removal(cx);
    }
    if let Some(slot) = actions.drop_slot {
        editor.drop_photo_order(slot);
        ui.ctx().request_repaint();
    }

    if let Some((index, action)) = actions.select {
        editor.activate_photo_card(index, action, cx);
        ui.ctx().request_repaint();
    } else if let Some((index, target)) = actions.navigate {
        editor.select_roll_photo(index, egui::Modifiers::NONE, cx);
        editor.document.filmstrip.focus_photo = Some(target);
        ui.ctx().request_repaint();
    }
    if let Some(sort) = actions.sort {
        editor.sort_photos(sort, cx);
    }
    if actions.add_scans {
        editor.file_action(FileAction::Add, ui.ctx(), cx);
    }
    thumbnails
}

#[derive(Default)]
struct Actions {
    select: Option<(usize, PhotoCardAction)>,
    navigate: Option<(usize, SourceId)>,
    remove: bool,
    drop_slot: Option<usize>,
    sort: Option<Sort>,
    add_scans: bool,
}

fn show_cards(
    editor: &mut Editor,
    ui: &mut egui::Ui,
    thumbnails: &mut thumbnails::ThumbnailProvider,
    preview: &RollPreview,
) -> Actions {
    let mut actions = Actions::default();
    let resized_height = panel(ui, editor.preferences.filmstrip_height, |ui, layout| {
        let project = editor.document.state.project.clone();
        let can_drag = ui.is_enabled() && project.sources.len() > 1 && editor.reorder_available();
        let gap = ToolBar::GAP;
        let size = ((ui.available_height() - gap) * 0.5)
            .floor()
            .clamp(1., CONTROL_HEIGHT);
        let card_gap = ui.spacing().item_spacing.x;
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(
            egui::vec2(CONTROL_HEIGHT, 2. * size + gap),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                let spacing = ui.spacing_mut();
                spacing.item_spacing.y = gap;
                spacing.interact_size.y = size;

                actions.add_scans = icons::button_at(
                    ui,
                    Icon::Add,
                    editor.file_command_available(),
                    "Add Scans…",
                    "Add Scans…",
                    size,
                )
                .clicked();
                let can_sort = can_drag && editor.document.roll_order.drag.is_none();
                actions.sort = roll_order::sort_control(ui, can_sort, size);
            },
        );
        ui.spacing_mut().item_spacing.x = card_gap;
        ui.add(egui::Separator::default().spacing(1.));

        let order: Vec<_> = project.source_ids().collect();
        let view = &mut editor.document.roll_order;
        if !can_drag
            || view
                .drag
                .as_ref()
                .is_some_and(|drag| !drag.current(order.iter().copied()))
        {
            view.cancel_drag(ui.ctx());
        }

        let active = editor.document.visit.current_source;
        let target = active
            .filter(|_| editor.document.roll_order.drag.is_none())
            .and_then(|id| {
                let index = order.iter().position(|source| *source == id)?;
                let start = index as f32 * layout.pitch();
                Some((id, start, start + layout.size().x))
            });
        let focus_photo = editor.document.filmstrip.focus_photo.take();
        let mut reveal = std::mem::take(&mut editor.document.filmstrip.reveal);
        visible_cards(
            ui,
            layout,
            order.len(),
            &mut reveal,
            target,
            |ui, content, indices| {
                let pitch = layout.pitch();
                for index in indices {
                    let id = order[index];
                    let active = editor.document.visit.current_source == Some(id);
                    let selected = active || editor.document.roll_selection.contains(id);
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
                    let source = project.source(id).expect("filmstrip source");
                    let path = editor.document.source_path(id).expect("filmstrip locator");
                    let contents = thumbnails::card::Card {
                        image: thumbnails.lookup(editor, source, &path),
                        warning: preview
                            .warnings
                            .iter()
                            .find(|(source, _)| *source == id)
                            .map(|(_, reason)| reason.clone())
                            .or_else(|| editor.source_tool_warning(id)),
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

                    let response = card.response;
                    if focus_photo == Some(id) && response.enabled() {
                        response.request_focus();
                    }
                    let drag = &mut editor.document.roll_order.drag;
                    if starts_drag {
                        *drag = Some(Drag::new(
                            order.to_vec(),
                            id,
                            &editor.document.roll_selection,
                            name.into_owned(),
                            drag_preview,
                        ));
                    } else if drag.is_none() {
                        if let Some(action) = PhotoCardAction::on_click(&response) {
                            actions.select = Some((index, action));
                        }
                        if response.secondary_clicked() && !selected {
                            actions.select =
                                Some((index, PhotoCardAction::Select(egui::Modifiers::NONE)));
                        }
                    }
                    if drag.as_ref().is_some_and(|drag| drag.contains(id)) {
                        ui.painter().rect_filled(
                            response.rect,
                            4.,
                            egui::Color32::from_black_alpha(100),
                        );
                    }

                    let dragging = drag.is_some();
                    if !dragging
                        && response.enabled()
                        && response.has_focus()
                        && editor.workspace_input.shortcuts_allowed(ui.ctx())
                    {
                        editor.select_active_shortcut(ui.ctx());
                        if !editor.editing() && focused_delete(&response, &editor.workspace_input) {
                            actions.remove = true;
                        } else if actions.select.is_none()
                            && let Some(step) = take_navigation_step(ui.ctx())
                            && let Some(index) = index.checked_add_signed(step)
                            && let Some(&target) = order.get(index)
                        {
                            actions.navigate = Some((index, target));
                        }
                    }
                    actions.remove |= card_menu(&response, dragging, selected && !editor.editing());
                    if !dragging {
                        let help = error.unwrap_or_else(|| path.display().to_string());
                        response.on_hover_text(&help).on_disabled_hover_text(help);
                    }
                }
                actions.drop_slot =
                    drag_feedback(&mut editor.document.roll_order, ui, content, pitch);
            },
        );
        editor.document.filmstrip.reveal = reveal;
    });
    if let Some(height) = resized_height {
        editor.preferences.filmstrip_height = height;
    }
    actions
}

fn panel(
    ui: &mut egui::Ui,
    preferred_height: f32,
    body: impl FnOnce(&mut egui::Ui, ContactSheetLayout),
) -> Option<f32> {
    let max_height = (ui.ctx().content_rect().height() * 0.35).clamp(MIN_HEIGHT, MAX_HEIGHT);
    let height = preferred_height.min(max_height).min(ui.available_height());
    let panel_id = egui::Id::new(PANEL_ID);
    if let Some(mut state) = egui::containers::panel::PanelState::load(ui.ctx(), panel_id) {
        // Window constraints must not replace the user's preferred height.
        state.outer_rect.min.y = state.outer_rect.max.y - height;
        ui.ctx()
            .data_mut(|data| data.insert_persisted(panel_id, state));
    }
    let strip = egui::Panel::bottom(panel_id)
        .resizable(true)
        .default_size(height)
        .min_size(MIN_HEIGHT)
        .max_size(max_height)
        .frame(
            egui::Frame::side_top_panel(ui.style())
                .inner_margin(egui::Margin {
                    left: 6,
                    ..egui::Margin::symmetric(10, 6)
                })
                .fill(egui::Color32::from_gray(22)),
        )
        .show(ui, |ui| {
            ui.take_available_height();
            let layout = ContactSheetLayout::new(ui.available_height(), height < 90.);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Min), |ui| {
                body(ui, layout)
            });
        });
    let actual = strip.response.rect.height();
    ((actual - height).abs() > 0.5).then(|| actual.clamp(MIN_HEIGHT, MAX_HEIGHT))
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

fn drag_feedback(view: &mut View, ui: &egui::Ui, content: egui::Rect, pitch: f32) -> Option<usize> {
    let drag = view.drag.as_ref()?;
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
        view.cancel_drag(ui.ctx());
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
