//! Document-owned Negative controls. The workspace chooses when to show them
//! and lends the current visit's pickers for the duration of the pass.
use super::{analysis, auto_crop, auto_orient, editing::session::Writer, flat, tool, ui, viewer};
use crate::processing::InputSettings;
use std::rc::{Rc, Weak};

mod baseline;
mod film;
mod geometry;
pub(super) mod negative;
pub(super) mod picks;
#[cfg(test)]
mod standalone;

const CONTROL_LABEL: &str = "Conversion settings";

pub(super) struct Negative {
    writer: Writer,
    tools: tool::Tools,
    viewer: viewer::Handle,
    analysis: Weak<analysis::Analyze>,
    auto_crop: Weak<auto_crop::AutoCrop>,
    auto_orient: Weak<auto_orient::AutoOrient>,
    pub(super) flat: flat::Controls,
    pub(super) hold_midtone_colour: bool,
}

impl Negative {
    pub(super) fn new(
        writer: Writer,
        viewer: viewer::Handle,
        tools: tool::Tools,
        analysis: &Rc<analysis::Analyze>,
        crop: &Rc<auto_crop::AutoCrop>,
        orient: &Rc<auto_orient::AutoOrient>,
        flat: flat::Controls,
    ) -> Self {
        Self {
            writer,
            tools,
            viewer,
            analysis: Rc::downgrade(analysis),
            auto_crop: Rc::downgrade(crop),
            auto_orient: Rc::downgrade(orient),
            flat,
            hold_midtone_colour: true,
        }
    }

    fn input(&self) -> Option<InputSettings> {
        Some(self.writer.reader().effective().ok()?.input.clone())
    }

    fn photo_pick_available(&self, pass: &ui::Pass<'_>) -> bool {
        !pass.input.is_blocked()
            && self.viewer.current().id().is_some_and(|id| {
                self.writer
                    .reader()
                    .accepted()
                    .is_ok_and(|doc| doc.project.contains_photo(id))
            })
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        pass: &ui::Pass<'_>,
        picks: &mut picks::Picks,
        picker: &mut super::file_picker::FilePicker,
    ) {
        let Ok(project) = self.writer.reader().effective() else {
            return;
        };
        let input = &project.input;
        let Some(scan) = input.scan() else { return };
        if pass.input.is_blocked() {
            ui.disable();
        }
        self.material_control(ui, pass, input.is_colour_negative());
        let colour = self.input().is_some_and(|input| input.is_colour_negative());
        if colour {
            self.capture_setup_controls(ui, pass, scan.capture_setup, &project.photos);
        }
        let capabilities = input.capabilities();
        if capabilities.flat_field {
            self.flat.show(ui, picker, &pass.cx);
        }
        self.calibration_controls(ui, pass, picks);
        self.scan_geometry_controls(ui, pass, scan.orientation, capabilities.auto_crop);
        self.negative_response_controls(ui, pass);
        self.noise_reduction_controls(ui, pass, colour);
        if colour {
            self.film_white_balance_controls(ui, pass, picks);
        }
        self.film_exposure_controls(ui, pass);
    }

    fn analyze_roll_control(&self, ui: &mut egui::Ui, pass: &ui::Pass<'_>, uncalibrated: bool) {
        let Some(analysis) = self.analysis.upgrade() else {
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
                analysis.dismiss();
            } else {
                analysis.request(analysis::Mode::Automatic, &pass.cx);
            }
        } else if edit.is_some_and(|button| button.clicked()) {
            analysis.request(analysis::Mode::Manual, &pass.cx);
        }
    }
}
