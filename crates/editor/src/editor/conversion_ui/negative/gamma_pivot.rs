use crate::{
    color::Balance,
    editor::{Editor, ui},
    processing::{FilmInterpretation, InputSettings, Material, gamma_pivot_wb},
};

#[cfg(test)]
mod tests;

impl Editor {
    pub(super) fn gamma_pivot_tool(&self) -> ui::SectionTool<'static> {
        let calibrated = self.calibration().is_some();
        let available = self.tool_start_available() && calibrated;
        let active = available && self.document.hold_midtone_colour;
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

    pub(in crate::editor) fn toggle_gamma_pivot(&mut self) {
        let pinned = &mut self.document.hold_midtone_colour;
        *pinned = !*pinned;
        self.status.set(if *pinned {
            "Gamma midtone lock on"
        } else {
            "Gamma midtone lock off"
        });
    }

    pub(in crate::editor) fn gamma_control(
        &mut self,
        response: ui::ControlResponse,
        write: impl FnOnce(&mut f64, &mut Balance),
    ) {
        let Some(mut edit) = self.begin_control(response, "Gamma & balance") else {
            return;
        };
        // Use the gesture's original pair, not the previous preview's rounded WB.
        let start = edit.initial();
        let pivot = start.input.negative_input().filter(|negative| {
            self.document.hold_midtone_colour && negative.calibration.validate().is_ok()
        });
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
            Ok(()) => self.commit_control(edit, response),
            Err(error) => self.status.set(format!("Edit rejected: {error}")),
        }
    }
}
