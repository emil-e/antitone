use super::{Context, SinglePhoto, Zoom};
use crate::editor::{
    InputSettings, correction, fullscreen,
    fullscreen::{EXIT_FULLSCREEN, TOGGLE_FULLSCREEN},
    roll_selection::{RANGE_CLICK, SELECT_ACTIVE, TOGGLE_CLICK},
    tool, ui,
    viewer_ui::Inspection,
};
use egui::{Key, KeyboardShortcut, Modifiers};

const TOGGLE_FIT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::Z);

#[derive(Default)]
pub(in crate::editor) struct Response {
    pub toggle_fullscreen: bool,
    pub zoom: Option<Zoom>,
    pub action: Option<tool::Action>,
}

impl SinglePhoto<'_> {
    pub(super) fn zoom_shortcut(&self, context: &egui::Context) -> Option<Zoom> {
        if !self.input.shortcuts_allowed(context) {
            return None;
        }

        let mut pressed = false;
        context.input_mut(|input| {
            input.events.retain(|event| {
                if let egui::Event::Key {
                    key,
                    pressed: true,
                    repeat,
                    modifiers,
                    ..
                } = event
                    && *key == TOGGLE_FIT.logical_key
                    && modifiers.matches_logically(TOGGLE_FIT.modifiers)
                {
                    pressed |= !repeat;
                    return false;
                }
                true
            });
        });
        pressed.then_some(Zoom::ToggleFit)
    }

    pub(in crate::editor) fn controls(
        &self,
        ui: &mut egui::Ui,
        button: fullscreen::Button,
        hosted: Option<&tool::Presentation>,
        input: &InputSettings,
        correction: &correction::Handle,
        cx: &Context<'_>,
    ) -> Response {
        use ui::icons::Icon;
        use ui::{TextAction, ToolBar};

        let fullscreen = button.active;
        let mut zoom_action = None;
        let fit_label = hosted.map_or("Fit", |tool| tool.fit_label);

        let mut cancel = false;
        let mut apply = false;
        let layout = self.frame.layout;
        let displayed = self.frame.image.displayed.is_some();
        let navigating = layout.is_some() && !cx.has_modal();

        let tool_group = hosted
            .filter(|_| fullscreen)
            .map(|tool| tool.controls(cx.has_modal()));

        let warning = hosted.and_then(|tool| tool.warning.as_deref());
        let view_pending = {
            let viewer = self.view;
            viewer.loading() || viewer.updating(displayed)
        };

        const SPINNER_SIZE: f32 = 16.;
        let trailing_width = tool_group.map_or(SPINNER_SIZE, |group| group.width_actions(ui));
        let zoom = layout.map_or("—".into(), |(layout, _)| {
            format!("{:.0}%", 100. * layout.scale * ui.ctx().pixels_per_point())
        });
        let zoom_button = TextAction::new(&zoom)
            .readout()
            .enabled(navigating)
            .toolbar(50.)
            .name("100%")
            .help("Zoom to 100% (one image pixel per display pixel).");
        let inspection = hosted.map_or(Inspection::Photograph, |tool| tool.inspection);
        let inspection_icons = match inspection {
            Inspection::Photograph if self.view.showing_source() => 2.,
            _ => 1.,
        };
        let icon_slot = ToolBar::VIEWER.height() + ToolBar::GAP;
        let readout_slot = zoom_button.width(ui) + ToolBar::GAP;
        let divider = 6.;
        let divider_slot = divider + ToolBar::GAP;
        let minimum_trailing_width =
            tool_group.map_or(SPINNER_SIZE, |group| group.minimum_width_actions(ui));
        // Fit, fullscreen and Help take three slots in addition to the inspection controls.
        let navigation_width = (3. + inspection_icons) * icon_slot + readout_slot + divider_slot;
        let compact = ui.available_width() < minimum_trailing_width + navigation_width;
        let show_zoom_steps =
            !compact && ui.available_width() >= trailing_width + navigation_width + 2. * icon_slot;
        if compact {
            // Reclaim the gaps, not the padding or hit targets, in the tight layout.
            ui.spacing_mut().item_spacing.x = ToolBar::GAP - 1.;
        }
        if ui::icons::button(
            ui,
            Icon::Fit,
            navigating,
            fit_label,
            &format!("{fit_label} to the viewer."),
        )
        .clicked()
        {
            zoom_action = Some(Zoom::Fit);
        }
        if !compact && zoom_button.show(ui).clicked() {
            zoom_action = Some(Zoom::ActualSize);
        }
        if show_zoom_steps {
            for (icon, name, step) in [
                (Icon::ZoomOut, "Zoom out", Zoom::StepOut),
                (Icon::ZoomIn, "Zoom in", Zoom::StepIn),
            ] {
                if ui::icons::button(ui, icon, navigating, name, name).clicked() {
                    zoom_action = Some(step);
                }
            }
        }
        let toggle_fullscreen = button.show(ui);
        if !compact {
            ui.add(egui::Separator::default().spacing(divider));
        }
        let controls_width = (ui.available_width() - trailing_width - icon_slot).max(0.);
        ui.allocate_ui(
            egui::vec2(controls_width, ToolBar::VIEWER.height()),
            |ui| match inspection {
                Inspection::Photograph => {
                    self.photograph_controls(ui, navigating, input, correction, cx)
                }
                Inspection::Source => self.source_controls(ui, navigating, input),
            },
        );
        if viewer_help(
            ui,
            hosted,
            fullscreen,
            compact.then_some(zoom.as_str()),
            navigating,
        ) {
            zoom_action = Some(Zoom::ActualSize);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if let Some(group) = tool_group {
                let actions = group.show_actions(ui, warning).inner;
                cancel = actions.dismiss.clicked();
                apply = actions.primary.is_some_and(|response| response.clicked());
            } else if view_pending {
                ui::spinner(ui, SPINNER_SIZE, "Preparing photo view");
            }
        });

        let action = if cancel {
            Some(tool::Action::Dismiss)
        } else if apply {
            Some(tool::Action::Primary)
        } else {
            None
        };
        Response {
            toggle_fullscreen,
            zoom: zoom_action,
            action,
        }
    }

    fn photograph_controls(
        &self,
        ui: &mut egui::Ui,
        navigating: bool,
        input: &InputSettings,
        correction: &correction::Handle,
        cx: &Context<'_>,
    ) {
        let inspecting = navigating && input.ready();
        let mut source = self.view.showing_source();
        let can_toggle = !source || self.flat.preview_bypassed() || {
            let correction = correction.display(input.flat_field(), &cx.executor());
            !correction.pending() && correction.error().is_none()
        };
        ui.add_enabled_ui(inspecting && can_toggle, |ui| {
            if ui::icons::toggle(
                ui,
                ui::icons::Icon::Source,
                &mut source,
                "View source",
                if can_toggle {
                    "Switch between the positive grade and developed source."
                } else {
                    "Bypass correction in the preview or replace the reference to view the positive."
                },
            )
            .clicked()
            {
                self.view.set_source(source);
            }
        });
        if source {
            self.source_controls(ui, navigating, input);
        }
    }

    fn source_controls(&self, ui: &mut egui::Ui, navigating: bool, input: &InputSettings) {
        let mut viewing = self.view.viewing();
        let inspection = ui::icons::button(
            ui,
            ui::icons::Icon::Inspection,
            navigating,
            "Source inspection",
            "Adjust source-preview white balance and brightness.",
        );
        ui::control_popover(&inspection, |ui| {
            ui.set_width(240.);
            ui.label(egui::RichText::new("Source inspection").strong());
            if input.is_negative() {
                use crate::raw::SourceWhiteBalance;
                ui::labelled_row(ui, "Viewing WB", None, |ui, _| {
                    ui.selectable_value(
                        &mut viewing.white_balance,
                        SourceWhiteBalance::AsShot,
                        "As shot",
                    );
                    ui.selectable_value(
                        &mut viewing.white_balance,
                        SourceWhiteBalance::Daylight,
                        "Daylight",
                    );
                });
            }
            ui::ParameterRow::exposure().show(ui, &mut viewing.exposure);
            self.view.set_viewing(viewing);
            ui.small("Canvas and source thumbnails · not saved");
        });
        let exposure = format!("Source {:+.2} EV", viewing.exposure);
        let readout =
            ui::instrument_readout(&exposure, egui::TextStyle::Small.resolve(ui.style()).size);
        let width = ui
            .painter()
            .layout_no_wrap(
                exposure,
                egui::TextStyle::Small.resolve(ui.style()),
                ui.visuals().text_color(),
            )
            .size()
            .x;
        if ui.available_width() >= width {
            ui.label(readout);
        }
    }
}

/// Returns a request for actual-size zoom when that action lives in the popover.
fn viewer_help(
    ui: &mut egui::Ui,
    hosted: Option<&tool::Presentation>,
    fullscreen: bool,
    compact_zoom: Option<&str>,
    navigating: bool,
) -> bool {
    let help = ui::icons::button(
        ui,
        ui::Icon::Help,
        true,
        "Viewer help",
        "Navigation and active-tool shortcuts.",
    );
    ui::control_popover(&help, |ui| {
        ui.set_width(290.);
        if let Some(tool) = hosted {
            ui.strong(tool.identity.title);
            ui.small(tool.help);
            if let Some((_, label)) = tool.actions.enter() {
                ui.small(format!("Enter: {label}"));
            }
            if !fullscreen {
                ui.small(format!("Escape: {}", tool.actions.dismiss_label()));
            }
            ui.separator();
        }

        ui.strong("Viewer navigation");
        let actual_size = compact_zoom.is_some_and(|zoom| {
            ui.horizontal(|ui| {
                ui.small(format!("Current zoom: {zoom}"));
                ui::TextAction::new("Zoom to 100%")
                    .enabled(navigating)
                    .show(ui)
                    .clicked()
            })
            .inner
        });
        ui.small(
            hosted
                .and_then(|tool| tool.navigation_help)
                .unwrap_or("Scroll pans · Cmd/Ctrl-scroll or pinch zooms"),
        );
        let zoom = ui.ctx().format_shortcut(&TOGGLE_FIT);
        let toggle = ui.ctx().format_shortcut(&TOGGLE_FULLSCREEN);
        if fullscreen {
            let exit = ui.ctx().format_shortcut(&EXIT_FULLSCREEN);
            ui.small(format!(
                "{zoom}: Fit / 100% · {toggle} or {exit}: return to the workspace"
            ));
        } else {
            ui.small(format!("{zoom}: Fit / 100% · {toggle}: Fullscreen"));
        }
        if hosted.is_none() {
            ui.small("Click image: Fit / 100% outside canvas tools");
            ui.small("Zoomed drag pans · Space-drag / middle-drag always pans");
        } else {
            ui.small("Space-drag / middle-drag pans");
        }
        if !fullscreen && hosted.is_none() {
            ui.separator();
            ui.strong("Filmstrip selection");
            let toggle = ui.ctx().format_modifiers(TOGGLE_CLICK);
            let range = ui.ctx().format_modifiers(RANGE_CLICK);
            let select_active = ui.ctx().format_shortcut(&SELECT_ACTIVE);
            ui.small(format!(
                "{toggle}-click toggles selection · {range}-click selects a range"
            ));
            ui.small(format!("{select_active}: select active photo only"));
        }

        if actual_size {
            ui.close();
        }
        actual_size
    })
    .unwrap_or(false)
}
