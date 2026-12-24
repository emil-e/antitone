//! Workspace admission, shortcuts and drawer placement for the shared tool host.
use crate::editor::{
    Editor, UiContext,
    tool::{Action, Presentation, RollPreview},
    ui, viewer_ui,
    white_balance::WhiteBalance,
};

impl Editor {
    pub(in crate::editor) fn tool_start_available(&self) -> bool {
        !self.workspace_input.is_blocked()
    }

    pub(in crate::editor) fn prepare_tool(&mut self) -> bool {
        if !self.tool_start_available() {
            return false;
        }
        self.enter_tool_view();
        self.document.tools.end();
        true
    }

    pub(in crate::editor) fn white_balance(&self) -> WhiteBalance {
        WhiteBalance {
            picker: self.document.visit.picker.clone(),
            viewer: self.document.view().handle(),
            source: self.source_capture(),
            writer: self.document.editing.writer(),
            gpu: self.gpu.clone(),
            #[cfg(test)]
            gate: self.document.visit.measurement_gate.clone(),
        }
    }

    pub(in crate::editor) fn enter_tool_view(&mut self) {
        self.document.visit.interaction_action = None;
        self.set_view_mode(viewer_ui::Mode::Photo);
        self.canvas_frame = Default::default();
    }

    pub(in crate::editor) fn tool_presentation(&self) -> Option<Presentation> {
        self.document.tools.handle().presentation()
    }

    pub(in crate::editor) fn roll_preview(&self) -> RollPreview {
        self.document.tools.handle().roll_preview()
    }

    pub(in crate::editor) fn has_hosted_tool(&self) -> bool {
        self.document.tools.occupied()
    }

    pub(in crate::editor) fn end_tool(&mut self) {
        if self.has_hosted_tool() {
            self.document.tools.end();
            self.canvas_frame = Default::default();
        }
    }

    pub(in crate::editor) fn tool_shortcuts(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
    ) {
        self.document.tools.handle().shortcuts(ui);
        let Some(tool) = self.tool_presentation() else {
            return;
        };
        let actions = tool.actions;
        let action = ui.input_mut(|input| {
            if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
                Some(Action::Dismiss)
            } else {
                let (action, _) = actions.enter()?;
                input
                    .consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    .then_some(action)
            }
        });
        if let Some(action) = action {
            self.dispatch_tool(action, cx);
            ui.ctx().request_repaint();
        }
    }

    pub(in crate::editor) fn dispatch_tool(&mut self, action: Action, cx: &UiContext<'_, Self>) {
        if self
            .document
            .tools
            .handle()
            .action(action, &self.context(cx))
        {
            self.canvas_frame = Default::default();
        }
    }

    #[cfg(test)]
    pub(in crate::editor) fn hosted_action(&mut self, action: Action) {
        self.dispatch_tool(action, &UiContext::render_only());
    }

    pub(in crate::editor) fn take_drawer_reveal(&mut self) -> bool {
        self.document.tools.take_reveal()
    }

    pub(in crate::editor) fn hosted_drawer_header(&self, ui: &mut egui::Ui) -> Option<Action> {
        let tool = self.tool_presentation()?;
        let actions = ui
            .push_id(("hosted-drawer-header", tool.identity.title), |ui| {
                tool.controls(self.interaction_blocked())
                    .drawer_actions(ui, tool.warning.as_deref())
            })
            .inner;
        if actions.dismiss.clicked() {
            Some(Action::Dismiss)
        } else if actions.primary.is_some_and(|response| response.clicked()) {
            Some(Action::Primary)
        } else {
            None
        }
    }

    pub(in crate::editor) fn hosted_drawer(
        &self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        enabled: bool,
        panel_painter: &egui::Painter,
    ) {
        if let Some(presentation) = self.tool_presentation() {
            ui::drawer_body(ui, panel_painter, |drawer| {
                if !enabled {
                    drawer.disable();
                }
                drawer.push_id(("hosted-drawer", presentation.identity.title), |ui| {
                    let mut body = ui::DrawerBody::new(ui);
                    if let Some(step) = presentation.guidance {
                        body.guidance(step);
                    }
                    self.document
                        .tools
                        .handle()
                        .drawer(&mut body, &self.context(cx));
                });
            });
        }
    }
}
