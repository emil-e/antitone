use super::*;
use crate::canvas::Canvas;

#[derive(Default)]
struct Swatch {
    host: tool::ToolHost<dyn tool::WorkspaceTool<Self>>,
    viewport: Viewport,
    paints: usize,
}

impl View for Swatch {
    fn blocked(&self) -> bool {
        false
    }

    fn viewport(&self) -> Viewport {
        self.viewport
    }

    fn set_viewport(&mut self, viewport: Viewport) {
        self.viewport = viewport;
    }

    fn paint(&mut self, canvas: &mut Canvas<'_>, layout: CanvasLayout, _: &UiContext<'_, Self>) {
        canvas
            .painter()
            .rect_filled(layout.image, 0., egui::Color32::GRAY);
        self.paints += 1;
    }

    fn finish(&mut self) {
        self.host.end();
    }
}

#[test]
fn the_measurement_picker_samples_an_independent_egui_surface() {
    let mut swatch = Swatch::default();
    let tools = swatch.host.handle();
    let mut picker = State::default();
    let (send, mut sample) = oneshot::channel();
    let installed = picker
        .install(
            &tools,
            Display::sample("Grey swatch"),
            Some(Box::new(move |patch, view| {
                send.send((patch, view.paints)).unwrap();
            })),
        )
        .unwrap();
    assert_eq!(
        tools.presentation(&swatch).unwrap().identity.title,
        "Grey swatch"
    );
    let composition = Composition::new(
        Rect {
            x: 0,
            y: 0,
            width: 400,
            height: 160,
        },
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640., 480.));
    for pressed in [None, Some(true), Some(false)] {
        let mut input = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        if let Some(pressed) = pressed {
            input
                .events
                .push(egui::Event::PointerMoved(screen.center()));
            input.events.push(egui::Event::PointerButton {
                pos: screen.center(),
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let mut output = ctx.run_ui(input, |ui| {
            let (_, response) =
                ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
            let mut canvas = Canvas::new(ui, &response, None);
            tools
                .canvas(
                    &mut canvas,
                    Some(composition),
                    &mut swatch,
                    &UiContext::render_only(),
                )
                .unwrap();
        });
        output.textures_delta.clear();
    }
    let (patch, paints) = sample.try_recv().unwrap().unwrap();
    assert_eq!(patch.area(), 1024.);
    assert_eq!(paints, 3);
    assert!(swatch.viewport.zoom.is_none());
    assert!(!installed.is_active());
    assert!(picker.display().is_none());
}

#[test]
fn submitting_a_measurement_can_install_the_next_picker() {
    let mut swatch = Swatch::default();
    let tools = swatch.host.handle();
    let mut picker = State::default();
    let first = picker
        .install(
            &tools,
            Display::sample("First patch"),
            Some(Box::new(|_, view| {
                State::default()
                    .install(&view.host.handle(), Display::sample("Second patch"), None)
                    .unwrap();
            })),
        )
        .unwrap();
    picker.set_region(Some(Coverage::rectangle(Rect {
        x: 0,
        y: 0,
        width: 32,
        height: 32,
    })));
    tools.action(
        tool::Action::Primary,
        &mut swatch,
        &UiContext::render_only(),
    );
    assert!(!first.is_active());
    assert_eq!(
        tools.presentation(&swatch).unwrap().identity.title,
        "Second patch"
    );
}
