use super::Negative;
use crate::{
    color::Balance,
    editor::ui,
    processing::{FilmInterpretation, InputSettings, Material, gamma_pivot_wb},
};

#[cfg(test)]
mod tests;

impl Negative {
    pub(super) fn gamma_pivot_tool(&self, pass: &ui::Pass<'_>) -> ui::SectionTool<'static> {
        let calibrated = self
            .writer
            .reader()
            .accepted()
            .ok()
            .and_then(|document| document.project.input.calibration())
            .is_some_and(|calibration| calibration.validate().is_ok());
        let available = !pass.input.is_blocked() && calibrated;
        let active = available && self.hold_midtone_colour;
        ui::SectionTool {
            icon: ui::icons::Icon::Pin {
                active,
                filled: active,
            },
            enabled: available,
            name: "Hold midtone colour",
            help: if !calibrated {
                "Measure Dmin first."
            } else if active {
                "Turn off Film white-balance compensation for gamma edits."
            } else {
                "Hold the colour of a fixed middle grey while adjusting gamma."
            },
        }
    }

    pub(in crate::editor) fn toggle_gamma_pivot(&mut self, pass: &ui::Pass<'_>) {
        self.hold_midtone_colour = !self.hold_midtone_colour;
        pass.cx.status(if self.hold_midtone_colour {
            "Gamma midtone lock on"
        } else {
            "Gamma midtone lock off"
        });
    }

    pub(in crate::editor) fn gamma_control(
        &self,
        pass: &ui::Pass<'_>,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut f64, &mut Balance),
    ) {
        let status = pass.cx.status_handle();
        let Some(mut edit) =
            pass.widgets
                .begin(response, &self.writer, &status, "Gamma & balance", None)
        else {
            return;
        };
        // Use the gesture's original pair, not the previous preview's rounded WB.
        let start = edit.initial();
        let pivot = start
            .input
            .negative_input()
            .filter(|negative| self.hold_midtone_colour && negative.calibration.validate().is_ok());
        match edit.try_update(|project| {
            let InputSettings::Film {
                interpretation:
                    FilmInterpretation::Negative {
                        characteristic,
                        material: Material::Colour { gamma_balance },
                        ..
                    },
                baseline,
                ..
            } = &mut project.input
            else {
                return Ok(());
            };
            write(&mut characteristic.gamma, gamma_balance);
            if let Some(from) = pivot {
                baseline.wb = gamma_pivot_wb(
                    (from.characteristic, from.gamma_balance()),
                    (*characteristic, *gamma_balance),
                    start.input.film_baseline().wb,
                )?;
            }
            Ok(())
        }) {
            Ok(()) => pass.widgets.finish(edit, response, &self.writer, &status),
            Err(error) => status.set(format!("Edit rejected: {error}")),
        }
    }
}
