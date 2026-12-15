//! Photographic controls. The caller owns the edit transaction and any picking tool.
use super::{
    ControlResponse, ParameterRow, SectionHeader, SectionLead, SectionTool, section_mixed,
    section_parameters, white_balance_section,
};
use crate::{
    grade::GradeSettings,
    photographic::stages::grading::{CONTRAST_RANGE, MAX_TONAL_EV},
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
        ui.add_enabled_ui(self.editable, |ui| self.exposure(ui, &mut edit));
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
            self.tone(ui, &mut edit);
            self.saturation(ui, &mut edit);
        });
        pick
    }

    fn exposure(&self, ui: &mut Ui, edit: &mut Edit<'_>) {
        let exposure = self.settings.exposure;
        let changed = exposure != super::DEFAULT_EXPOSURE;
        let (_, action) = section_mixed(
            ui,
            &format!("{}-exposure", self.prefix),
            "Exposure",
            SectionHeader {
                summary: &format!("{exposure:+.2} EV"),
                changed,
                reset: Some(changed),
                tool: None,
                default_open: Some(true),
            },
            self.lead,
            |body| {
                body.parameters(|ui| {
                    self.row(ui, edit, ParameterRow::exposure(), |g| &mut g.exposure)
                })
            },
        );
        if action.reset {
            edit(
                ControlResponse::action(ui.make_persistent_id("reset-exposure"), true),
                &|g| g.exposure = super::DEFAULT_EXPOSURE,
            );
        }
    }

    fn tone(&self, ui: &mut Ui, edit: &mut Edit<'_>) {
        let tone = self.settings.tone;
        let defaults = GradeSettings::default().tone;
        let changed = tone != defaults;
        let summary = if tone.shadows != defaults.shadows || tone.highlights != defaults.highlights
        {
            format!(
                "{:.2} · S {:+.2} · H {:+.2}",
                tone.contrast, tone.shadows, tone.highlights
            )
        } else {
            format!(
                "{:.2} · Pivot {:.3} · Preserve {:.2}",
                tone.contrast, tone.pivot, tone.preserve_colour
            )
        };
        let (_, action) = section_parameters(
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
            |ui| {
                self.row(
                    ui,
                    edit,
                    ParameterRow::new("contrast", "Contrast", CONTRAST_RANGE)
                        .default_value(defaults.contrast)
                        .help("Adjust contrast around Pivot; 1 leaves contrast unchanged."),
                    |g| &mut g.tone.contrast,
                );
                self.row(
                    ui,
                    edit,
                    ParameterRow::new("pivot", "Pivot", 0.01..=1.0)
                        .default_value(defaults.pivot)
                        .step(0.001)
                        .decimals(3)
                        .logarithmic(true)
                        .help("Set the brightness that contrast pivots around."),
                    |g| &mut g.tone.pivot,
                );
                self.row(
                    ui,
                    edit,
                    ParameterRow::new("shadows", "Shadows", -MAX_TONAL_EV..=MAX_TONAL_EV)
                        .default_value(defaults.shadows)
                        .unit("EV")
                        .help("Adjust tones below middle grey, with more effect toward black."),
                    |g| &mut g.tone.shadows,
                );
                self.row(
                    ui,
                    edit,
                    ParameterRow::new("highlights", "Highlights", -MAX_TONAL_EV..=MAX_TONAL_EV)
                        .default_value(defaults.highlights)
                        .unit("EV")
                        .help("Adjust tones above middle grey, with more effect toward white."),
                    |g| &mut g.tone.highlights,
                );
                self.row(
                    ui,
                    edit,
                    ParameterRow::new("preserve", "Preserve", 0.0..=1.0)
                        .default_value(defaults.preserve_colour)
                        .help(
                            "Restore pre-Tone hue and chroma while keeping the adjusted lightness.",
                        ),
                    |g| &mut g.tone.preserve_colour,
                );
            },
        );
        if action.reset {
            edit(
                ControlResponse::action(ui.make_persistent_id("reset-tone"), true),
                &|g| g.tone = defaults,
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
