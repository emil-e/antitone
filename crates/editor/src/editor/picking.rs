use super::{canvas, context::Context, tool, ui, viewer};
use crate::viewport::CanvasLayout;
use crate::{canvas::Canvas, coverage::Coverage};
use canvas::area::{AreaChange, AreaDrag, AreaView, Selection};
use futures_channel::oneshot;
use std::{cell::RefCell, rc::Rc};

#[cfg(test)]
mod operation_tests;
#[cfg(test)]
mod standalone;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Display {
    pub label: &'static str,
    pub guidance: &'static str,
    pub area: bool,

    pub help: Option<&'static str>,
}

impl Display {
    pub const fn sample(label: &'static str) -> Self {
        Self {
            label,
            guidance: "Click or drag over a neutral patch.",
            area: false,

            help: None,
        }
    }
}

/// A visit's selection surface. The request belongs to the waiting caller;
/// the installed tool owns the region and gesture.
pub(super) struct Picker {
    viewer: viewer::PhotoHandle,
    tools: tool::Tools,
    installation: RefCell<tool::Installation>,
    #[cfg(test)]
    active: RefCell<Option<Active>>,
}

#[cfg(test)]
struct Active {
    display: Display,
    fixture: std::rc::Weak<RefCell<PickTool>>,
}

impl Picker {
    pub(super) fn new(viewer: viewer::PhotoHandle, tools: tool::Tools) -> Self {
        Self {
            viewer,
            tools,
            installation: Default::default(),
            #[cfg(test)]
            active: Default::default(),
        }
    }

    pub(super) fn dismiss(&self) {
        self.installation.borrow().dismiss();
    }

    #[cfg(test)]
    pub(super) fn display(&self) -> Option<Display> {
        let active = self.active.borrow();
        let active = active.as_ref()?;
        self.installation
            .borrow()
            .is_active()
            .then_some(active.display)
    }

    #[cfg(test)]
    pub(super) fn region(&self) -> Option<Coverage> {
        self.active
            .borrow()
            .as_ref()?
            .fixture
            .upgrade()?
            .borrow()
            .region
    }

    #[cfg(test)]
    pub(super) fn set_region(&self, region: Option<Coverage>) {
        self.active
            .borrow()
            .as_ref()
            .and_then(|active| active.fixture.upgrade())
            .expect("active picker fixture")
            .borrow_mut()
            .region = region;
    }

    #[cfg(test)]
    pub(super) fn preview(&self, display: Display) {
        self.install(display, |_| {}).unwrap();
    }

    fn install(
        &self,
        display: Display,
        submit: impl FnOnce(Coverage) + 'static,
    ) -> Option<tool::Installation> {
        if !self.viewer.is_live() {
            return None;
        }
        let tool = Rc::new(RefCell::new(PickTool {
            viewer: self.viewer.clone(),
            display,
            region: None,
            drag: AreaDrag::default(),
            submit: Some(Box::new(submit)),
            installation: Default::default(),
        }));
        let installed = self.tools.install_shared(tool.clone())?;
        tool.borrow_mut().installation = installed.clone();
        self.installation.replace(installed.clone());
        #[cfg(test)]
        self.active.replace(Some(Active {
            display,
            fixture: Rc::downgrade(&tool),
        }));
        Some(installed)
    }

    /// Install now so a later executor turn cannot displace a newer tool.
    /// Dropping the returned future withdraws only this installation.
    pub(super) fn pick<'s>(
        &self,
        cx: &Context<'s>,
        display: Display,
    ) -> impl Future<Output = Option<Coverage>> + use<'s> {
        self.pick_with(cx, display, std::convert::identity)
    }

    /// Capture what belongs to submission itself, before the next executor turn.
    pub(super) fn pick_with<'s, T: 'static, F: FnOnce(Coverage) -> T + 'static>(
        &self,
        cx: &Context<'s>,
        display: Display,
        capture: F,
    ) -> impl Future<Output = Option<T>> + use<'s, T, F> {
        let (submit, selected) = oneshot::channel();
        let lease = if cx.input_available() {
            self.install(display, move |region| {
                let _ = submit.send(capture(region));
            })
            .map(|installation| {
                cx.request_repaint();
                InteractionLease {
                    installation,
                    cx: cx.clone(),
                }
            })
        } else {
            None
        };
        async move {
            let _lease = lease?;
            selected.await.ok()
        }
    }
}

struct InteractionLease<'s> {
    installation: tool::Installation,
    cx: Context<'s>,
}

impl Drop for InteractionLease<'_> {
    fn drop(&mut self) {
        if self.installation.dismiss() {
            self.cx.request_repaint();
        }
    }
}

struct PickTool {
    viewer: viewer::PhotoHandle,
    display: Display,
    region: Option<Coverage>,
    drag: AreaDrag,
    submit: Option<Box<dyn FnOnce(Coverage)>>,
    installation: tool::Installation,
}

impl PickTool {
    fn submit(&mut self, region: Coverage) {
        if self.viewer.is_live()
            && self.installation.dismiss()
            && let Some(submit) = self.submit.take()
        {
            submit(region);
        }
    }
}

impl tool::Tool for PickTool {
    fn presentation(&self) -> tool::Presentation {
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: if self.display.area {
                    ui::icons::Icon::Crop
                } else {
                    ui::icons::Icon::Pick
                },
                title: self.display.label,
            },
            actions: tool::Actions::Confirm(tool::Primary {
                label: "Apply".into(),
                enabled: self.region.is_some(),
            }),
            warning: None,
            guidance: self.region.is_none().then_some(self.display.guidance),
            help: self
                .display
                .help
                .unwrap_or("Click to measure a patch, or drag a rectangle and choose Apply. Drag its edges or corners to resize."),
            navigation_help: None,
            fit_label: "Fit",
            inspection: Default::default(),
        }
    }

    fn canvas(&mut self, canvas: &mut Canvas<'_>, cx: &Context<'_>) -> Option<canvas::Paint> {
        let composition = self.viewer.drawable_composition()?;
        let mut viewport = self.viewer.viewport()?;
        let view = AreaView::new(canvas, &mut viewport, composition, cx.has_modal());
        self.viewer.set_viewport(viewport);
        let layout = view.layout;
        let change = view.select(&mut self.drag, self.region, Selection::ImageSample);
        let displayed = self.viewer.paint(canvas, layout.view(), &cx.executor());
        if let Some(AreaChange::Patch(patch)) = change {
            self.submit(patch);
            canvas.ui.ctx().request_repaint();
        } else {
            if let Some(AreaChange::Area(region)) = change {
                self.region = Some(region);
            }
            view.show_cursor(&self.drag, self.region);
            if let Some(region) = self.region {
                paint_selection(canvas.ui, layout, region);
            }
        }
        Some(canvas::Paint { layout, displayed })
    }

    fn action(&mut self, action: tool::Action, cx: &Context<'_>) -> tool::Outcome {
        if action == tool::Action::Dismiss || !self.viewer.is_live() {
            return tool::Outcome::Finish;
        }
        if !cx.has_modal()
            && let Some(region) = self.region
        {
            self.submit(region);
            return tool::Outcome::Finish;
        }
        tool::Outcome::Stay
    }
}

pub(super) fn paint_selection(ui: &egui::Ui, layout: CanvasLayout, region: Coverage) {
    let screen = layout.screen_coverage(region);
    let painter = ui.painter().with_clip_rect(layout.canvas);
    painter.rect_stroke(
        screen,
        0.,
        egui::Stroke::new(1., egui::Color32::WHITE),
        egui::StrokeKind::Inside,
    );
    for point in [
        screen.min,
        screen.max,
        screen.left_bottom(),
        screen.right_top(),
    ] {
        painter.rect_filled(
            egui::Rect::from_center_size(point, egui::vec2(6., 6.)),
            0.,
            egui::Color32::WHITE,
        );
    }
}
