use crate::canvas::Zoom;
use crate::editor::*;
#[cfg(test)]
use crate::photographic::parameters::ProcessingParameters;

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

pub(in crate::editor) fn menu_zoom(action: crate::platform::menu::Action) -> Option<Zoom> {
    use crate::platform::menu::Action;
    match action {
        Action::Fit => Some(Zoom::Fit),
        Action::ActualSize => Some(Zoom::ActualSize),
        Action::ZoomIn => Some(Zoom::StepIn),
        Action::ZoomOut => Some(Zoom::StepOut),
        _ => None,
    }
}

impl Editor {
    pub(in crate::editor) fn showing_lightbox(&self) -> bool {
        self.viewer_mode == Mode::Lightbox && !self.has_hosted_tool()
    }

    pub(in crate::editor) fn view_mode_available(&self) -> bool {
        !self.has_hosted_tool()
            && !self.interaction_blocked()
            && !self.document.accepted().project.sources.is_empty()
    }

    pub(in crate::editor) fn set_view_mode(&mut self, mode: Mode) {
        if self.viewer_mode == mode {
            return;
        }
        self.viewer_mode = mode;
        self.document.viewer.visit.canvas_frame = Default::default();
        if mode == Mode::Lightbox {
            self.document.lightbox.enter();
            self.document.view().clear();
        }
    }

    #[cfg(test)]
    pub(in crate::editor) fn source_parameters(
        &self,
        exposure: f64,
    ) -> Result<ProcessingParameters, Error> {
        let (input, preview) = self.document.view().handle().inspection_input()?;
        let mut viewing = self.document.view().viewing();
        viewing.exposure = exposure;
        viewing.parameters(&input, preview)
    }

    #[cfg(test)]
    pub(in crate::editor) fn source_parameters_for(
        &self,
        source: &Source,
        exposure: f64,
    ) -> Result<ProcessingParameters, Error> {
        let mut viewing = self.document.view().viewing();
        viewing.exposure = exposure;
        viewing.parameters(&self.input(), self.document.source_preview(source))
    }

    pub(in crate::editor) fn photo_toolbar(&mut self) -> photo_toolbar::PhotoToolbar<'_> {
        photo_toolbar::PhotoToolbar {
            visit: &mut self.document.viewer.visit,
            editing: &self.document.editing,
            auto_crop: &self.document.auto_crop,
            repair_selection: &self.document.repair_selection,
            measurements: &self.document.measurements,
            detector: &self.dust_search,
            renderer: self.display.renderer.as_ref(),
            input: &self.workspace_input,
        }
    }

    pub(super) fn show_viewer_bar(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) -> Option<Zoom> {
        let context = self.context(cx);
        let hosted = self.tool_presentation();
        let show_mode_switch = hosted.is_none();
        let fullscreen = self.fullscreen.is_some();
        // Below this width even the condensed toolbar crowds source and navigation controls.
        const STACK_BELOW: f32 = 380.;
        let stacked = !fullscreen && ui.available_width() < STACK_BELOW;
        let bar = if fullscreen {
            ui::ViewerBar::Overlay {
                warning: hosted.as_ref().and_then(|tool| tool.warning.as_deref()),
                guidance: hosted.as_ref().and_then(|tool| tool.guidance),
            }
        } else {
            ui::ViewerBar::Docked { stacked }
        };

        let (bar, toolbar) = bar.show(ui, |ui| {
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
                self.photo_toolbar().show(&mut toolbar, layout, &context)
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
                let button = fullscreen::Button {
                    active: fullscreen,
                    enabled: self.fullscreen_available(),
                };
                if self.showing_lightbox() {
                    let enabled = !self.interaction_blocked();
                    self.document.lightbox.size_controls(ui, enabled);
                    single_photo::Response {
                        toggle_fullscreen: button.show(ui),
                        ..Default::default()
                    }
                } else {
                    let project = self.document.project_snapshot();
                    let correction = self.document.correction.handle(self.correction_cache());
                    self.document
                        .viewer
                        .visit
                        .single_photo(&self.document.flat, &self.workspace_input)
                        .controls(
                            ui,
                            button,
                            hosted.as_ref(),
                            &project.input,
                            &correction,
                            &context,
                        )
                }
            });
            (view_controls, action)
        })?;

        if bar.toggle_fullscreen {
            self.toggle_fullscreen(ui.ctx());
        }
        if let Some(action) = bar.action {
            self.dispatch_tool(action, cx);
            ui.ctx().request_repaint();
        }
        if let Some(action) = toolbar {
            self.photo_toolbar().apply(action, &context);
            ui.ctx().request_repaint();
        }
        bar.zoom
    }

    fn view_mode_switch(&mut self, ui: &mut egui::Ui) {
        use ui::icons::Icon;

        let mut mode = self.viewer_mode;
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
}
