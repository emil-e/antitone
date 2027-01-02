//! Photographic controls. The caller owns the edit transaction and any picking tool.
use super::{
    ControlResponse, ParameterRow, SectionHeader, SectionLead, SectionTool, section_mixed,
    section_parameters, white_balance_section,
};
use crate::{
    grade::{ContrastSettings, DynamicRange, GradeSettings},
    photographic::stages::grading::CONTRAST_RANGE,
};
use egui::Ui;

pub(in crate::editor) struct GradeControls<'a> {
    pub prefix: &'a str,
    pub lead: SectionLead,
    pub settings: GradeSettings,
    pub editable: bool,
    pub picker: Option<SectionTool<'a>>,
}

type Edit<'a> = dyn FnMut(ControlResponse, &dyn Fn(&mut GradeSettings)) + 'a;

impl GradeControls<'_> {
    /// Returns whether the user invoked the supplied white balance picker.
    pub fn show(
        self,
        ui: &mut Ui,
        mut edit: impl FnMut(ControlResponse, &dyn Fn(&mut GradeSettings)),
    ) -> bool {
        ui.add_enabled_ui(self.editable, |ui| self.tone(ui, &mut edit));
        let mut wb = self.settings.wb;
        let (responses, pick) = white_balance_section(
            ui,
            &format!("{}-white-balance", self.prefix),
            &mut wb,
            super::ColorControl::WhiteBalance,
            self.editable,
            self.picker,
        );
        for response in responses {
            edit(response, &|grade| grade.wb = wb);
        }
        ui.add_enabled_ui(self.editable, |ui| {
            self.saturation(ui, &mut edit);
            self.dynamic_range(ui, &mut edit);
        });
        pick
    }

    fn tone(&self, ui: &mut Ui, edit: &mut Edit<'_>) {
        let exposure = self.settings.exposure;
        let contrast = self.settings.contrast;
        let defaults = GradeSettings::default();
        let changed = exposure != defaults.exposure || contrast != defaults.contrast;
        let summary = format!("{exposure:+.2} EV · Contrast {:.2}", contrast.amount);
        let (_, action) = section_mixed(
            ui,
            &format!("{}-contrast", self.prefix),
            "Tone",
            SectionHeader {
                summary: &summary,
                changed,
                reset: Some(changed),
                tool: None,
                default_open: Some(true),
            },
            self.lead,
            |body| {
                body.parameters(|ui| {
                    self.row(ui, edit, ParameterRow::exposure(), |g| &mut g.exposure);
                    self.row(
                        ui,
                        edit,
                        ParameterRow::new("contrast", "Contrast", CONTRAST_RANGE)
                            .default_value(defaults.contrast.amount)
                            .help("Adjust contrast around Pivot; 1 leaves contrast unchanged."),
                        |g| &mut g.contrast.amount,
                    );
                    self.row(
                        ui,
                        edit,
                        ParameterRow::new("pivot", "Pivot", 0.01..=1.0)
                            .default_value(defaults.contrast.pivot)
                            .step(0.001)
                            .decimals(3)
                            .logarithmic(true)
                            .help("Set the brightness that contrast pivots around."),
                        |g| &mut g.contrast.pivot,
                    );
                    self.row(
                        ui,
                        edit,
                        ParameterRow::new("tone-toe", "Toe", ContrastSettings::BEND_RANGE)
                            .default_value(defaults.contrast.toe)
                            .step(0.001)
                            .decimals(3)
                            .help(
                                "Brighten (+) or darken (−) shadows below 18% grey after Contrast.",
                            ),
                        |g| &mut g.contrast.toe,
                    );
                    self.row(
                        ui,
                        edit,
                        ParameterRow::new(
                            "tone-shoulder",
                            "Shoulder",
                            ContrastSettings::BEND_RANGE,
                        )
                        .default_value(defaults.contrast.shoulder)
                        .step(0.001)
                        .decimals(3)
                        .help(
                            "Brighten (+) or darken (−) highlights above 18% grey after Contrast.",
                        ),
                        |g| &mut g.contrast.shoulder,
                    );
                    self.row(
                        ui,
                        edit,
                        ParameterRow::new("preserve", "Preserve", 0.0..=1.0)
                            .default_value(defaults.contrast.preserve_colour)
                            .help("Reduce colour shifts from Contrast, Toe and Shoulder."),
                        |g| &mut g.contrast.preserve_colour,
                    );
                });
            },
        );
        if action.reset {
            edit(
                ControlResponse::action(ui.make_persistent_id("reset-tone"), true),
                &|g| {
                    g.exposure = defaults.exposure;
                    g.contrast = defaults.contrast;
                },
            );
        }
    }

    fn dynamic_range(&self, ui: &mut Ui, edit: &mut Edit<'_>) {
        let range = self.settings.dynamic_range;
        let defaults = DynamicRange::default();
        let changed = range != defaults;
        let (_, action) = section_parameters(
            ui,
            &format!("{}-dynamic-range", self.prefix),
            "Dynamic Range",
            SectionHeader {
                summary: &format!("S {:+.2} · H {:+.2}", range.shadows, range.highlights),
                changed,
                reset: Some(changed),
                tool: None,
                default_open: Some(true),
            },
            |ui| {
                self.row(
                    ui,
                    edit,
                    ParameterRow::new(
                        "dynamic-range-shadows",
                        "Shadows",
                        DynamicRange::STRENGTH_RANGE,
                    )
                    .default_value(defaults.shadows)
                    .step(0.001)
                    .decimals(3)
                    .help("Positive values lift dark areas while retaining local contrast."),
                    |g| &mut g.dynamic_range.shadows,
                );
                self.row(
                    ui,
                    edit,
                    ParameterRow::new(
                        "dynamic-range-highlights",
                        "Highlights",
                        DynamicRange::STRENGTH_RANGE,
                    )
                    .default_value(defaults.highlights)
                    .step(0.001)
                    .decimals(3)
                    .help("Negative values darken bright areas while retaining local contrast."),
                    |g| &mut g.dynamic_range.highlights,
                );
            },
        );
        if action.reset {
            edit(
                ControlResponse::action(ui.make_persistent_id("reset-dynamic-range"), true),
                &|g| g.dynamic_range = defaults,
            );
        }
    }

    fn saturation(&self, ui: &mut Ui, edit: &mut Edit<'_>) {
        let saturation = self.settings.saturation;
        let defaults = GradeSettings::default().saturation;
        let changed = saturation != defaults;
        let (_, action) = section_parameters(
            ui,
            &format!("{}-saturation", self.prefix),
            "Saturation",
            SectionHeader {
                summary: &format!(
                    "{:.2} · Vibrance {:+.2}",
                    saturation.amount, saturation.vibrance
                ),
                changed,
                reset: Some(changed),
                tool: None,
                default_open: Some(true),
            },
            |ui| {
                self.row(
                    ui,
                    edit,
                    ParameterRow::new("saturation", "Saturation", 0.0..=2.0)
                        .default_value(defaults.amount)
                        .help(
                            "0 makes the image grey; 1 leaves overall colour strength unchanged.",
                        ),
                    |g| &mut g.saturation.amount,
                );
                self.row(
                    ui,
                    edit,
                    ParameterRow::new("vibrance", "Vibrance", -1.0..=1.0)
                        .default_value(defaults.vibrance)
                        .help("Boost or mute weaker colours more than already-strong colours."),
                    |g| &mut g.saturation.vibrance,
                );
            },
        );
        if action.reset {
            edit(
                ControlResponse::action(ui.make_persistent_id("reset-saturation"), true),
                &|g| g.saturation = defaults,
            );
        }
    }

    fn row(
        &self,
        ui: &mut Ui,
        edit: &mut Edit<'_>,
        row: ParameterRow<'_>,
        field: fn(&mut GradeSettings) -> &mut f64,
    ) {
        let mut settings = self.settings;
        let value = field(&mut settings);
        let response = row.show(ui, value).edit;
        edit(response, &|grade| *field(grade) = *value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::accesskit::Role;
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    fn controls(settings: GradeSettings) -> Harness<'static, GradeSettings> {
        let mut harness = Harness::builder()
            .with_size(egui::vec2(270., 650.))
            .build_ui_state(
                |ui, grade: &mut GradeSettings| {
                    GradeControls {
                        prefix: "photo",
                        lead: SectionLead::First,
                        settings: *grade,
                        editable: true,
                        picker: None,
                    }
                    .show(ui, |response, apply| {
                        if response.changed {
                            apply(grade);
                        }
                    });
                },
                settings,
            );
        harness.run();
        harness
    }

    #[test]
    fn bends_and_dynamic_range_accept_one_thousandth_steps() {
        let mut harness = controls(GradeSettings::default());
        for name in ["Toe", "Shoulder", "Shadows", "Highlights"] {
            for role in [Role::Slider, Role::SpinButton] {
                let row = harness.get_by_role_and_label(role, name);
                assert_eq!(row.accesskit_node().numeric_value_step(), Some(0.001));
            }
            harness
                .get_by_role_and_label(Role::SpinButton, name)
                .click();
            harness.step();
            harness.key_press(egui::Key::ArrowUp);
            harness.step();
            harness.key_press(egui::Key::Enter);
            harness.step();
        }
        let grade = harness.state();
        assert_eq!(grade.contrast.toe, 0.001);
        assert_eq!(grade.contrast.shoulder, 0.001);
        assert_eq!(grade.dynamic_range.shadows, 0.001);
        assert_eq!(grade.dynamic_range.highlights, 0.001);
    }

    #[test]
    fn either_bend_alone_activates_tone_reset_independently_of_dynamic_range() {
        let baseline = GradeSettings {
            dynamic_range: DynamicRange {
                shadows: -0.25,
                highlights: 0.3,
            },
            ..Default::default()
        };
        for (toe, shoulder) in [(0.12375, 0.), (0., -0.09625)] {
            let settings = GradeSettings {
                contrast: ContrastSettings {
                    toe,
                    shoulder,
                    ..Default::default()
                },
                ..baseline
            };
            let mut harness = controls(settings);
            assert_eq!(*harness.state(), settings);
            let reset = harness.get_by_role_and_label(Role::Button, "Reset Tone");
            assert!(!reset.accesskit_node().is_disabled());
            reset.click();
            harness.step();
            assert_eq!(*harness.state(), baseline);
            harness.step();
            let reset = harness.get_by_role_and_label(Role::Button, "Reset Tone");
            assert!(reset.accesskit_node().is_disabled());
        }
    }
}
