use super::{
    roll_order::Sort,
    ui::{self, CONTROL_HEIGHT, ContactSheetLayout, Icon, ToolBar, icons},
};

pub(super) const MIN_HEIGHT: f32 = 52.;
pub(super) const MAX_HEIGHT: f32 = 240.;
pub(super) const PANEL_ID: &str = "thumbnail-filmstrip";

pub(super) fn show<R>(
    ui: &mut egui::Ui,
    preferred_height: &mut f32,
    body: impl FnOnce(&mut egui::Ui, ContactSheetLayout) -> R,
) -> R {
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
            })
            .inner
        });
    let actual = strip.response.rect.height();
    if (actual - height).abs() > 0.5 {
        *preferred_height = actual.clamp(MIN_HEIGHT, MAX_HEIGHT);
    }
    strip.inner
}

pub(super) struct ToolbarResponse {
    pub add_scans: bool,
    pub sort: Option<Sort>,
}

pub(super) fn toolbar(ui: &mut egui::Ui, can_add: bool, can_sort: bool) -> ToolbarResponse {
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

            let add_scans =
                icons::button_at(ui, Icon::Add, can_add, "Add Scans…", "Add Scans…", size)
                    .clicked();
            ToolbarResponse {
                add_scans,
                sort: sort_control(ui, can_sort, size),
            }
        },
    );
    ui.spacing_mut().item_spacing.x = card_gap;
    ui.add(egui::Separator::default().spacing(1.));
    buttons.inner
}

fn sort_control(ui: &mut egui::Ui, enabled: bool, size: f32) -> Option<Sort> {
    let button = icons::button_at(ui, Icon::Sort, enabled, "Sort photos", "Sort photos", size);
    ui::command_menu(&button, egui::RectAlign::TOP_START, |ui| {
        ui.label("File name");
        for (sort, label) in [
            (Sort::NameAscending, "A to Z"),
            (Sort::NameDescending, "Z to A"),
        ] {
            if ui.button(label).clicked() {
                return Some(sort);
            }
        }

        ui.separator();
        ui.label("Capture time");
        for (sort, label) in [
            (Sort::CaptureOldest, "Oldest first"),
            (Sort::CaptureNewest, "Newest first"),
        ] {
            if ui.button(label).clicked() {
                return Some(sort);
            }
        }
        None
    })
}
