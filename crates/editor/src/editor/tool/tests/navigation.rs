use super::*;
use std::cell::RefCell;

struct AroundCanvas {
    call_shared: bool,
    viewport: Option<Viewport>,
    trace: Rc<RefCell<Vec<(&'static str, f32)>>>,
}

impl WorkspaceTool for AroundCanvas {
    fn presentation(&self, _editor: &Editor) -> Presentation {
        Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Pick,
                title: "Canvas probe",
            },
            actions: Actions::Done,
            fit_label: "Fit",
            inspection: Default::default(),
            warning: None,
            guidance: None,
            help: "",
            navigation_help: None,
        }
    }

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        selected: Option<Composition>,
        editor: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) -> Option<canvas::Paint> {
        let mut shared = editor.document.view().viewport_mut();
        let viewport = self.viewport.as_mut().unwrap_or(&mut shared);
        let mut layout = canvas.layout(viewport, selected?);
        self.trace.borrow_mut().push(("before", layout.scale));
        if self.call_shared {
            layout = canvas.navigate(viewport, layout).0;
        }
        self.trace.borrow_mut().push(("after", layout.scale));
        Some(canvas::Paint {
            layout,
            displayed: None,
        })
    }

    fn action(&mut self, _action: Action, editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        editor.end_tool();
    }
}

#[test]
fn tool_composes_layout_and_wraps_or_omits_navigation_with_its_chosen_viewport() {
    for call_shared in [false, true] {
        for private_viewport in [false, true] {
            for enabled in [false, true] {
                let trace = Rc::new(RefCell::new(Vec::new()));
                let mut editor = Editor::state();
                crate::editor::tests::add_ready_fixture(&mut editor);
                editor.document.view().viewport_mut().zoom = Some(1.);
                let mut viewport = Viewport::default();
                viewport.zoom = Some(1.);
                assert!(
                    editor
                        .activate_tool(
                            Placement::Photo,
                            AroundCanvas {
                                call_shared,
                                viewport: private_viewport.then_some(viewport),
                                trace: trace.clone(),
                            }
                        )
                        .is_some()
                );
                crate::application::test_support::with_application(editor, |app| {
                    let context = egui::Context::default();
                    ui::configure_fonts(&context);
                    let canvas =
                        egui::Rect::from_min_size(egui::pos2(20., 20.), egui::vec2(200., 150.));
                    let render = |events| {
                        app.enter(|editor, cx| {
                            let mut result = None;
                            let mut output = context.run_ui(
                                egui::RawInput {
                                    screen_rect: Some(egui::Rect::from_min_size(
                                        egui::Pos2::ZERO,
                                        egui::vec2(400., 300.),
                                    )),
                                    events,
                                    ..Default::default()
                                },
                                |ui| {
                                    let response = ui.interact(
                                        canvas,
                                        ui.id().with("navigation"),
                                        egui::Sense::click_and_drag(),
                                    );
                                    result = editor.hosted_viewer(ui, &response, None, enabled, cx);
                                },
                            );
                            output.textures_delta.clear();
                            result.unwrap()
                        })
                    };
                    render(vec![]);
                    let image = render(vec![]).canvas;
                    trace.borrow_mut().clear();
                    let result = render(vec![
                        egui::Event::PointerMoved(image.center()),
                        egui::Event::Zoom(2.),
                    ]);
                    let expected = if call_shared && enabled { 2. } else { 1. };
                    assert_eq!(*trace.borrow(), [("before", 1.), ("after", expected)]);
                    assert_eq!(result.scale, expected);
                    assert_eq!(
                        render(vec![]).scale,
                        expected,
                        "zoom survives the next pass"
                    );
                    app.read(|editor| {
                        assert_eq!(
                            editor.document.view().viewport().zoom,
                            Some(if private_viewport { 1. } else { expected })
                        );
                    });
                });
            }
        }
    }
}
