use super::*;
use crate::viewport::CanvasLayout;
use canvas::area::{AreaChange, AreaDrag, AreaView, Selection};
use futures_channel::oneshot;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

#[cfg(test)]
mod operation_tests;
#[cfg(test)]
mod standalone;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Display {
    pub label: &'static str,
    pub guidance: &'static str,
    pub area: bool,
    pub lock_layer_selection: bool,
    pub help: Option<&'static str>,
}

impl Display {
    pub const fn sample(label: &'static str) -> Self {
        Self {
            label,
            guidance: "Click or drag over a neutral patch.",
            area: false,
            lock_layer_selection: false,
            help: None,
        }
    }
}

type Submit<C> = Box<dyn FnOnce(Coverage, &C)>;

struct Interaction {
    display: Display,
    region: Option<Coverage>,
    drag: AreaDrag,
}

impl Interaction {
    fn new(display: Display) -> Self {
        Self {
            display,
            region: None,
            drag: AreaDrag::default(),
        }
    }
}

/// Read-only observation of the measurement picker; the tool owns the interaction.
#[derive(Default)]
pub(super) struct State {
    active: Weak<RefCell<Interaction>>,
}

impl State {
    pub fn display(&self) -> Option<Display> {
        self.active.upgrade().map(|state| state.borrow().display)
    }

    #[cfg(test)]
    pub fn region(&self) -> Option<Coverage> {
        self.active
            .upgrade()
            .and_then(|state| state.borrow().region)
    }

    #[cfg(test)]
    pub fn set_region(&self, region: Option<Coverage>) {
        self.active
            .upgrade()
            .expect("active picker fixture")
            .borrow_mut()
            .region = region;
    }

    fn install<C: View + 'static>(
        &mut self,
        tools: &tool::Tools<dyn tool::WorkspaceTool<C>>,
        display: Display,
        submit: Option<Submit<C>>,
    ) -> Option<tool::Installation<dyn tool::WorkspaceTool<C>>> {
        let state = Rc::new(RefCell::new(Interaction::new(display)));
        let observer = Rc::downgrade(&state);
        let installed = tools.install(PickTool { state, submit })?;
        self.active = observer;
        Some(installed)
    }
}

#[cfg(test)]
pub(super) fn preview(editor: &mut Editor, display: Display) {
    if editor.prepare_tool() {
        let visit = &mut editor.document.visit;
        visit
            .picker
            .install(&visit.tools.handle(), display, None)
            .unwrap();
    }
}

impl Editor {
    pub(super) fn photo_pick_available(&self) -> bool {
        self.tool_start_available()
            && self
                .document
                .viewer
                .id()
                .is_some_and(|id| self.document.accepted().project.source(id).is_ok())
    }

    #[cfg(test)]
    pub(super) fn finish_pick(&mut self, cx: &UiContext<'_, Self>) {
        if self.document.analysis_review().is_some() {
            self.status
                .set("Analysis review cancelled; grade unchanged");
            self.end_analysis_review(cx);
        } else if self.document.visit.picker.display().is_some() {
            self.end_tool();
        }
    }

    #[cfg(test)]
    pub(super) fn apply_pick(&mut self, cx: &UiContext<'_, Self>) {
        if self.has_hosted_tool() {
            self.dispatch_tool(tool::Action::Primary, cx);
        }
    }
}

trait View: Sized {
    fn blocked(&self) -> bool;
    fn viewport(&self) -> Viewport;
    fn set_viewport(&mut self, viewport: Viewport);
    fn paint(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        layout: CanvasLayout,
        cx: &UiContext<'_, Self>,
    );
    fn finish(&mut self);
}

impl View for Editor {
    fn blocked(&self) -> bool {
        self.interaction_blocked()
    }

    fn viewport(&self) -> Viewport {
        self.document.viewer.viewport()
    }

    fn set_viewport(&mut self, viewport: Viewport) {
        self.document.viewer.set_viewport(viewport);
    }

    fn paint(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        layout: CanvasLayout,
        cx: &UiContext<'_, Self>,
    ) {
        self.paint_canvas(canvas, layout.view(), cx);
    }

    fn finish(&mut self) {
        self.end_tool();
    }
}

struct PickTool<C> {
    state: Rc<RefCell<Interaction>>,
    submit: Option<Submit<C>>,
}

impl<C: View> PickTool<C> {
    fn submit(&mut self, region: Coverage, view: &mut C) {
        if let Some(submit) = self.submit.take() {
            // Submission may install another tool on this surface.
            view.finish();
            submit(region, view);
        }
    }
}

impl<C: View + 'static> tool::WorkspaceTool<C> for PickTool<C> {
    fn presentation(&self, context: &C) -> tool::Presentation {
        let state = self.state.borrow();
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: if state.display.area {
                    ui::icons::Icon::Crop
                } else {
                    ui::icons::Icon::Pick
                },
                title: state.display.label,
            },
            actions: tool::Actions::Confirm(tool::Primary {
                label: "Apply".into(),
                enabled: state.region.is_some() && !context.blocked(),
            }),
            warning: None,
            guidance: state.region.is_none().then_some(state.display.guidance),
            help: state
                .display
                .help
                .unwrap_or("Click to measure a patch, or drag a rectangle and choose Apply. Drag its edges or corners to resize."),
            navigation_help: None,
            fit_label: "Fit",
            inspection: Default::default(),
        }
    }

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        selected: Option<Composition>,
        context: &mut C,
        cx: &UiContext<'_, C>,
    ) -> Option<CanvasLayout> {
        let mut patch = None;

        let composition = selected?;
        let blocked = context.blocked();
        let mut viewport = context.viewport();
        let view = AreaView::new(canvas, &mut viewport, composition, blocked);
        context.set_viewport(viewport);
        let layout = view.layout;
        {
            let mut state = self.state.borrow_mut();
            let region = state.region;
            match view.select(&mut state.drag, region, Selection::ImageSample) {
                Some(AreaChange::Patch(region)) => patch = Some(region),
                Some(AreaChange::Area(region)) => state.region = Some(region),
                None => {}
            }
            if patch.is_none() {
                view.show_cursor(&state.drag, state.region);
            }
        }

        context.paint(canvas, layout, cx);
        if patch.is_none()
            && let Some(region) = self.state.borrow().region
        {
            paint_selection(canvas.ui, layout, region);
        }

        if let Some(patch) = patch {
            self.submit(patch, context);
            canvas.ui.ctx().request_repaint();
        }
        Some(layout)
    }

    fn action(&mut self, action: tool::Action, context: &mut C, _cx: &UiContext<'_, C>) {
        match action {
            tool::Action::Primary if !context.blocked() => {
                let region = self.state.borrow().region;
                if let Some(region) = region {
                    self.submit(region, context);
                }
            }
            tool::Action::Dismiss => context.finish(),
            _ => {}
        }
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

/// The UI host observes this request; its caller owns the future and the lease.
struct InteractionLease<'a, 'scope> {
    installation: tool::Installation,
    cx: &'a UiContext<'scope, Editor>,
}

impl Drop for InteractionLease<'_, '_> {
    fn drop(&mut self) {
        if self.installation.dismiss() {
            self.cx.request_repaint();
        }
    }
}

#[cfg(test)]
pub(super) async fn pick(cx: &UiContext<'_, Editor>, display: Display) -> Option<Coverage> {
    pick_with(cx, display, |_| ())
        .await
        .map(|(region, ())| region)
}

/// Capture feature inputs on click or Apply; the caller resumes after the tool ends.
pub(super) async fn pick_with<T: 'static>(
    cx: &UiContext<'_, Editor>,
    display: Display,
    capture: impl FnOnce(&Editor) -> T + 'static,
) -> Option<(Coverage, T)> {
    let (submit, selected) = oneshot::channel();
    let send = Box::new(move |region, editor: &Editor| {
        let _ = submit.send((region, capture(editor)));
    });

    let installation = cx.update(|editor| {
        if !editor.tool_start_available() || editor.has_hosted_tool() {
            return None;
        }
        let visit = &mut editor.document.visit;
        visit
            .picker
            .install(&visit.tools.handle(), display, Some(send))
    })??;
    let _lease = InteractionLease { installation, cx };
    selected.await.ok()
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
            editor.document.source = source;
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
                    assert_eq!(editor.document.source, source);
                    assert_eq!(editor.document.viewer.viewport(), viewport);
                    let layout = crate::editor::tests::paint_picker(editor, canvas, cx);
                    assert_eq!(layout.composition, normal);
                    assert_eq!(layout.scale, previous.scale);
                    assert!((layout.source_point(canvas.center()) - anchor).length() < 0.002);

                    editor.document.viewer.viewport_mut().zoom = Some(2.25);
                    editor.document.source = !source;
                    let layout = crate::editor::tests::paint_picker(editor, canvas, cx);
                    assert_eq!(layout.scale, 2.25 / 2.);
                    assert_eq!(layout.composition, normal);
                    let navigated = editor.document.viewer.viewport();
                    super::preview(editor, Display::sample("Replacement interaction"));
                    assert!(editor.picking());
                    assert_eq!(editor.document.viewer.viewport(), navigated);
                    assert_eq!(editor.document.source, !source);
                    editor.end_tool();
                    assert!(!editor.picking());
                    assert_eq!(editor.document.source, !source);
                    assert_eq!(editor.document.viewer.viewport(), navigated);
                    assert_eq!(editor.document.accepted().project, project);
                })
            });
        }
    }
}
