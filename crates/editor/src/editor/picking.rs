#[cfg(test)]
use super::*;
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
pub(super) struct Picker<T: ?Sized> {
    viewer: viewer::Handle,
    tools: tool::Tools<T>,
    #[cfg(test)]
    active: RefCell<Option<Active<T>>>,
}

#[cfg(test)]
struct Active<T: ?Sized> {
    installation: tool::Installation<T>,
    display: Display,
    fixture: std::rc::Weak<RefCell<PickTool>>,
}

impl<T: ?Sized + tool::Surface> Picker<T> {
    pub(super) fn new(viewer: viewer::Handle, tools: tool::Tools<T>) -> Self {
        Self {
            viewer,
            tools,
            #[cfg(test)]
            active: Default::default(),
        }
    }

    #[cfg(test)]
    pub(super) fn display(&self) -> Option<Display> {
        let active = self.active.borrow();
        let active = active.as_ref()?;
        active.installation.is_active().then_some(active.display)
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

    fn install(
        &self,
        display: Display,
        submit: impl FnOnce(Coverage) + 'static,
    ) -> Option<tool::Installation<T>> {
        // A delayed request must not displace a newer interaction.
        if !self.tools.vacant() {
            return None;
        }
        let visit = self.viewer.lifetime()?;
        let tool = Rc::new(RefCell::new(PickTool {
            viewer: self.viewer.clone(),
            visit,
            display,
            region: None,
            drag: AreaDrag::default(),
            submit: None,
        }));
        let installed = T::install_tool(&self.tools, tool.clone())?;

        let current = installed.clone();
        tool.borrow_mut().submit = Some(Box::new(move |region| {
            // Capture may immediately install the next picker.
            if current.dismiss() {
                submit(region);
            }
        }));
        #[cfg(test)]
        self.active.replace(Some(Active {
            installation: installed.clone(),
            display,

            fixture: Rc::downgrade(&tool),
        }));
        Some(installed)
    }

    /// Freeze the caller's inputs on click or Apply, not on the next executor turn.
    pub(super) async fn pick<R: 'static>(
        &self,
        cx: &Context<'_>,
        display: Display,
        capture: impl FnOnce() -> R + 'static,
    ) -> Option<(Coverage, R)> {
        if !cx.input_available() {
            return None;
        }
        let (submit, selected) = oneshot::channel();
        let installation = self.install(display, move |region| {
            let _ = submit.send((region, capture()));
        })?;
        let _lease = InteractionLease {
            installation,
            cx: cx.clone(),
        };

        cx.request_repaint();
        selected.await.ok()
    }
}

struct InteractionLease<'s, T: ?Sized> {
    installation: tool::Installation<T>,
    cx: Context<'s>,
}

impl<T: ?Sized> Drop for InteractionLease<'_, T> {
    fn drop(&mut self) {
        if self.installation.dismiss() {
            self.cx.request_repaint();
        }
    }
}

struct PickTool {
    viewer: viewer::Handle,
    visit: std::sync::Weak<()>,
    display: Display,
    region: Option<Coverage>,
    drag: AreaDrag,
    submit: Option<Box<dyn FnOnce(Coverage)>>,
}

impl PickTool {
    fn submit(&mut self, region: Coverage) {
        if self.visit.strong_count() != 0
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

    fn drawer(&mut self, _: &mut ui::DrawerBody<'_>, _: &Context<'_>) {}

    fn roll_preview(&self) -> tool::RollPreview {
        Default::default()
    }

    fn canvas(&mut self, canvas: &mut Canvas<'_>, cx: &Context<'_>) -> Option<canvas::Paint> {
        if self.visit.strong_count() == 0 {
            return None;
        }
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
        if action == tool::Action::Dismiss || self.visit.strong_count() == 0 {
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

#[cfg(test)]
pub(super) fn preview(editor: &mut Editor, display: Display) {
    if editor.prepare_tool() {
        editor
            .document
            .visit
            .picker
            .install(display, |_| {})
            .unwrap();
    }
}

#[cfg(test)]
impl Editor {
    pub(super) fn finish_pick(&mut self, cx: &UiContext<'_, Self>) {
        if self.document.analysis_review().is_some() {
            self.status
                .set("Analysis review cancelled; grade unchanged");
            self.end_analysis_review(cx);
        } else if self.document.visit.picker.display().is_some() {
            self.end_tool();
        }
    }

    pub(super) fn apply_pick(&mut self, cx: &UiContext<'_, Self>) {
        if self.has_hosted_tool() {
            self.dispatch_tool(tool::Action::Primary, cx);
        }
    }
}

#[cfg(test)]
pub(super) async fn pick(cx: &UiContext<'_, Editor>, display: Display) -> Option<Coverage> {
    let (picker, ui) = cx.read(|editor| (editor.document.visit.picker.clone(), editor.context(cx)));
    picker
        .pick(&ui, display, || ())
        .await
        .map(|(region, ())| region)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_uses_current_composition_and_navigation_without_a_private_view() {
        for source in [false, true] {
            let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
            editor = crate::editor::tests::accepted_input(editor, InputSettings::Digital {});
            let area = editor.document.viewer.loaded().unwrap().area();
            editor.photo_orientation_mut().turn_clockwise();
            editor.photo_orientation_mut().flip_horizontal = true;
            *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
                x: area.x + 20,
                y: area.y + 10,
                width: area.width - 40,
                height: area.height - 20,
            }));
            editor.document.viewer.set_source(source);
            let project = editor.document.accepted().project.clone();
            let canvas = egui::Rect::from_min_size(egui::pos2(20., 30.), egui::vec2(800., 600.));
            let normal = editor.document.viewer.framing(area).unwrap();
            let mut viewport = editor.document.viewer.viewport();
            let fit = viewport.layout_composition(canvas, normal, 2.);
            viewport.zoom_at(fit, 2., 2., canvas.center());
            let previous = viewport.layout_composition(canvas, normal, 2.);
            editor.document.viewer.set_viewport(viewport);
            editor.canvas_frame.layout = Some((previous, 2.));
            let anchor = previous.source_point(canvas.center());
            crate::application::test_support::with_application(editor, |app| {
                app.enter(|editor, cx| {
                    super::preview(editor, Display::sample("Current view"));
                    assert!(editor.picking());
                    assert_eq!(editor.document.viewer.showing_source(), source);
                    assert_eq!(editor.document.viewer.viewport(), viewport);
                    let layout = crate::editor::tests::paint_picker(editor, canvas, cx);
                    assert_eq!(layout.composition, normal);
                    assert_eq!(layout.scale, previous.scale);
                    assert!((layout.source_point(canvas.center()) - anchor).length() < 0.002);

                    editor.document.viewer.viewport_mut().zoom = Some(2.25);
                    editor.document.viewer.set_source(!source);
                    let layout = crate::editor::tests::paint_picker(editor, canvas, cx);
                    assert_eq!(layout.scale, 2.25 / 2.);
                    assert_eq!(layout.composition, normal);
                    let navigated = editor.document.viewer.viewport();
                    super::preview(editor, Display::sample("Replacement interaction"));
                    assert!(editor.picking());
                    assert_eq!(editor.document.viewer.viewport(), navigated);
                    assert_eq!(editor.document.viewer.showing_source(), !source);
                    editor.end_tool();
                    assert!(!editor.picking());
                    assert_eq!(editor.document.viewer.showing_source(), !source);
                    assert_eq!(editor.document.viewer.viewport(), navigated);
                    assert_eq!(editor.document.accepted().project, project);
                })
            });
        }
    }
}
