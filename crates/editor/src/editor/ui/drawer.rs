//! The scrolling part of a hosted tool. The fixed header owns confirmation and warnings.

use super::{
    INSPECTOR_ROW_HEIGHT, InspectorAction, SectionTool, icons, inspector::CONTROL_GROUP_GAP,
};
use egui::{Response, Ui};

pub(super) fn tool_guidance(ui: &mut Ui, text: &str) {
    let ink = ui
        .visuals()
        .text_color()
        .lerp_to_gamma(ui.visuals().strong_text_color(), 0.55);
    ui.add(egui::Label::new(egui::RichText::new(text).color(ink)).wrap());
}

pub(in crate::editor) struct DrawerBody<'a> {
    ui: &'a mut Ui,
}

impl<'a> DrawerBody<'a> {
    pub(in crate::editor) fn new(ui: &'a mut Ui) -> Self {
        Self { ui }
    }

    pub fn ctx(&self) -> &egui::Context {
        self.ui.ctx()
    }

    pub fn guidance(&mut self, text: &str) {
        tool_guidance(self.ui, text);
    }

    pub fn status(&mut self, text: &str) -> Response {
        let visuals = self.ui.visuals();
        let ink = visuals
            .text_color()
            .lerp_to_gamma(visuals.strong_text_color(), 0.2);
        self.ui
            .add(egui::Label::new(egui::RichText::new(text).color(ink)).truncate())
    }

    pub fn progress(&mut self, text: &str) {
        icons::row_at(self.ui, INSPECTOR_ROW_HEIGHT, |ui| {
            ui.add(egui::Spinner::new().size(16.));
            tool_guidance(ui, text);
        });
    }

    pub fn action(&mut self, action: InspectorAction<'_>) -> Response {
        action.show(self.ui)
    }

    /// The leading content and trailing tool share a row, not a click target.
    pub fn with_tool<R>(
        &mut self,
        tool: SectionTool<'_>,
        leading: impl FnOnce(&mut DrawerBody<'_>) -> R,
    ) -> (R, Response) {
        self.row(leading, |ui| tool.show(ui, INSPECTOR_ROW_HEIGHT))
    }

    pub fn status_action(&mut self, text: &str, action: InspectorAction<'_>) -> Response {
        self.row(|row| row.status(text), |ui| action.show(ui)).1
    }

    fn row<R>(
        &mut self,
        leading: impl FnOnce(&mut DrawerBody<'_>) -> R,
        trailing: impl FnOnce(&mut Ui) -> Response,
    ) -> (R, Response) {
        icons::row_at(self.ui, INSPECTOR_ROW_HEIGHT, |ui| {
            let leading = leading(&mut DrawerBody::new(ui));
            let trailing = ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), trailing)
                .inner;
            (leading, trailing)
        })
        .inner
    }

    /// Related controls share the inspector grid. Separate groups get an extra gap.
    pub fn controls<R>(&mut self, draw: impl FnOnce(&mut Ui) -> R) -> R {
        if self.ui.min_rect().height() > 0. {
            self.ui.add_space(CONTROL_GROUP_GAP);
        }
        draw(self.ui)
    }
}
