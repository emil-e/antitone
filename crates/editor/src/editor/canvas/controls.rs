use crate::editor::{
    canvas::Zoom,
    fullscreen::{EXIT_FULLSCREEN, TOGGLE_FULLSCREEN},
    roll_selection::{RANGE_CLICK, SELECT_ACTIVE, TOGGLE_CLICK},
    *,
};
use crate::photographic::parameters::ProcessingParameters;
use egui::{Key, KeyboardShortcut, Modifiers};

const TOGGLE_FIT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::Z);

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::editor) enum Mode {
    #[default]
    Photo,
    Lightbox,
}

#[derive(Clone, Copy, Default)]
pub(in crate::editor) enum Inspection {
    #[default]
    Photograph,
    Source,
}

#[derive(Default)]
struct PhotoBar {
    zoom: Option<Zoom>,
    fit: bool,
    action: Option<tool::Action>,
}

pub(in crate::editor) fn menu_zoom(action: crate::platform::menu::Action) -> Option<Zoom> {
    use crate::platform::menu::Action;
    match action {
        Action::ActualSize => Some(Zoom::ActualSize),
        Action::ZoomIn => Some(Zoom::StepIn),
        Action::ZoomOut => Some(Zoom::StepOut),
        _ => None,
    }
}

impl Editor {
    pub(in crate::editor) fn photo_zoom_shortcut(&self, ui: &egui::Ui) -> Option<Zoom> {
        let context = ui.ctx();
        if !self.workspace_input.shortcuts_allowed(context) {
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

    pub(in crate::editor) fn showing_lightbox(&self) -> bool {
        self.document.viewer_mode == Mode::Lightbox
    }

    pub(in crate::editor) fn view_mode_available(&self) -> bool {
        !self.has_hosted_tool()
            && !self.picking()
            && !self.interaction_blocked()
            && !self.document.state.project.sources.is_empty()
    }

    pub(in crate::editor) fn set_view_mode(&mut self, mode: Mode) {
        if self.document.viewer_mode == mode {
            return;
        }
        self.document.viewer_mode = mode;
        self.canvas_frame = Default::default();
        if mode == Mode::Lightbox {
            self.document.lightbox.enter();
            self.document.visit.working_view.clear();
            self.observe_original(None);
        }
    }

    pub(in crate::editor) fn source_parameters(
        &self,
        exposure: f64,
    ) -> Result<ProcessingParameters, Error> {
        if let Some(ready) = &self.active_canvas().ready {
            return self.source_preview_parameters(
                ready
                    .developed
                    .metadata()
                    .source_preview(ready.developed.white_balance()),
                exposure,
            );
        }
        let source = self
            .document
            .visit
            .current_source
            .and_then(|id| self.document.state.project.source(id).ok())
            .or_else(|| self.document.state.project.sources.first());
        match source {
            Some(source) => self.source_parameters_for(source, exposure),
            None => self.source_preview_parameters(Default::default(), exposure),
        }
    }

    pub(in crate::editor) fn source_parameters_for(
        &self,
        source: &Source,
        exposure: f64,
    ) -> Result<ProcessingParameters, Error> {
        self.source_preview_parameters(self.document.source_preview(source), exposure)
    }

    pub(in crate::editor) fn source_preview_parameters(
        &self,
        preview: crate::raw::SourcePreview,
        exposure: f64,
    ) -> Result<ProcessingParameters, Error> {
        let transform = if self.input().is_negative() {
            preview.transform(self.source_white_balance)
        } else {
            glam::DMat3::IDENTITY
        };
        ProcessingParameters::source_preview(exposure, transform)
    }

    pub(in crate::editor) fn source_tool_warning(&self, id: SourceId) -> Option<String> {
        if self.document.visit.current_source == Some(id) && self.cropping() {
            return self.current_tool()?.presentation().warning;
        }
        None
    }

    pub(super) fn show_viewer_bar(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) -> Option<Zoom> {
        let hosted = self.current_tool().map(|tool| tool.presentation());
        let show_mode_switch = hosted.is_none() && !self.picking();
        let fullscreen = self.fullscreen.is_some();
        // Below this width even the condensed toolbar crowds source and navigation controls.
        const STACK_BELOW: f32 = 380.;
        let stacked = !fullscreen && ui.available_width() < STACK_BELOW;
        let bar = if fullscreen {
            ui::ViewerBar::Overlay {
                warning: hosted.as_ref().and_then(|tool| tool.warning.as_deref()),
            }
        } else {
            ui::ViewerBar::Docked { stacked }
        };

        let ((toggle_fullscreen, bar), toolbar) = bar.show(ui, |ui| {
            if fullscreen && let Some(view) = self.activities.view() {
                view.compact(ui);
            }
            let layout = (!fullscreen).then(|| {
                // Protect navigation on narrow viewers; collapse only the orientation group.
                let full = photo_toolbar::Layout::Full;
                const NAVIGATION_RESERVE: f32 = 270.;
                if ui.available_width() >= full.width() + NAVIGATION_RESERVE {
                    full
                } else {
                    photo_toolbar::Layout::Compact
                }
            });
            let (navigation, tools) =
                bar.control_rows(ui, layout.map(photo_toolbar::Layout::width));
            let action = tools.zip(layout).and_then(|(rect, layout)| {
                let mut toolbar = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt("photo-toolbar")
                        .max_rect(rect),
                );
                self.photo_toolbar(&mut toolbar, layout)
            });
            let mut navigation = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("viewer-navigation")
                    .max_rect(navigation),
            );
            let view_controls = ui::ToolBar::VIEWER.show(&mut navigation, |ui| {
                if show_mode_switch {
                    self.view_mode_switch(ui);
                }
                match self.document.viewer_mode {
                    Mode::Lightbox => (self.lightbox_bar(ui, fullscreen), PhotoBar::default()),
                    Mode::Photo => self.photo_bar(ui, fullscreen, hosted.as_ref()),
                }
            });
            (view_controls, action)
        })?;

        if bar.fit {
            self.with_tool_viewport(Viewport::fit);
        }
        if toggle_fullscreen {
            self.toggle_fullscreen(ui.ctx());
        }
        if let Some(action) = bar.action {
            self.dispatch_tool(action, cx);
            ui.ctx().request_repaint();
        }
        if let Some(action) = toolbar {
            self.apply_photo_action(action, cx);
            ui.ctx().request_repaint();
        }
        bar.zoom
    }

    fn view_mode_switch(&mut self, ui: &mut egui::Ui) {
        use ui::icons::Icon;

        let mut mode = self.document.viewer_mode;
        ui.add_enabled_ui(self.view_mode_available(), |ui| {
            ui::Segments {
                choices: &[
                    (Mode::Photo, Icon::FilmFrame, "Single photo"),
                    (Mode::Lightbox, Icon::Lightbox, "Lightbox"),
                ],
                height: ui::ToolBar::VIEWER.height(),
                layout: ui::SegmentLayout::Compact,
            }
            .show(ui, &mut mode);
        });
        self.set_view_mode(mode);
    }

    fn photo_bar(
        &mut self,
        ui: &mut egui::Ui,
        fullscreen: bool,
        hosted: Option<&tool::Presentation>,
    ) -> (bool, PhotoBar) {
        use ui::icons::Icon;
        use ui::{TextAction, ToolBar};

        let mut zoom_action = None;
        let mut fit = false;
        let fit_label = hosted.map_or("Fit", |tool| tool.fit_label);
        let primary_label = hosted
            .and_then(|tool| tool.actions.primary())
            .map(|primary| primary.label.as_ref());

        let mut cancel = false;
        let mut apply = false;
        let navigating = self.canvas_frame.layout.is_some() && !self.interaction_blocked();

        let tool_group = hosted
            .filter(|_| fullscreen)
            .map(|tool| tool.controls(self.interaction_blocked()));

        let warning = hosted.and_then(|tool| tool.warning.as_deref());
        let visit = &self.document.visit;
        let working = &visit.working_view;
        let view_pending = visit.source.pending()
            || (self.canvas_frame.displayed.is_none() && visit.canvas.proxy_task.is_some())
            || (working.error.is_none() && (working.updating || visit.canvas.preview.pending()));

        const SPINNER_SIZE: f32 = 16.;
        let trailing_width = if let Some((group, tool)) = tool_group.zip(hosted) {
            group.width_actions(ui, primary_label, tool.actions.dismiss_label())
        } else {
            SPINNER_SIZE
        };
        let layout = self.canvas_frame.layout.map(|(layout, _)| layout);
        let zoom = layout.map_or("—".into(), |layout| {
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
            Inspection::Photograph if self.canvas_inspection() => 2.,
            _ => 1.,
        };
        let icon_slot = ToolBar::VIEWER.height() + ToolBar::GAP;
        let readout_slot = zoom_button.width(ui) + ToolBar::GAP;
        let divider = 6.;
        let divider_slot = divider + ToolBar::GAP;
        let minimum_trailing_width =
            tool_group
                .zip(hosted)
                .map_or(SPINNER_SIZE, |(group, tool)| {
                    group.minimum_width_actions(ui, primary_label, tool.actions.dismiss_label())
                });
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
            fit = true;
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
        let toggle_fullscreen = self.fullscreen_button(ui, fullscreen);
        if !compact {
            ui.add(egui::Separator::default().spacing(divider));
        }
        let controls_width = (ui.available_width() - trailing_width - icon_slot).max(0.);
        ui.allocate_ui(
            egui::vec2(controls_width, ToolBar::VIEWER.height()),
            |ui| match inspection {
                Inspection::Photograph => self.photograph_controls(ui, navigating),
                Inspection::Source => self.source_controls(ui, navigating),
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
            if let Some((group, tool)) = tool_group.zip(hosted) {
                let actions = group
                    .show_actions(ui, primary_label, tool.actions.dismiss_label(), warning)
                    .inner;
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
        (
            toggle_fullscreen,
            PhotoBar {
                zoom: zoom_action,
                fit,
                action,
            },
        )
    }

    pub(in crate::editor) fn fullscreen_button(&self, ui: &mut egui::Ui, fullscreen: bool) -> bool {
        use ui::icons::Icon;
        let toggle = ui.ctx().format_shortcut(&TOGGLE_FULLSCREEN);
        let (icon, name, help) = if fullscreen {
            let exit = ui.ctx().format_shortcut(&EXIT_FULLSCREEN);
            (
                Icon::ExitFullscreen,
                "Exit fullscreen",
                format!("Exit fullscreen ({toggle} or {exit})."),
            )
        } else {
            (
                Icon::Fullscreen,
                "Fullscreen viewing",
                format!("Enlarge the current viewer ({toggle})."),
            )
        };
        ui::icons::button(ui, icon, self.fullscreen_available(), name, &help).clicked()
    }

    fn photograph_controls(&mut self, ui: &mut egui::Ui, navigating: bool) {
        let inspecting = navigating && self.input().ready();
        let correction = self.correction();
        let correction_ready = self.preview_bypasses_flat_field()
            || (!correction.pending() && correction.error().is_none());
        let can_toggle = correction_ready || !self.document.source;
        ui.add_enabled_ui(inspecting && can_toggle, |ui| {
            ui::icons::toggle(
                ui,
                ui::icons::Icon::Source,
                &mut self.document.source,
                "View source",
                if can_toggle {
                    "Switch between the positive grade and developed source."
                } else {
                    "Bypass correction in the preview or replace the reference to view the positive."
                },
            );
        });
        if self.canvas_inspection() {
            self.source_controls(ui, navigating);
        }
    }

    fn source_controls(&mut self, ui: &mut egui::Ui, navigating: bool) {
        let inspection_id = ui.make_persistent_id("source-inspection-popup");
        let exposure = format!("Source {:+.2} EV", self.source_exposure);
        let inspection = ui::icons::button(
            ui,
            ui::icons::Icon::Inspection,
            navigating,
            "Source inspection",
            "Adjust source-preview white balance and brightness.",
        );
        egui::Popup::from_toggle_button_response(&inspection)
            .id(inspection_id)
            .layout(egui::Layout::top_down(egui::Align::Min))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(240.);
                ui.label(egui::RichText::new("Source inspection").strong());
                ui.add_enabled_ui(navigating, |ui| {
                    if self.input().is_negative() {
                        use crate::raw::SourceWhiteBalance;
                        ui::labelled_row(ui, "Viewing WB", None, |ui, _| {
                            ui.selectable_value(
                                &mut self.source_white_balance,
                                SourceWhiteBalance::AsShot,
                                "As shot",
                            );
                            ui.selectable_value(
                                &mut self.source_white_balance,
                                SourceWhiteBalance::Daylight,
                                "Daylight",
                            );
                        });
                    }
                    ui::ParameterRow::exposure().show(ui, &mut self.source_exposure);
                });
                ui.small("Canvas and source thumbnails · not saved");
            });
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

    pub(in crate::editor) fn canvas_input_allowed(
        &self,
        ui: &egui::Ui,
        canvas: egui::Rect,
    ) -> bool {
        if self.workspace_input.is_blocked() || egui::Popup::is_any_open(ui.ctx()) {
            return false;
        }
        let positions = ui.ctx().input(|input| {
            [
                input.pointer.hover_pos(),
                input.pointer.press_origin(),
                input.multi_touch().map(|touch| touch.center_pos),
            ]
        });
        positions.into_iter().flatten().all(|position| {
            !(canvas.contains(position)
                && ui
                    .ctx()
                    .layer_id_at(position)
                    .is_some_and(|layer| layer != ui.layer_id()))
        })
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
    egui::Popup::from_toggle_button_response(&help)
        .layout(egui::Layout::top_down(egui::Align::Min))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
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
        .is_some_and(|popup| popup.inner)
}
