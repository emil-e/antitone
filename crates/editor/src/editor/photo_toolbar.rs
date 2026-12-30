//! Current-photo commands in the viewer bar, independent of the inspector tab.

use super::{
    auto_crop::AutoCrop,
    context::Context,
    crop_editor::ManualCrop,
    editing::{self, session::Editing},
    find_dust, measurement,
    photo_scope::PhotoScope,
    repair, tool,
    ui::{self, ToolBar},
    workspace_input::WorkspaceInput,
};
use crate::rendering::preview::PreviewRenderer;
use antitone_dust_detection::search::FindDust;
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub(super) struct PhotoToolbar<'a> {
    pub visit: &'a mut PhotoScope,
    pub editing: &'a Editing,
    pub auto_crop: &'a AutoCrop,
    pub repair_selection: &'a repair::Selection,
    pub measurements: &'a measurement::Services,
    pub detector: &'a FindDust,
    pub renderer: Option<&'a Arc<PreviewRenderer>>,
    pub input: &'a WorkspaceInput,
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    TurnLeft,
    TurnRight,
    FlipHorizontal,
    FlipVertical,
    Crop,
    Repair,
    FindDust,
}

const GROUP_GAP: f32 = 6.;

#[derive(Clone, Copy)]
pub(super) enum Layout {
    Full,
    Compact,
}

impl Layout {
    pub(super) fn width(self) -> f32 {
        ToolBar::VIEWER.width(match self {
            Self::Full => 7,
            Self::Compact => 4,
        }) + GROUP_GAP
    }
}

const ORIENTATION_COMMANDS: [(Action, ui::Icon, &str, &str); 4] = [
    (
        Action::TurnLeft,
        ui::Icon::TurnLeft,
        "Turn left",
        "Turn the displayed photo 90° left.",
    ),
    (
        Action::TurnRight,
        ui::Icon::TurnRight,
        "Turn right",
        "Turn the displayed photo 90° right.",
    ),
    (
        Action::FlipHorizontal,
        ui::Icon::FlipHorizontal,
        "Flip horizontal",
        "Flip the displayed photo left/right.",
    ),
    (
        Action::FlipVertical,
        ui::Icon::FlipVertical,
        "Flip vertical",
        "Flip the displayed photo top/bottom.",
    ),
];

impl PhotoToolbar<'_> {
    pub(super) fn show(
        &self,
        ui: &mut egui::Ui,
        layout: Layout,
        cx: &Context<'_>,
    ) -> Option<Action> {
        use ui::ToolButton;
        use ui::icons::Icon;

        let cropping = self.visit.crop.installation.is_active();
        let repairing = self.visit.repair.active();
        let finding_dust = self.visit.find_dust.is_active();
        let view = self.visit.view();
        let has_area = view.area().is_some();
        let commands_enabled = !cx.has_modal() && has_area && !self.visit.tools.occupied();
        let can_start = !self.input.is_blocked();
        let crop_enabled = cropping || can_start && has_area;
        let repair_enabled = repairing || can_start && self.visit.repair.available();
        let document = self.editing.accepted();
        let repairs_changed = view
            .id()
            .and_then(|source| document.repairs(source))
            .is_some();
        let mut action = None;

        ToolBar::VIEWER.show(ui, |ui| {
            match layout {
                Layout::Full => {
                    for (candidate, icon, name, help) in ORIENTATION_COMMANDS {
                        if ToolButton::command(icon, name, help)
                            .enabled(commands_enabled)
                            .show(ui)
                            .clicked()
                        {
                            action = Some(candidate);
                        }
                    }
                }
                Layout::Compact => {
                    let orientation = ToolButton::command(
                        Icon::TurnRight,
                        "Photo orientation",
                        "Turn or flip this photograph.",
                    )
                    .enabled(commands_enabled)
                    .show(ui);
                    action = ui::command_menu(&orientation, egui::RectAlign::BOTTOM_START, |ui| {
                        ORIENTATION_COMMANDS
                            .into_iter()
                            .find_map(|(candidate, _, name, _)| {
                                ui.button(name).clicked().then_some(candidate)
                            })
                    });
                }
            }
            ui.add_space(GROUP_GAP);
            if ToolButton::tool(
                Icon::Crop,
                "Crop & straighten",
                if cropping {
                    "Exit crop without applying the draft."
                } else {
                    "Edit this photo's crop and straighten."
                },
                cropping,
            )
            .enabled(crop_enabled)
            .changed(
                view.handle()
                    .selected()
                    .is_some_and(|photo| photo.effective_crop.is_some()),
            )
            .show(ui)
            .clicked()
            {
                action = Some(Action::Crop);
            }
            let repair = ToolButton::tool(
                Icon::Repair,
                "Repair",
                if repairing {
                    "Close Repair and keep completed repairs."
                } else {
                    "Repair: paint over a blemish or edit an existing repair."
                },
                repairing,
            )
            .enabled(repair_enabled)
            .changed(repairs_changed)
            .show(ui);
            let needs_calibration =
                document.project.input.is_negative() && !document.project.input.ready() && has_area;
            if repair.clicked() {
                action = Some(Action::Repair);
            } else if needs_calibration {
                repair.on_disabled_hover_text("Measure the film base before using Repair.");
            }
            let find = ToolButton::tool(
                Icon::FindDust,
                "Find dust",
                if finding_dust {
                    "Close Find dust without creating repairs."
                } else {
                    "Find dust and review suggestions on this negative."
                },
                finding_dust,
            )
            .enabled(finding_dust || can_start && find_dust::available(&document, view))
            .show(ui);
            if find.clicked() {
                action = Some(Action::FindDust);
            } else if !document.project.input.is_negative() {
                find.on_disabled_hover_text(
                    "Find dust is for film negatives. Use Repair to paint over blemishes.",
                );
            } else if needs_calibration {
                find.on_disabled_hover_text("Measure the film base before using Find dust.");
            }
        });

        action
    }

    pub(super) fn apply(&mut self, action: Action, cx: &Context<'_>) {
        match action {
            Action::Crop if !self.visit.crop.installation.is_active() => {
                self.begin_crop(&cx.status_handle())
            }
            Action::Repair if !self.visit.repair.active() => self.begin_repair(),
            Action::FindDust if !self.visit.find_dust.is_active() => self.begin_find_dust(cx),
            Action::Crop | Action::Repair | Action::FindDust => {
                self.visit.tools.handle().action(tool::Action::Dismiss, cx);
            }
            _ => {
                let view = self.visit.view();
                let result = editing::edit_photo_geometry(
                    &self.editing.writer(),
                    &view.handle(),
                    "Photo orientation",
                    |orientation, _| {
                        match action {
                            Action::TurnLeft => orientation.turn_counterclockwise(),
                            Action::TurnRight => orientation.turn_clockwise(),
                            Action::FlipHorizontal => orientation.flip_horizontal ^= true,
                            Action::FlipVertical => orientation.flip_vertical ^= true,
                            _ => unreachable!(),
                        }
                        Ok(())
                    },
                );
                match result {
                    Ok(true) => view.fit(),
                    Ok(false) => {}
                    Err(error) => cx
                        .status_handle()
                        .set(format!("Photo orientation rejected: {error}")),
                }
            }
        }
    }

    fn begin_crop(&mut self, status: &super::status::Handle) {
        if !self.input.is_blocked()
            && let Some(crop) = ManualCrop::open(
                self.visit.view(),
                self.editing.writer(),
                self.auto_crop.suggestions(),
                &self.visit.tools.handle(),
                status,
            )
        {
            self.visit.crop = crop;
        }
    }

    fn begin_repair(&mut self) {
        let (source, gpu) = self
            .measurements
            .inputs(self.visit.view().handle(), self.editing.reader());
        self.visit.repair.install(
            self.repair_selection.clone(),
            source,
            gpu,
            self.input.clone(),
        );
    }

    pub(super) fn dust_services(&self) -> find_dust::Services {
        find_dust::Services::new(
            self.detector.clone(),
            self.renderer.cloned(),
            self.measurements.current(),
        )
    }

    fn begin_find_dust(&mut self, cx: &Context<'_>) {
        let view = self.visit.view();
        if self.input.is_blocked() || !find_dust::available(&self.editing.accepted(), view) {
            return;
        }
        match self.dust_services().install(
            view,
            self.editing.writer(),
            &self.visit.tools.handle(),
            cx,
        ) {
            Ok(installation) => self.visit.find_dust = installation,
            Err(error) => cx.status_handle().set(error),
        }
    }
}
