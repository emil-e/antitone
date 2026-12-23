use super::{canvas, context::Context, thumbnails, ui, viewer_ui};
use crate::{canvas::Canvas, project::SourceId};

mod host;

pub(super) use host::{Installation, ToolHost, Tools};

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

    fn drawer(&mut self, _body: &mut ui::DrawerBody<'_>, _cx: &Context<'_>) {}

    fn roll_preview(&self) -> RollPreview {
        RollPreview::default()
    }

    fn canvas(&mut self, canvas: &mut Canvas<'_>, cx: &Context<'_>) -> Option<canvas::Paint>;

    /// Consume tool-specific keys before the standard Enter and Escape actions.
    fn shortcuts(&mut self, _ui: &mut egui::Ui) {}

    fn action(&mut self, action: Action, cx: &Context<'_>) -> Outcome;
}

impl Tools {
    pub(super) fn presentation(&self) -> Option<Presentation> {
        self.read(|tool| tool.presentation())
    }

    pub(super) fn roll_preview(&self) -> RollPreview {
        self.read(|tool| tool.roll_preview()).unwrap_or_default()
    }

    pub(super) fn drawer(&self, body: &mut ui::DrawerBody<'_>, cx: &Context<'_>) {
        self.dispatch(|tool| tool.drawer(body, cx));
    }

    pub(super) fn canvas(
        &self,
        canvas: &mut Canvas<'_>,
        cx: &Context<'_>,
    ) -> Option<canvas::Paint> {
        self.dispatch(|tool| tool.canvas(canvas, cx)).flatten()
    }

    pub(super) fn shortcuts(&self, ui: &mut egui::Ui) {
        self.dispatch(|tool| tool.shortcuts(ui));
    }

    /// True only when this action finished and dismissed its own installation.
    pub(super) fn action(&self, action: Action, cx: &Context<'_>) -> bool {
        let Some(current) = self.installation() else {
            return false;
        };
        matches!(
            self.dispatch(|tool| tool.action(action, cx)),
            Some(Outcome::Finish)
        ) && current.dismiss()
    }
}
