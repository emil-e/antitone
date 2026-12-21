use super::*;
use crate::raw::Rect;

const AREA: Rect = Rect {
    x: 12,
    y: 12,
    width: 8640,
    height: 5760,
};

struct Harness {
    viewport: Viewport,
    context: egui::Context,
    time: f64,
    enabled: bool,
    explicit_only: bool,
}

impl Harness {
    fn new() -> Self {
        let context = egui::Context::default();
        context.set_pixels_per_point(2.);
        let mut harness = Self {
            viewport: Viewport::default(),
            context,
            time: 0.,
            enabled: true,
            explicit_only: false,
        };
        harness.frame(vec![]);
        harness.frame(vec![]);
        harness
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> (CanvasLayout, bool, egui::CursorIcon) {
        self.time += 1. / 60.;
        let mut result = None;
        let mut output = self.context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900., 600.),
                )),
                time: Some(self.time),
                events,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        if !self.enabled {
                            ui.disable();
                        }
                        let (_, response) = ui.allocate_exact_size(
                            ui.available_size(),
                            egui::Sense::click_and_drag(),
                        );
                        let mut canvas =
                            Canvas::new(ui, &response, None, crate::rendering::OutputTarget::Srgb);
                        let composition =
                            Composition::new(AREA, Default::default(), Default::default()).unwrap();
                        let layout = canvas.layout(&mut self.viewport, composition);
                        result = Some(if self.explicit_only {
                            canvas.navigate_explicit(&mut self.viewport, layout)
                        } else {
                            canvas.navigate(&mut self.viewport, layout)
                        });
                    });
            },
        );
        let cursor = output.platform_output.cursor_icon;
        output.textures_delta.clear();
        let (geometry, panning) = result.unwrap();
        (geometry, panning, cursor)
    }

    fn press(
        &mut self,
        point: egui::Pos2,
        pressed: bool,
        button: egui::PointerButton,
    ) -> (CanvasLayout, bool, egui::CursorIcon) {
        self.frame(vec![
            egui::Event::PointerMoved(point),
            egui::Event::PointerButton {
                pos: point,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ])
    }

    fn native(&mut self) -> CanvasLayout {
        let (fit, _, _) = self.frame(vec![]);
        self.viewport.zoom_at(fit, 2., 1., fit.canvas.center());
        self.frame(vec![]).0
    }
}

fn wheel(delta: egui::Vec2, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        modifiers,
        phase: egui::TouchPhase::Move,
    }
}

#[test]
fn custom_fit_survives_zoom_commands_and_navigation_without_expanding_the_paint_clip() {
    let context = egui::Context::default();
    let rect = egui::Rect::from_min_size(egui::pos2(40., 40.), egui::vec2(220., 120.));
    let composition = Composition::new(
        Rect {
            x: 0,
            y: 0,
            width: 400,
            height: 200,
        },
        Default::default(),
        Default::default(),
    )
    .unwrap();
    let mut viewport = Viewport::default();
    let texture = egui::TextureId::User(42);
    let mut frame = |zoom, events| {
        let mut size = egui::Vec2::ZERO;
        let mut output = context.run_ui(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ui| {
                let response =
                    ui.interact(rect, ui.id().with("image"), egui::Sense::click_and_drag());
                let mut canvas =
                    Canvas::new(ui, &response, zoom, crate::rendering::OutputTarget::Srgb);
                canvas.set_layout(|viewport, rect, composition, ppp| {
                    viewport.layout_composition(rect.shrink(10.), composition, ppp)
                });
                let initial = canvas.layout(&mut viewport, composition);
                let layout = canvas.layout(&mut viewport, composition);
                assert_eq!(
                    initial.image, layout.image,
                    "apply the zoom command only once"
                );
                let (layout, _) = canvas.navigate(&mut viewport, layout);
                size = layout.image.size();
                canvas.painter().image(
                    texture,
                    layout.image,
                    egui::Rect::ZERO,
                    egui::Color32::WHITE,
                );
            },
        );
        let image = output
            .shapes
            .iter()
            .find(|shape| {
                matches!(
                    &shape.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == texture
                )
            })
            .unwrap();
        assert_eq!(image.clip_rect, rect);
        output.textures_delta.clear();
        size
    };
    assert_eq!(frame(None, vec![]), egui::vec2(200., 100.));
    let point = rect.center();
    assert_eq!(
        frame(Some(Zoom::StepIn), vec![egui::Event::PointerMoved(point)]),
        egui::vec2(250., 125.)
    );
    assert_eq!(frame(Some(Zoom::Fit), vec![]), egui::vec2(200., 100.));
    assert_eq!(
        frame(Some(Zoom::Fit), vec![]),
        egui::vec2(200., 100.),
        "Fit must not toggle back to actual size"
    );
    assert_eq!(
        frame(Some(Zoom::ActualSize), vec![]),
        egui::vec2(400., 200.)
    );
    let click = |pressed| egui::Event::PointerButton {
        pos: point,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    assert_eq!(
        frame(None, vec![click(true), click(false)]),
        egui::vec2(200., 100.)
    );
}

#[test]
fn plain_scroll_pans_both_axes_without_changing_zoom_or_fit_mode() {
    let mut h = Harness::new();
    let initial = h.native();
    let anchor = initial.canvas.center();
    let (after, _, _) = h.frame(vec![
        egui::Event::PointerMoved(anchor),
        wheel(egui::vec2(30., -20.), egui::Modifiers::NONE),
    ]);
    assert_eq!(after.scale, initial.scale);
    let delta = h.context.input(|input| input.translation_delta());
    assert!(delta.x > 0. && delta.y < 0.);
    assert!((after.image.min - initial.image.min - delta).length() < 0.001);
    h.viewport.fit();
    h.frame(vec![wheel(egui::vec2(30., -20.), egui::Modifiers::NONE)]);
    assert!(h.viewport.zoom.is_none());
}

#[test]
fn modified_wheel_and_native_pinch_use_egui_scale_once_and_preserve_anchor() {
    for modifiers in [egui::Modifiers::CTRL, egui::Modifiers::COMMAND] {
        let mut h = Harness::new();
        let initial = h.native();
        let point = egui::pos2(420., 260.);
        let before = initial.source_point(point);
        let (after, _, _) = h.frame(vec![
            egui::Event::PointerMoved(point),
            wheel(egui::vec2(0., 20.), modifiers),
        ]);
        let expected = h.context.input(|input| input.zoom_delta());
        assert!((after.scale / initial.scale - expected).abs() < 1e-6);
        assert!(expected > 1.);
        assert!((after.source_point(point) - before).length() < 0.001);
    }
    let mut h = Harness::new();
    let initial = h.native();
    let point = egui::pos2(420., 260.);
    let (after, _, _) = h.frame(vec![
        egui::Event::PointerMoved(point),
        egui::Event::Zoom(1.25),
    ]);
    assert!((after.scale / initial.scale - 1.25).abs() < 1e-6);
    assert!((after.source_point(point) - initial.source_point(point)).length() < 0.001);
}

fn touch(id: u64, phase: egui::TouchPhase, point: egui::Pos2) -> egui::Event {
    egui::Event::Touch {
        device_id: egui::TouchDeviceId(1),
        id: egui::TouchId(id),
        phase,
        pos: point,
        force: None,
    }
}

#[test]
fn multi_touch_preserves_previous_center_at_translated_center_and_ignores_synthetic_duplicates() {
    let mut h = Harness::new();
    let initial = h.native();
    let center = egui::pos2(430., 280.);
    h.frame(vec![egui::Event::PointerMoved(center)]);
    h.frame(vec![
        egui::Event::PointerMoved(center),
        touch(1, egui::TouchPhase::Start, center - egui::vec2(50., 0.)),
        touch(2, egui::TouchPhase::Start, center + egui::vec2(50., 0.)),
    ]);
    let moved = center + egui::vec2(15., 10.);
    let (after, _, _) = h.frame(vec![
        touch(1, egui::TouchPhase::Move, moved - egui::vec2(75., 0.)),
        touch(2, egui::TouchPhase::Move, moved + egui::vec2(75., 0.)),
        egui::Event::Zoom(1.5),
        wheel(egui::vec2(15., 10.), egui::Modifiers::NONE),
    ]);
    assert!(
        (after.scale / initial.scale - 1.5).abs() < 1e-6,
        "scale={} touch={:?}",
        after.scale / initial.scale,
        h.context.input(|input| input.multi_touch())
    );
    assert!((after.source_point(moved) - initial.source_point(center)).length() < 0.001);
}

#[test]
fn ordinary_click_toggles_fit_and_native_but_explicit_navigation_ignores_plain_drags() {
    let mut h = Harness::new();
    let (fit, _, _) = h.frame(vec![]);
    let point = egui::pos2(430., 280.);
    assert_eq!(
        h.frame(vec![egui::Event::PointerMoved(point)]).2,
        egui::CursorIcon::ZoomIn
    );
    h.press(point, true, egui::PointerButton::Primary);
    let (native, _, cursor) = h.press(point, false, egui::PointerButton::Primary);
    assert_eq!(h.viewport.zoom, Some(1.));
    assert_eq!(cursor, egui::CursorIcon::Grab);
    assert!((native.source_point(point) - fit.source_point(point)).length() < 0.001);
    h.press(point, true, egui::PointerButton::Primary);
    let delta = egui::vec2(20., 15.);
    let (dragged, panning, cursor) = h.frame(vec![egui::Event::PointerMoved(point + delta)]);
    assert!(panning);
    assert_eq!(cursor, egui::CursorIcon::Grabbing);
    assert!((dragged.image.min - native.image.min - delta).length() < 0.001);
    h.press(point + delta, false, egui::PointerButton::Primary);
    h.press(point, true, egui::PointerButton::Primary);
    h.press(point, false, egui::PointerButton::Primary);
    assert!(h.viewport.zoom.is_none());
    h.native();
    h.explicit_only = true;
    h.press(point, true, egui::PointerButton::Primary);
    let (before, _, _) = h.frame(vec![]);
    let (after, panning, _) = h.frame(vec![egui::Event::PointerMoved(point + delta)]);
    assert!(!panning);
    assert_eq!(after.image, before.image);
}

#[test]
fn ordinary_pan_hover_preserves_fit_small_zoom_and_disabled_cursors() {
    let mut h = Harness::new();
    let (fit, _, _) = h.frame(vec![]);
    let point = fit.canvas.center();
    assert_eq!(
        h.frame(vec![egui::Event::PointerMoved(point)]).2,
        egui::CursorIcon::ZoomIn
    );
    h.viewport.zoom_at(fit, 2., 0.1, point);
    let (small, _, cursor) = h.frame(vec![egui::Event::PointerMoved(point)]);
    assert!(!h.viewport.can_pan(small));
    assert_eq!(cursor, egui::CursorIcon::ZoomOut);
    h.native();
    assert_eq!(
        h.frame(vec![egui::Event::PointerMoved(point)]).2,
        egui::CursorIcon::Grab
    );

    h.enabled = false;
    assert_eq!(
        h.frame(vec![egui::Event::PointerMoved(point)]).2,
        egui::CursorIcon::Default
    );
}

#[test]
fn explicit_navigation_pans_on_middle_and_space_primary_drag() {
    for button in [egui::PointerButton::Middle, egui::PointerButton::Primary] {
        let mut h = Harness::new();
        let initial = h.native();
        h.explicit_only = true;
        let point = initial.canvas.center();
        h.press(point, true, button);
        let mut events = vec![egui::Event::PointerMoved(point + egui::vec2(20., 10.))];
        if button == egui::PointerButton::Primary {
            events.push(egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        let (after, panning, _) = h.frame(events);
        assert!(panning);
        assert!((after.image.min - initial.image.min - egui::vec2(20., 10.)).length() < 0.001);
    }
}

#[derive(Clone, Copy, Debug)]
enum Gesture {
    Click,
    Drag,
    SpaceDrag,
    MiddleDrag,
    Zoom,
}

#[derive(Clone, Copy, Debug)]
enum Delegate {
    Primary,
    Explicit,
    Both,
}

#[test]
fn independent_navigation_paths_handle_only_their_own_gestures_and_leave_release_intact() {
    for gesture in [
        Gesture::Click,
        Gesture::Drag,
        Gesture::SpaceDrag,
        Gesture::MiddleDrag,
        Gesture::Zoom,
    ] {
        for delegate in [Delegate::Primary, Delegate::Explicit, Delegate::Both] {
            let primary = !matches!(delegate, Delegate::Explicit);
            let explicit = !matches!(delegate, Delegate::Primary);
            let context = egui::Context::default();
            let rect = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(200., 150.));
            let composition = Composition::new(
                Rect {
                    x: 0,
                    y: 0,
                    width: 800,
                    height: 600,
                },
                Default::default(),
                Default::default(),
            )
            .unwrap();
            let mut viewport = Viewport::default();
            if !matches!(gesture, Gesture::Click) {
                viewport.zoom = Some(1.);
            }
            let mut owner_click = false;
            let mut owner_drag = false;
            let mut owner_release = false;
            let mut render = |events| {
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
                        let original = ui.interact(
                            rect,
                            ui.id().with("gesture"),
                            egui::Sense::click_and_drag(),
                        );
                        let mut canvas =
                            Canvas::new(ui, &original, None, crate::rendering::OutputTarget::Srgb);
                        let layout = canvas.layout(&mut viewport, composition);
                        match delegate {
                            Delegate::Primary => canvas.navigate_primary(&mut viewport, layout),
                            Delegate::Explicit => canvas.navigate_explicit(&mut viewport, layout),
                            Delegate::Both => canvas.navigate(&mut viewport, layout),
                        };
                        owner_click |= original.clicked_by(egui::PointerButton::Primary);
                        owner_drag |= original.dragged_by(egui::PointerButton::Primary);
                        owner_release |= original.drag_stopped_by(egui::PointerButton::Primary);
                    },
                );
                output.textures_delta.clear();
            };
            render(vec![]);
            render(vec![egui::Event::PointerMoved(rect.center())]);
            let middle = matches!(gesture, Gesture::MiddleDrag);
            let space = matches!(gesture, Gesture::SpaceDrag);
            let button = if middle {
                egui::PointerButton::Middle
            } else {
                egui::PointerButton::Primary
            };
            let start = rect.center();
            let end = start + egui::vec2(35., 20.);
            if matches!(gesture, Gesture::Zoom) {
                render(vec![egui::Event::Zoom(2.)]);
            } else {
                let mut press = vec![egui::Event::PointerButton {
                    pos: start,
                    button,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }];
                if space {
                    press.push(egui::Event::Key {
                        key: egui::Key::Space,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                render(press);
                if !matches!(gesture, Gesture::Click) {
                    render(vec![egui::Event::PointerMoved(end)]);
                }
                render(vec![egui::Event::PointerButton {
                    pos: if matches!(gesture, Gesture::Click) {
                        start
                    } else {
                        end
                    },
                    button,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
            match gesture {
                Gesture::Click => {
                    assert!(owner_click, "native click positive control: {delegate:?}");
                    assert_eq!(viewport.zoom, primary.then_some(1.));
                }
                Gesture::Zoom => assert_eq!(viewport.zoom, Some(if explicit { 2. } else { 1. })),
                _ => {
                    let layout = viewport.layout_composition(rect, composition, 1.);
                    let center = layout.source_point(rect.center());
                    let moved = if matches!(gesture, Gesture::Drag) {
                        primary
                    } else {
                        explicit
                    };
                    assert_eq!(
                        center,
                        if moved {
                            egui::pos2(365., 280.)
                        } else {
                            egui::pos2(400., 300.)
                        },
                        "{gesture:?}, {delegate:?}"
                    );
                    if !middle {
                        assert!(owner_drag, "owner must still see its native gesture");
                        assert!(owner_release, "navigation must not erase owner release");
                    }
                }
            }
        }
    }
}
