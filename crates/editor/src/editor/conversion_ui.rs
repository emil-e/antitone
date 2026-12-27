//! The input choice and its persistent Negative controls belong to the document.
//! Only the selected visit owns work that measures a particular photograph.
use super::{
    analysis, auto_crop, auto_orient, editing::session::Writer, flat, photo_scope::Photos, tool,
    ui, viewer,
};
use crate::{application::Task, processing::InputSettings};
use std::rc::{Rc, Weak};

mod baseline;
mod film;
mod geometry;
pub(super) mod negative;
pub(super) mod picks;
#[cfg(test)]
mod standalone;

const CONTROL_LABEL: &str = "Conversion settings";

pub(super) struct InterpretationPanel {
    pub(super) photos: Weak<Photos>,
    pub(super) negative: Negative,
    pub(super) confirmation: Option<Task<()>>,
}

pub(super) struct Negative {
    writer: Writer,
    photos: Weak<Photos>,
    tools: tool::Tools,
    viewer: viewer::Handle,
    analysis: Weak<analysis::Analyze>,
    auto_crop: Weak<auto_crop::AutoCrop>,
    auto_orient: Weak<auto_orient::AutoOrient>,
    flat: Weak<flat::FlatField>,
    pub(super) hold_midtone_colour: bool,
}

impl InterpretationPanel {
    pub(super) fn new(
        photos: &Rc<Photos>,
        analysis: &Rc<analysis::Analyze>,
        crop: &Rc<auto_crop::AutoCrop>,
        orient: &Rc<auto_orient::AutoOrient>,
        flat: &Rc<flat::FlatField>,
    ) -> Self {
        Self {
            photos: Rc::downgrade(photos),
            negative: Negative {
                writer: photos.writer.clone(),
                photos: Rc::downgrade(photos),
                tools: photos.tools.handle(),
                viewer: photos.viewer.borrow().handle(),
                analysis: Rc::downgrade(analysis),
                auto_crop: Rc::downgrade(crop),
                auto_orient: Rc::downgrade(orient),
                flat: Rc::downgrade(flat),
                hold_midtone_colour: true,
            },
            confirmation: None,
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        picker: &mut super::file_picker::FilePicker,
    ) {
        let Some(photos) = self.photos.upgrade() else {
            return;
        };
        ui.push_id("conversion", |ui| {
            self.input_mode_control(ui, pass, &photos);
            // The input selector can reserve the workspace during this pass.
            if pass.input.is_blocked() {
                ui.disable();
            }
            if let Ok(project) = photos.writer.reader().effective()
                && project.input.is_negative()
            {
                self.negative.show(ui, pass, &project.input, picker);
            }
        });
    }
}

impl Negative {
    fn input(&self) -> Option<InputSettings> {
        Some(self.writer.reader().effective().ok()?.input.clone())
    }

    fn picks(&self) -> Option<Rc<picks::Picks>> {
        Some(self.photos.upgrade()?.visit.borrow().conversion.clone())
    }

    fn photo_pick_available(&self, pass: &ui::Pass<'_>) -> bool {
        !pass.input.is_blocked()
            && self.viewer.current().id().is_some_and(|id| {
                self.writer
                    .reader()
                    .accepted()
                    .is_ok_and(|doc| doc.project.contains_source(id))
            })
    }

    fn show(
        &mut self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        input: &InputSettings,
        picker: &mut super::file_picker::FilePicker,
    ) {
        let Some(scan) = input.scan() else { return };
        self.material_control(ui, pass, input.is_colour_negative());
        let colour = self.input().is_some_and(|input| input.is_colour_negative());
        if colour {
            self.scan_light_controls(ui, pass, scan.illumination);
        }
        let capabilities = input.capabilities();
        if capabilities.flat_field
            && let (Some(flat), Some(photos)) = (self.flat.upgrade(), self.photos.upgrade())
        {
            flat.controls(ui, &photos, picker, &pass.cx);
        }
        self.calibration_controls(ui, pass);
        self.scan_geometry_controls(ui, pass, scan.orientation, capabilities.auto_crop);
        self.negative_response_controls(ui, pass);
        self.noise_reduction_controls(ui, pass, colour);
        if colour {
            self.film_white_balance_controls(ui, pass);
        }
        self.film_exposure_controls(ui, pass);
    }

    fn analyze_roll_control(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>, uncalibrated: bool) {
        let (Some(analysis), Some(photos)) = (self.analysis.upgrade(), self.photos.upgrade())
        else {
            return;
        };
        let active = analysis.is_active();
        let (label, help) = if active && !pass.input.is_blocked() {
            (
                "Close review",
                "Exit analysis without applying the proposal.",
            )
        } else if self.input().is_some_and(|input| input.is_black_and_white()) {
            (
                "Analyze roll…",
                "Set film base and exposure from the roll. If clear film is scarce, estimate Dmin from picture shadows.",
            )
        } else {
            (
                "Analyze roll…",
                "Set film base, gamma balance, white balance and exposure from the roll. If clear film is scarce, estimate Dmin from picture shadows.",
            )
        };
        let enabled = !pass.input.is_blocked() && self.viewer.current().id().is_some();
        let manual = (!active).then_some(ui::SectionTool {
            icon: ui::Icon::Edit,
            name: "Set picture area for roll",
            help: "Draw one picture area for all scans if Analyze misses the picture or includes borders.",
            enabled,
        });
        let (launch, edit) = ui::InspectorAction::new(label, help)
            .with_icon(ui::Icon::Analyze, label)
            .enabled(enabled)
            .show_split(ui, enabled && uncalibrated && self.tools.vacant(), manual);
        if launch.clicked() {
            if active {
                photos.end_tool();
            } else {
                analysis.request(analysis::Mode::Automatic, &photos, &pass.cx);
            }
        } else if edit.is_some_and(|button| button.clicked()) {
            analysis.request(analysis::Mode::Manual, &photos, &pass.cx);
        }
    }
}
