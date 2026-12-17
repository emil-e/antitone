use super::*;
use crate::viewport::CanvasLayout;
use std::any::{Any, TypeId};

#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(super) enum Placement {
    Document,
    Photo,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Primary,
    Dismiss,
}

#[derive(Clone)]
pub(super) struct Primary {
    pub label: std::borrow::Cow<'static, str>,
    pub enabled: bool,
}

impl From<&'static str> for Primary {
    fn from(label: &'static str) -> Self {
        Self {
            label: label.into(),
            enabled: true,
        }
    }
}

#[derive(Clone)]
pub(super) enum Actions {
    Confirm(Primary),
    Cancel,
    Done,
}

impl Actions {
    pub(super) fn primary(&self) -> Option<&Primary> {
        match self {
            Self::Confirm(primary) => Some(primary),
            Self::Cancel | Self::Done => None,
        }
    }

    pub(super) fn dismiss_label(&self) -> &'static str {
        match self {
            Self::Confirm(_) | Self::Cancel => "Cancel",
            Self::Done => "Done",
        }
    }

    pub(super) fn enter(&self) -> Option<(Action, &str)> {
        match self {
            Self::Confirm(primary) if primary.enabled => {
                Some((Action::Primary, primary.label.as_ref()))
            }
            Self::Done => Some((Action::Dismiss, self.dismiss_label())),
            Self::Confirm(_) | Self::Cancel => None,
        }
    }
}

#[derive(Clone)]
pub(super) struct Presentation {
    pub identity: ui::ToolIdentity<'static>,
    pub actions: Actions,
    pub warning: Option<String>,
    pub guidance: Option<&'static str>,
    pub help: &'static str,
    pub navigation_help: Option<&'static str>,
    pub fit_label: &'static str,
    pub inspection: viewer_ui::Inspection,
}

impl Presentation {
    pub(super) fn controls(&self, blocked: bool) -> ui::ToolGroup<'_> {
        let dismiss = ui::TextAction::new(self.actions.dismiss_label()).enabled(!blocked);
        ui::ToolGroup {
            identity: self.identity,
            busy: blocked,
            dismiss: if matches!(self.actions, Actions::Done) {
                dismiss.primary()
            } else {
                dismiss
            },
            primary: self.actions.primary().map(|action| {
                ui::TextAction::new(&action.label)
                    .primary()
                    .enabled(!blocked && action.enabled)
            }),
        }
    }
}

#[derive(Default)]
pub(super) struct RollPreview {
    pub images: thumbnails::Preview,
    pub warnings: Vec<(SourceId, String)>,
    pub outlines: Vec<(SourceId, [[f64; 2]; 4])>,
}

pub(super) trait Tool: Any {
    fn presentation(&self, editor: &Editor) -> Presentation;
    fn composition(&self, normal: Composition) -> Composition {
        normal
    }
    fn viewport<'a>(&'a mut self, editor: &'a mut Editor) -> &'a mut Viewport {
        &mut editor.active_canvas_mut().viewport
    }
    fn drawer(
        &mut self,
        _body: &mut ui::DrawerBody<'_>,
        _editor: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) {
    }
    fn roll_preview(&self, _editor: &Editor) -> RollPreview {
        RollPreview::default()
    }
    fn canvas(
        &mut self,
        viewer: &mut canvas::Viewer<'_>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        viewer.show(self, editor, cx, |tool, surface, editor, cx| {
            let mut canvas = surface.selected()?;
            let composition = tool.composition(canvas.composition);
            let rect = canvas.response.rect;
            let ppp = canvas.ui.ctx().pixels_per_point();
            let relayout =
                |viewport: &mut Viewport| viewport.layout_composition(rect, composition, ppp);
            let viewport = tool.viewport(editor);
            let layout = canvas.layout(viewport, relayout);
            let (layout, _) =
                navigation::navigate_view(viewport, canvas.ui, canvas.response, layout, relayout);
            canvas.paint_image(editor, layout, false, cx);
            Some(layout)
        })
    }
    /// Tool-specific input may consume keys before the host's standard actions.
    fn shortcuts(&mut self, _ui: &mut egui::Ui, _editor: &mut Editor) {}
    fn action(&mut self, action: Action, editor: &mut Editor, cx: &UiContext<'_, Editor>);
}

#[derive(Clone)]
pub(super) struct Info {
    kind: TypeId,
    presentation: Presentation,
}
impl Info {
    pub fn presentation(&self) -> Presentation {
        self.presentation.clone()
    }
    pub fn is<T: Tool>(&self) -> bool {
        self.kind == TypeId::of::<T>()
    }
}

#[derive(Default)]
pub(super) enum Slot {
    #[default]
    Empty,
    Installed {
        tool: Box<dyn Tool>,
        reveal_drawer: bool,
    },
    Executing(Info),
}
impl Slot {
    pub(super) fn occupied(&self) -> bool {
        !matches!(self, Self::Empty)
    }

    pub(super) fn installed(&self) -> Option<&dyn Tool> {
        match self {
            Self::Installed { tool, .. } => Some(tool.as_ref()),
            _ => None,
        }
    }
    pub(super) fn installed_mut(&mut self) -> Option<&mut dyn Tool> {
        match self {
            Self::Installed { tool, .. } => Some(tool.as_mut()),
            _ => None,
        }
    }
    fn info(&self, editor: &Editor) -> Option<Info> {
        match self {
            Self::Empty => None,
            Self::Executing(info) => Some(info.clone()),
            Self::Installed { tool, .. } => Some(Info {
                kind: tool.as_ref().type_id(),
                presentation: tool.presentation(editor),
            }),
        }
    }
    pub(super) fn is<T: Tool>(&self) -> bool {
        match self {
            Self::Empty => false,
            Self::Executing(info) => info.is::<T>(),
            Self::Installed { tool, .. } => tool.as_ref().type_id() == TypeId::of::<T>(),
        }
    }
}

impl DocumentScope {
    fn hosted_slot_mut(&mut self, placement: Placement) -> &mut Slot {
        match placement {
            Placement::Document => &mut self.hosted_tool,
            Placement::Photo => &mut self.visit.hosted_tool,
        }
    }
    fn clear_hosted_tools(&mut self) {
        self.hosted_tool = Slot::Empty;
        self.visit.hosted_tool = Slot::Empty;
    }
    pub(super) fn set_hosted_tool(&mut self, placement: Placement, tool: Box<dyn Tool>) {
        self.clear_hosted_tools();
        *self.hosted_slot_mut(placement) = Slot::Installed {
            tool,
            reveal_drawer: true,
        };
    }
}

impl Editor {
    pub(super) fn tool_interacting(&self) -> bool {
        self.has_hosted_tool()
    }

    pub(super) fn tool_start_available(&self) -> bool {
        !self.workspace_input.is_blocked()
    }

    pub(super) fn prepare_tool(&mut self) -> bool {
        if !self.tool_start_available() {
            return false;
        }
        self.document.visit.interaction_action = None;
        self.set_view_mode(viewer_ui::Mode::Photo);
        self.cancel_active_tool();
        self.canvas_frame = Default::default();
        true
    }

    pub(super) fn cancel_active_tool(&mut self) {
        if self.has_hosted_tool() {
            self.retire_hosted_tool();
        }
    }

    pub(super) fn current_tool(&self) -> Option<Info> {
        self.document
            .hosted_tool
            .info(self)
            .or_else(|| self.document.visit.hosted_tool.info(self))
    }

    pub(super) fn roll_preview(&self) -> RollPreview {
        self.document
            .hosted_tool
            .installed()
            .or_else(|| self.document.visit.hosted_tool.installed())
            .map(|tool| tool.roll_preview(self))
            .unwrap_or_default()
    }

    pub(super) fn has_hosted_tool(&self) -> bool {
        self.document.hosted_tool.occupied() || self.document.visit.hosted_tool.occupied()
    }

    pub(super) fn retire_hosted_tool(&mut self) {
        self.document.clear_hosted_tools();
        self.canvas_frame = Default::default();
        self.document.visit.canvas.last_layout = None;
    }
    pub(super) fn end_tool(&mut self) {
        self.cancel_active_tool();
    }

    pub(super) fn activate_tool(&mut self, placement: Placement, tool: Box<dyn Tool>) -> bool {
        if !self.prepare_tool() {
            return false;
        }
        self.document.set_hosted_tool(placement, tool);
        true
    }

    pub(super) fn with_tool_viewport<R>(&mut self, body: impl FnOnce(&mut Viewport) -> R) -> R {
        if self.current_tool().is_none() {
            return body(&mut self.active_canvas_mut().viewport);
        }
        self.with_current_tool(|tool, editor| body(tool.viewport(editor)))
            .expect("viewport access cannot recursively invoke the executing tool")
    }

    pub(super) fn with_current_tool<R>(
        &mut self,
        body: impl FnOnce(&mut dyn Tool, &mut Editor) -> R,
    ) -> Option<R> {
        let placement = if self.document.hosted_tool.occupied() {
            Placement::Document
        } else if self.document.visit.hosted_tool.occupied() {
            Placement::Photo
        } else {
            return None;
        };
        let info = self.current_tool()?;
        let slot = self.document.hosted_slot_mut(placement);
        if !matches!(slot, Slot::Installed { .. }) {
            return None;
        }
        let Slot::Installed {
            mut tool,
            reveal_drawer,
        } = std::mem::replace(slot, Slot::Executing(info))
        else {
            unreachable!()
        };
        let result = body(tool.as_mut(), self);
        let slot = self.document.hosted_slot_mut(placement);
        if matches!(slot, Slot::Executing(_)) {
            *slot = Slot::Installed {
                tool,
                reveal_drawer,
            };
        }
        Some(result)
    }
    pub(super) fn tool_shortcuts(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        self.with_current_tool(|tool, editor| tool.shortcuts(ui, editor));
        let Some(tool) = self.current_tool() else {
            return;
        };
        let actions = tool.presentation.actions;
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

    pub(super) fn dispatch_tool(&mut self, action: Action, cx: &UiContext<'_, Self>) {
        self.with_current_tool(|tool, editor| tool.action(action, editor, cx));
    }
    #[cfg(test)]
    pub(super) fn hosted_action(&mut self, action: Action) {
        self.dispatch_tool(action, &UiContext::render_only());
    }

    pub(super) fn take_drawer_reveal(&mut self) -> bool {
        let slot = if self.document.hosted_tool.occupied() {
            &mut self.document.hosted_tool
        } else {
            &mut self.document.visit.hosted_tool
        };
        match slot {
            Slot::Installed { reveal_drawer, .. } => std::mem::take(reveal_drawer),
            _ => false,
        }
    }

    pub(super) fn hosted_drawer_header(&self, ui: &mut egui::Ui) -> Option<Action> {
        let info = self.current_tool()?;
        let tool = info.presentation();
        let actions = ui
            .push_id(("hosted-drawer-header", info.kind), |ui| {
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

    pub(super) fn hosted_drawer(
        &mut self,
        ui: &mut egui::Ui,
        cx: &UiContext<'_, Self>,
        enabled: bool,
        panel_painter: &egui::Painter,
    ) {
        self.with_current_tool(|tool, editor| {
            ui::drawer_body(ui, panel_painter, |drawer| {
                if !enabled {
                    drawer.disable();
                }
                drawer.push_id(("hosted-drawer", (*tool).type_id()), |ui| {
                    let mut body = ui::DrawerBody::new(ui);
                    if let Some(step) = editor
                        .current_tool()
                        .and_then(|info| info.presentation.guidance)
                    {
                        body.guidance(step);
                    }
                    tool.drawer(&mut body, editor, cx);
                });
            });
        });
    }
}
