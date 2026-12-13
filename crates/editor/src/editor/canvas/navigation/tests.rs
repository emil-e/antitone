use super::*;
use crate::{editor::canvas::area::picker_cursor, viewport::PickDrag};

const AREA: Rect = Rect {
    x: 12,
    y: 12,
    width: 8640,
    height: 5760,
};

struct Harness {
    editor: Editor,
    context: egui::Context,
    time: f64,
    enabled: bool,
    reserve_primary: bool,
}

impl Harness {
    fn new() -> Self {
        let editor = Editor::state();
        let context = egui::Context::default();
        context.set_pixels_per_point(2.);
        let mut harness = Self {
            editor,
            context,
            time: 0.,
            enabled: true,
            reserve_primary: false,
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
                        let (canvas, response) = ui.allocate_exact_size(
                            ui.available_size(),
                            egui::Sense::click_and_drag(),
                        );
                        let geometry = self
                            .editor
                            .document
                            .visit
                            .canvas
                            .viewport
                            .layout(canvas, AREA, 2.);
                        result = Some(if self.reserve_primary {
                            let mut delegated = response.clone();
                            consume_primary(&mut delegated);
                            let relayout =
                                |viewport: &mut Viewport| viewport.layout(canvas, AREA, 2.);
                            navigate_view(
                                &mut self.editor.document.visit.canvas.viewport,
                                ui,
                                &delegated,
                                geometry,
                                relayout,
                            )
                        } else {
                            self.editor.navigate(ui, &response, geometry, 2.)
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
        self.editor
            .document
            .visit
            .canvas
            .viewport
            .zoom_at(fit, 2., 1., fit.canvas.center());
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
    h.editor.document.visit.canvas.viewport.fit();
    h.frame(vec![wheel(egui::vec2(30., -20.), egui::Modifiers::NONE)]);
    assert!(h.editor.document.visit.canvas.viewport.zoom.is_none());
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
fn ordinary_click_toggles_fit_and_native_but_a_reserved_primary_does_not_pan() {
    let mut h = Harness::new();
    let (fit, _, _) = h.frame(vec![]);
    let point = egui::pos2(430., 280.);
    assert_eq!(
        h.frame(vec![egui::Event::PointerMoved(point)]).2,
        egui::CursorIcon::ZoomIn
    );
    h.press(point, true, egui::PointerButton::Primary);
    let (native, _, cursor) = h.press(point, false, egui::PointerButton::Primary);
    assert_eq!(h.editor.document.visit.canvas.viewport.zoom, Some(1.));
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
    assert!(h.editor.document.visit.canvas.viewport.zoom.is_none());
    h.native();
    h.reserve_primary = true;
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
    h.editor
        .document
        .visit
        .canvas
        .viewport
        .zoom_at(fit, 2., 0.1, point);
    let (small, _, cursor) = h.frame(vec![egui::Event::PointerMoved(point)]);
    assert!(!h.editor.document.visit.canvas.viewport.can_pan(small));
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
fn picker_cursors_share_rectangle_hit_testing_and_consumed_click_does_not_change_view() {
    let mut h = Harness::new();
    let geometry = h.native();
    let region = Rect {
        x: 4000,
        y: 2600,
        width: 256,
        height: 256,
    };
    let screen = geometry.screen_region(region);
    let region = Coverage::rectangle(region);
    assert_eq!(
        picker_cursor(geometry, screen.min, Some(region), None, false),
        egui::CursorIcon::ResizeNwSe
    );
    assert_eq!(
        picker_cursor(geometry, screen.right_top(), Some(region), None, false),
        egui::CursorIcon::ResizeNeSw
    );
    assert_eq!(
        picker_cursor(geometry, screen.center(), Some(region), None, false),
        egui::CursorIcon::Grab
    );
    assert_eq!(
        picker_cursor(
            geometry,
            screen.center(),
            Some(region),
            Some(PickDrag::begin(geometry, screen.center(), Some(region))),
            true
        ),
        egui::CursorIcon::Grabbing
    );
    h.reserve_primary = true;
    let zoom = h.editor.document.visit.canvas.viewport.zoom;
    h.press(geometry.canvas.center(), true, egui::PointerButton::Primary);
    h.press(
        geometry.canvas.center(),
        false,
        egui::PointerButton::Primary,
    );
    assert_eq!(h.editor.document.visit.canvas.viewport.zoom, zoom);
}

#[test]
fn middle_and_space_primary_drag_pan_with_a_reserved_primary() {
    for button in [egui::PointerButton::Middle, egui::PointerButton::Primary] {
        let mut h = Harness::new();
        let initial = h.native();
        h.reserve_primary = true;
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

#[test]
fn z_fits_without_text_focus_but_does_not_intercept_numeric_text() {
    use crate::editor::tests::{add_ready_fixture, app_frame, fixture, paint_controller};

    let mut editor = fixture();
    add_ready_fixture(&mut editor);
    let context = egui::Context::default();
    editor.document.visit.canvas.viewport.zoom = Some(1.);
    app_frame(&mut editor, &context, vec![]);
    let key = |pressed| egui::Event::Key {
        key: egui::Key::Z,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    app_frame(&mut editor, &context, vec![key(true), key(false)]);
    assert!(editor.document.visit.canvas.viewport.zoom.is_none());

    let focus = egui::Id::new("numeric");
    context.memory_mut(|memory| memory.request_focus(focus));
    let mut text = String::new();
    let mut output = context.run_ui(
        egui::RawInput {
            events: vec![key(true), egui::Event::Text("z".into()), key(false)],
            ..Default::default()
        },
        |ui| {
            ui.add(egui::TextEdit::singleline(&mut text).id(focus));
            paint_controller(&mut editor, ui);
        },
    );
    output.textures_delta.clear();
    assert!(editor.document.visit.canvas.viewport.zoom.is_none());
    assert_eq!(text, "z");
}

#[derive(Clone, Copy, Debug)]
enum Gesture {
    Click,
    Drag,
    SpaceDrag,
    MiddleDrag,
    Zoom,
}

#[test]
fn consumed_primary_does_not_navigate_but_explicit_pan_zoom_and_owner_release_survive() {
    for gesture in [
        Gesture::Click,
        Gesture::Drag,
        Gesture::SpaceDrag,
        Gesture::MiddleDrag,
        Gesture::Zoom,
    ] {
        for consumed in [false, true] {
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
                        let mut delegated = original.clone();
                        if consumed {
                            consume_primary(&mut delegated);
                        }
                        owner_click |= original.clicked_by(egui::PointerButton::Primary);
                        owner_drag |= original.dragged_by(egui::PointerButton::Primary);
                        owner_release |= original.drag_stopped_by(egui::PointerButton::Primary);
                        let relayout =
                            |v: &mut Viewport| v.layout_composition(rect, composition, 1.);
                        let layout = relayout(&mut viewport);
                        navigate_view(&mut viewport, ui, &delegated, layout, relayout);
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
                    assert!(
                        owner_click,
                        "native click positive control: consumed={consumed}"
                    );
                    assert_eq!(viewport.zoom, if consumed { None } else { Some(1.) });
                }
                Gesture::Zoom => assert_eq!(viewport.zoom, Some(2.)),
                _ => {
                    let layout = viewport.layout_composition(rect, composition, 1.);
                    let center = layout.source_point(rect.center());
                    let moved = !matches!(gesture, Gesture::Drag) || !consumed;
                    assert_eq!(
                        center,
                        if moved {
                            egui::pos2(365., 280.)
                        } else {
                            egui::pos2(400., 300.)
                        },
                        "{gesture:?}, consumed={consumed}"
                    );
                    if !middle {
                        assert!(owner_drag, "owner must still see its native gesture");
                        assert!(owner_release, "consumption must not erase owner release");
                    }
                }
            }
        }
    }
}
