use super::*;
use crate::canvas::Canvas;
use crate::viewport::CanvasLayout;
use std::{cell::RefCell, rc::Rc};

mod host;

pub(super) use host::{ToolHost, Tools};
pub(super) type Installation<T = dyn WorkspaceTool> = host::Installation<T>;

#[cfg(test)]
mod tests;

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

pub(super) enum Outcome {
    Stay,
    Finish,
}

/// Tools bring their own dependencies. The caller lends only the immediate
/// drawing surfaces and supplies the common services for this invocation.
pub(super) trait Tool: 'static {
    fn presentation(&self) -> Presentation;
    fn drawer(&mut self, body: &mut ui::DrawerBody<'_>, cx: &context::Context<'_>);
    fn roll_preview(&self) -> RollPreview;
    fn canvas(
        &mut self,
        canvas: &mut Canvas<'_>,
        target: canvas::Target<'_, '_>,
        cx: &context::Context<'_>,
    ) -> Option<CanvasLayout>;
    fn action(&mut self, action: Action, cx: &context::Context<'_>) -> Outcome;
}

/// Workspace interactions can use their host model directly. Independent
/// tools run in the same slot through the adapter below.
pub(super) trait WorkspaceTool: 'static {
    fn presentation(&self, context: &Editor) -> Presentation;

    fn drawer(
        &mut self,
        _body: &mut ui::DrawerBody<'_>,
        _context: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) {
    }

    fn roll_preview(&self, _context: &Editor) -> RollPreview {
        RollPreview::default()
    }

    fn canvas(
        &mut self,
        _canvas: &mut Canvas<'_>,
        _selected: Option<Composition>,
        _context: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        None
    }

    /// Tool-specific input may consume keys before the host's standard actions.
    fn shortcuts(&mut self, _ui: &mut egui::Ui, _context: &mut Editor) {}

    fn action(&mut self, action: Action, context: &mut Editor, cx: &UiContext<'_, Editor>);
}

impl<T: Tool> WorkspaceTool for T {
    fn presentation(&self, _: &Editor) -> Presentation {
        Tool::presentation(self)
    }

    fn roll_preview(&self, _: &Editor) -> RollPreview {
        Tool::roll_preview(self)
    }

    fn drawer(
        &mut self,
        body: &mut ui::DrawerBody<'_>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) {
        Tool::drawer(self, body, &editor.context(cx));
    }

    fn canvas(
        &mut self,
        canvas: &mut Canvas<'_>,
        _selected: Option<Composition>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        let context = editor.context(cx);
        Tool::canvas(self, canvas, editor.canvas_target(cx), &context)
    }

    fn action(&mut self, action: Action, editor: &mut Editor, cx: &UiContext<'_, Editor>) {
        // The action may install a successor before it returns.
        let current = editor.document.tools.handle().installation();
        if let Outcome::Finish = Tool::action(self, action, &editor.context(cx))
            && current.is_some_and(|installation| installation.dismiss())
        {
            editor.canvas_frame = Default::default();
        }
    }
}

/// Coerce a concrete tool at the host boundary. Workspace and standalone
/// hosts accept the same tools but store different callback interfaces.
pub(super) trait Surface: 'static {
    fn install_tool(
        tools: &Tools<Self>,
        tool: Rc<RefCell<impl Tool>>,
    ) -> Option<Installation<Self>>;
}

impl Surface for dyn WorkspaceTool {
    fn install_tool(
        tools: &Tools<Self>,
        tool: Rc<RefCell<impl Tool>>,
    ) -> Option<Installation<Self>> {
        tools.install_shared(tool).filter(Installation::is_active)
    }
}

impl Surface for dyn Tool {
    fn install_tool(
        tools: &Tools<Self>,
        tool: Rc<RefCell<impl Tool>>,
    ) -> Option<Installation<Self>> {
        tools.install_shared(tool).filter(Installation::is_active)
    }
}

impl ToolHost<dyn WorkspaceTool> {
    pub(super) fn install(&self, tool: impl WorkspaceTool) -> Installation<dyn WorkspaceTool> {
        self.install_shared(Rc::new(RefCell::new(tool)))
    }
}

impl Tools<dyn WorkspaceTool> {
    #[cfg(test)]
    pub(super) fn install(
        &self,
        tool: impl WorkspaceTool,
    ) -> Option<Installation<dyn WorkspaceTool>> {
        self.install_shared(Rc::new(RefCell::new(tool)))
    }

    pub(super) fn presentation(&self, context: &Editor) -> Option<Presentation> {
        self.read(|tool| tool.presentation(context))
    }

    pub(super) fn canvas(
        &self,
        canvas: &mut Canvas<'_>,
        selected: Option<Composition>,
        context: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        self.dispatch(|tool| tool.canvas(canvas, selected, context, cx))
            .flatten()
    }

    pub(super) fn action(&self, action: Action, context: &mut Editor, cx: &UiContext<'_, Editor>) {
        self.dispatch(|tool| tool.action(action, context, cx));
    }

    pub(super) fn roll_preview(&self, context: &Editor) -> RollPreview {
        self.read(|tool| tool.roll_preview(context))
            .unwrap_or_default()
    }

    pub(super) fn shortcuts(&self, ui: &mut egui::Ui, context: &mut Editor) {
        self.dispatch(|tool| tool.shortcuts(ui, context));
    }

    pub(super) fn drawer(
        &self,
        body: &mut ui::DrawerBody<'_>,
        context: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) {
        self.dispatch(|tool| tool.drawer(body, context, cx));
    }
}

#[cfg(test)]
impl Tools<dyn Tool> {
    pub(super) fn presentation(&self) -> Option<Presentation> {
        self.read(|tool| tool.presentation())
    }

    pub(super) fn roll_preview(&self) -> RollPreview {
        self.read(|tool| tool.roll_preview()).unwrap_or_default()
    }

    pub(super) fn canvas(
        &self,
        canvas: &mut Canvas<'_>,
        target: canvas::Target<'_, '_>,
        cx: &context::Context<'_>,
    ) -> Option<CanvasLayout> {
        self.dispatch(|tool| tool.canvas(canvas, target, cx))
            .flatten()
    }

    pub(super) fn action(&self, action: Action, cx: &context::Context<'_>) {
        let Some(current) = self.installation() else {
            return;
        };
        if let Some(Outcome::Finish) = self.dispatch(|tool| tool.action(action, cx)) {
            current.dismiss();
        }
    }
}

impl Editor {
    pub(super) fn tool_start_available(&self) -> bool {
        !self.workspace_input.is_blocked()
    }

    pub(super) fn prepare_tool(&mut self) -> bool {
        if !self.tool_start_available() {
            return false;
        }
        self.enter_tool_view();
        self.document.tools.end();
        true
    }

    pub(super) fn enter_tool_view(&mut self) {
        self.document.visit.interaction_action = None;
        self.set_view_mode(viewer_ui::Mode::Photo);
        self.canvas_frame = Default::default();
    }

    pub(super) fn tool_presentation(&self) -> Option<Presentation> {
        self.document.tools.handle().presentation(self)
    }

    pub(super) fn roll_preview(&self) -> RollPreview {
        self.document.tools.handle().roll_preview(self)
    }

    pub(super) fn has_hosted_tool(&self) -> bool {
        self.document.tools.occupied()
    }

    pub(super) fn end_tool(&mut self) {
        if self.has_hosted_tool() {
            self.document.tools.end();
            self.canvas_frame = Default::default();
        }
    }

    #[cfg(test)]
    pub(super) fn during_tool_dispatch<R>(
        &mut self,
        body: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        self.document.tools.handle().dispatch(|_| body(self))
    }

    pub(super) fn tool_shortcuts(&mut self, ui: &mut egui::Ui, cx: &UiContext<'_, Self>) {
        self.document.tools.handle().shortcuts(ui, self);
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

    pub(super) fn dispatch_tool(&mut self, action: Action, cx: &UiContext<'_, Self>) {
        self.document.tools.handle().action(action, self, cx);
    }

    #[cfg(test)]
    pub(super) fn hosted_action(&mut self, action: Action) {
        self.dispatch_tool(action, &UiContext::render_only());
    }

    pub(super) fn take_drawer_reveal(&mut self) -> bool {
        self.document.tools.take_reveal()
    }

    pub(super) fn hosted_drawer_header(&self, ui: &mut egui::Ui) -> Option<Action> {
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

    pub(super) fn hosted_drawer(
        &mut self,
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
                    self.document.tools.handle().drawer(&mut body, self, cx);
                });
            });
        }
    }
}
