use super::{
    SourceId,
    context::Context,
    roll_order::{self, Drag, Reordering, Sort},
    roll_selection::{CardResponse, PhotoCardAction, select_active_shortcut, take_navigation_step},
    thumbnails,
    tool::RollPreview,
    ui::{CONTROL_HEIGHT, ContactSheetLayout, Icon, Reveal, ToolBar, focused_delete, icons},
    viewer::Viewer,
    workspace_input::WorkspaceInput,
};
use std::ops::Range;

pub(super) const MIN_HEIGHT: f32 = 52.;
pub(super) const MAX_HEIGHT: f32 = 240.;
pub(super) const PANEL_ID: &str = "thumbnail-filmstrip";

pub(super) struct Filmstrip {
    reveal: Reveal,
    focus_photo: Option<SourceId>,
    pub reorder: Reordering,
}

pub(super) struct Options<'a> {
    pub height: &'a mut f32,
    pub can_add: bool,
    pub preview: &'a RollPreview,
}

#[derive(Default)]
pub(super) struct Response {
    pub card: CardResponse,
    pub add_scans: bool,
    pub remove: bool,
}

impl Filmstrip {
    pub fn new(reorder: Reordering) -> Self {
        Self {
            reveal: Default::default(),
            focus_photo: None,
            reorder,
        }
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
        let mut sort = None;
        let Options {
            height,
            can_add,
            preview,
        } = options;
        let resized_height = panel(ui, *height, |ui, layout| {
            let editing = self.reorder.editing();
            let can_drag = ui.is_enabled()
                && project.sources.len() > 1
                && !editing
                && !input.is_blocked()
                && !self.reorder.sorting();
            let can_sort = can_drag && self.reorder.drag.is_none();
            (response.add_scans, sort) = controls(ui, can_add, can_sort);

            if !can_drag
                || self
                    .reorder
                    .drag
                    .as_ref()
                    .is_some_and(|drag| !drag.current(project.source_ids()))
            {
                self.reorder.cancel_drag(ui.ctx());
            }
            let target = viewer
                .selection()
                .active()
                .filter(|_| self.reorder.drag.is_none())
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
                        let drag = &mut self.reorder.drag;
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
                                select =
                                    Some((index, PhotoCardAction::Select(egui::Modifiers::NONE)));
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
                            if !editing && focused_delete(&card_response, input) {
                                response.remove = true;
                            } else if select.is_none()
                                && let Some(step) = take_navigation_step(ui.ctx())
                                && let Some(index) = index.checked_add_signed(step)
                                && let Some(target) = project.sources.get(index)
                            {
                                select =
                                    Some((index, PhotoCardAction::Select(egui::Modifiers::NONE)));
                                self.focus_photo = Some(target.id);
                            }
                        }
                        response.remove |=
                            card_menu(&card_response, dragging, selected && !editing);
                        if !dragging {
                            let help = error.unwrap_or_else(|| path.display().to_string());
                            card_response
                                .on_hover_text(&help)
                                .on_disabled_hover_text(help);
                        }
                    }
                    drop_slot = drag_feedback(&mut self.reorder, ui, content, pitch);
                },
            );
        });
        if let Some(resized) = resized_height {
            *height = resized;
        }
        if let Some(slot) = drop_slot {
            self.reorder.drop_at(slot, cx);
            ui.ctx().request_repaint();
        }
        if let Some((index, action)) = select {
            response.card = action.apply(index, viewer, cx);
            ui.ctx().request_repaint();
        }
        if let Some(sort) = sort {
            self.reorder.sort(sort, cx);
        }
        response
    }
}

fn controls(ui: &mut egui::Ui, can_add: bool, can_sort: bool) -> (bool, Option<Sort>) {
    let gap = ToolBar::GAP;
    let size = ((ui.available_height() - gap) * 0.5)
        .floor()
        .clamp(1., CONTROL_HEIGHT);
    let card_gap = ui.spacing().item_spacing.x;
    ui.spacing_mut().item_spacing.x = gap;
    let buttons = ui.allocate_ui_with_layout(
        egui::vec2(CONTROL_HEIGHT, 2. * size + gap),
        egui::Layout::top_down(egui::Align::Center),
        |ui| {
            let spacing = ui.spacing_mut();
            spacing.item_spacing.y = gap;
            spacing.interact_size.y = size;

            let add = icons::button_at(ui, Icon::Add, can_add, "Add Scans…", "Add Scans…", size)
                .clicked();
            (add, roll_order::sort_control(ui, can_sort, size))
        },
    );
    ui.spacing_mut().item_spacing.x = card_gap;
    ui.add(egui::Separator::default().spacing(1.));
    buttons.inner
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

fn drag_feedback(
    view: &mut Reordering,
    ui: &egui::Ui,
    content: egui::Rect,
    pitch: f32,
) -> Option<usize> {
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
