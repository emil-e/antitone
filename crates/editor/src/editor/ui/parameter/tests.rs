use super::*;
use crate::editor::ui::test_support::{alt_click, key_event as key, pointer, wide_row};

fn identity_row() -> ParameterRow<'static> {
    ParameterRow::new("identity", "Contrast", 0.4..=1.6).default_value(1.)
}

fn percent_row() -> ParameterRow<'static> {
    ParameterRow::new(
        "percent",
        "Margin",
        0.0..=crate::auto_crop::MAX_MARGIN_PERCENT,
    )
    .default_value(crate::auto_crop::DEFAULT_MARGIN_PERCENT)
    .unit("%")
}

fn frame(
    context: &egui::Context,
    value: &mut f64,
    row: &ParameterRow<'_>,
    width: f32,
    enabled: bool,
    events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
) -> (Response, Response, Response) {
    frame_at(context, value, row, width, enabled, events, modifiers, None).0
}

#[allow(clippy::too_many_arguments)]
fn frame_at(
    context: &egui::Context,
    value: &mut f64,
    row: &ParameterRow<'_>,
    width: f32,
    enabled: bool,
    mut events: Vec<egui::Event>,
    modifiers: egui::Modifiers,
    time: Option<f64>,
) -> ((Response, Response, Response), egui::FullOutput) {
    crate::editor::ui::configure_fonts(context);
    let mut responses = None;
    let focused = events
        .iter()
        .rev()
        .find_map(|event| match event {
            egui::Event::WindowFocused(focused) => Some(*focused),
            _ => None,
        })
        .unwrap_or_else(|| context.input(|input| input.raw.focused));
    events.insert(0, egui::Event::ModifiersChanged(modifiers));
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 400.),
            )),
            events,
            time,
            focused,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ui.add_enabled_ui(enabled, |ui| {
                    let response = row.clone().show(ui, value);
                    responses = Some((response.slider, response.numeric, response.label));
                });
            });
        },
    );
    output.textures_delta.clear();
    (responses.unwrap(), output)
}

fn configured_rows_frame(
    context: &egui::Context,
    values: &mut [f64; 2],
    label: &str,
    enabled: bool,
    mut events: Vec<egui::Event>,
) -> [ParameterResponse; 2] {
    events.insert(0, egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    let mut responses = None;
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(315., 250.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            ui.add_enabled_ui(enabled, |ui| {
                let first = ParameterRow::new("first", label, -100.0..=100.0)
                    .slider_range(-1.0..=1.0)
                    .default_value(-12.5)
                    .step(0.25)
                    .decimals(3)
                    .unit("ms")
                    .show(ui, &mut values[0]);
                let second = ParameterRow::new("second", label, 10.0..=20.0)
                    .step(0.5)
                    .decimals(1)
                    .show(ui, &mut values[1]);
                responses = Some([first, second]);
            });
        },
    );
    output.textures_delta.clear();
    responses.unwrap()
}

#[test]
fn precise_numeric_text_keeps_the_value_column_and_track_anchored() {
    for width in [270., 315.] {
        let context = egui::Context::default();
        let row = percent_row();
        let mut value = 0.5;
        let (slider, numeric, _) = frame(
            &context,
            &mut value,
            &row,
            width,
            true,
            vec![],
            egui::Modifiers::NONE,
        );
        for pressed in [true, false] {
            frame(
                &context,
                &mut value,
                &row,
                width,
                true,
                pointer(numeric.rect.center(), pressed),
                egui::Modifiers::NONE,
            );
        }
        let (editing_slider, editing_numeric, _) = frame(
            &context,
            &mut value,
            &row,
            width,
            true,
            vec![egui::Event::Text("0.123456789012345".into())],
            egui::Modifiers::NONE,
        );
        assert!(editing_numeric.has_focus());
        assert_eq!(value, 0.5, "unfinished input remains private");
        assert_eq!(editing_numeric.rect.right(), numeric.rect.right());
        assert_eq!(editing_slider.rect, slider.rect);
        frame(
            &context,
            &mut value,
            &row,
            width,
            true,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            egui::Modifiers::NONE,
        );
        let (accepted_slider, accepted_numeric, _) = frame(
            &context,
            &mut value,
            &row,
            width,
            true,
            vec![],
            egui::Modifiers::NONE,
        );
        assert_eq!(value, 0.123456789012345);
        assert_eq!(accepted_numeric.rect.right(), numeric.rect.right());
        assert_eq!(accepted_slider.rect, slider.rect);
    }
}

#[test]
fn configured_rows_keep_same_named_edits_independent_across_label_changes() {
    let context = egui::Context::default();
    let initial = [12.123456789, 18.];
    let mut values = initial;
    let responses = configured_rows_frame(&context, &mut values, "Repeated", true, vec![]);
    assert_eq!(values, initial, "display preserves full stored precision");
    assert_ne!(responses[0].numeric.id, responses[1].numeric.id);
    assert_ne!(responses[0].slider.id, responses[1].slider.id);

    for pressed in [true, false] {
        configured_rows_frame(
            &context,
            &mut values,
            "Repeated",
            true,
            pointer(responses[0].numeric.rect.center(), pressed),
        );
    }
    let renamed = configured_rows_frame(
        &context,
        &mut values,
        "Renamed",
        true,
        vec![egui::Event::Text("63.123456789".into())],
    );
    assert_eq!(renamed[0].numeric.id, responses[0].numeric.id);
    assert_eq!(values, initial, "unfinished text stays private");
    configured_rows_frame(
        &context,
        &mut values,
        "Renamed",
        true,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    configured_rows_frame(&context, &mut values, "Renamed", true, vec![]);
    assert_eq!(values, [63.123456789, initial[1]]);
}

#[test]
fn configured_rows_own_their_steps_bounds_and_optional_reset_values() {
    let context = egui::Context::default();
    let mut values = [0.75, 18.];
    let responses = configured_rows_frame(&context, &mut values, "Repeated", true, vec![]);
    responses[1].slider.request_focus();
    configured_rows_frame(
        &context,
        &mut values,
        "Repeated",
        true,
        vec![key(egui::Key::ArrowRight, egui::Modifiers::NONE)],
    );
    assert_eq!(values, [0.75, 18.5]);

    // The second row offers no reset; the first has an explicit nonzero default.
    configured_rows_frame(
        &context,
        &mut values,
        "Repeated",
        true,
        alt_click(responses[1].label.rect.center()),
    );
    assert_eq!(values, [0.75, 18.5]);
    let reset = configured_rows_frame(
        &context,
        &mut values,
        "Repeated",
        true,
        alt_click(responses[0].label.rect.center()),
    );
    assert!(reset[0].edit.changed);
    assert_eq!(values, [-12.5, 18.5]);

    values[0] = 0.75;
    configured_rows_frame(
        &context,
        &mut values,
        "Repeated",
        false,
        alt_click(responses[0].label.rect.center()),
    );
    assert_eq!(values, [0.75, 18.5], "inherited disable blocks reset");
    let enabled = configured_rows_frame(&context, &mut values, "Repeated", true, vec![]);
    for pressed in [true, false] {
        configured_rows_frame(
            &context,
            &mut values,
            "Repeated",
            true,
            pointer(enabled[0].numeric.rect.center(), pressed),
        );
    }
    let focused = configured_rows_frame(&context, &mut values, "Repeated", true, vec![]);
    assert!(
        focused[0].numeric.has_focus(),
        "numeric input is admitted after re-enabling"
    );
    configured_rows_frame(
        &context,
        &mut values,
        "Repeated",
        true,
        vec![egui::Event::Text("150".into())],
    );
    configured_rows_frame(
        &context,
        &mut values,
        "Repeated",
        true,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
    );
    configured_rows_frame(&context, &mut values, "Repeated", true, vec![]);
    assert_eq!(
        values,
        [100., 18.5],
        "numeric edits use full bounds, not slider travel"
    );
}

#[test]
fn drawing_preserves_precision_and_values_outside_slider_range() {
    for width in [270., 315.] {
        for initial in [-16., -7.123456789, 0.123456789, 16.] {
            let context = egui::Context::default();
            let mut value = initial;
            let (slider, numeric, _) = frame(
                &context,
                &mut value,
                &wide_row(),
                width,
                true,
                vec![],
                egui::Modifiers::NONE,
            );
            assert_eq!(value, initial);
            assert!(
                slider.rect.is_positive()
                    && slider.rect.left() >= 0.
                    && slider.rect.right() <= width
            );
            assert!(slider.rect.right() <= numeric.rect.left());
            let second = frame(
                &context,
                &mut value,
                &wide_row(),
                width,
                true,
                vec![],
                egui::Modifiers::NONE,
            );
            assert_eq!(second.0.id, slider.id);
            assert_eq!(second.1.id, numeric.id);
            assert_eq!(value, initial);
        }
    }
}

#[test]
fn narrow_tracks_preserve_values_beyond_slider_travel_and_accept_full_range_text() {
    for width in [270., 315.] {
        let context = egui::Context::default();
        let row = ParameterRow::new("size", "Size", 0.01..=0.5)
            .slider_range(0.01..=0.21)
            .default_value(0.109)
            .step(0.001)
            .decimals(3);
        let mut value = 0.4;
        let draw = |value: &mut f64, events, modifiers| {
            frame(&context, value, &row, width, true, events, modifiers)
        };
        let (slider, numeric, label) = draw(&mut value, vec![], egui::Modifiers::NONE);
        assert_eq!(value, 0.4, "painting must not clamp an accepted wide halo");
        draw(
            &mut value,
            pointer(slider.rect.center(), true),
            egui::Modifiers::SHIFT,
        );
        assert_eq!(
            value, 0.4,
            "precision press must not jump to the soft bound"
        );
        draw(
            &mut value,
            pointer(slider.rect.center(), false),
            egui::Modifiers::SHIFT,
        );
        draw(
            &mut value,
            alt_click(label.rect.center()),
            egui::Modifiers::ALT,
        );
        assert_eq!(value, 0.109);
        for pressed in [true, false] {
            draw(
                &mut value,
                pointer(numeric.rect.center(), pressed),
                egui::Modifiers::NONE,
            );
        }
        draw(
            &mut value,
            vec![egui::Event::Text("0.4".into())],
            egui::Modifiers::NONE,
        );
        draw(
            &mut value,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
            egui::Modifiers::NONE,
        );
        draw(&mut value, vec![], egui::Modifiers::NONE);
        assert_eq!(value, 0.4, "typing retains access to the full model range");
    }
}

#[test]
fn bounded_numeric_edits_clamp_at_both_ends() {
    for (text, expected) in [("-0.1", 0.), ("1.1", 1.)] {
        let context = egui::Context::default();
        let row = ParameterRow::new("bounded", "Value", 0.0..=1.0);
        let mut value = 0.3456789123;
        let mut draw = |events| {
            frame(
                &context,
                &mut value,
                &row,
                270.,
                true,
                events,
                egui::Modifiers::NONE,
            )
        };
        let (_, numeric, _) = draw(vec![]);
        for pressed in [true, false] {
            draw(pointer(numeric.rect.center(), pressed));
        }
        draw(vec![egui::Event::Text(text.into())]);
        draw(vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
        draw(vec![]);
        assert_eq!(value, expected);
    }
}

#[test]
fn parameter_grid_aligns_tracks_and_values_with_or_without_units() {
    for scale in [1., 2.] {
        let context = egui::Context::default();
        context.set_pixels_per_point(scale);
        crate::editor::ui::configure_fonts(&context);
        context.enable_accesskit();
        let mut layout = None;
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(270., 240.),
                )),
                ..Default::default()
            },
            |ui| {
                let right = ui.available_rect_before_wrap().right();
                let mut contrast = 1.;
                let mut exposure = -crate::processing::MAX_EXPOSURE;
                let mut margin = crate::auto_crop::MAX_MARGIN_PERCENT;
                let contrast = identity_row().show(ui, &mut contrast);
                let exposure = wide_row().show(ui, &mut exposure);
                let margin = percent_row().show(ui, &mut margin);
                layout = Some((right, contrast, [(exposure, "EV"), (margin, "%")]));
            },
        );
        output.textures_delta.clear();

        let (right, contrast, with_units) = layout.unwrap();
        let label_gap = contrast.slider.rect.left() - contrast.label.rect.right();
        let value_gap = contrast.numeric.rect.left() - contrast.slider.rect.right();
        assert!((label_gap - 8.).abs() < 0.5, "label gap: {label_gap}");
        assert!((value_gap - 8.).abs() < 0.5, "value gap: {value_gap}");
        assert!((contrast.numeric.rect.right() - right).abs() < 0.5);

        let nodes = output.platform_output.accesskit_update.unwrap().nodes;
        for (row, unit) in with_units {
            assert_eq!(row.slider.rect.x_range(), contrast.slider.rect.x_range());
            assert_eq!(row.numeric.rect.x_range(), contrast.numeric.rect.x_range());
            assert!(
                nodes.iter().any(|(_, node)| {
                    node.role() == egui::accesskit::Role::SpinButton
                        && node.value().is_some_and(|value| value.ends_with(unit))
                }),
                "the value should include its unit"
            );
        }
    }
}

#[test]
fn standalone_rows_fit_the_label_without_moving_the_numeric_column() {
    let context = egui::Context::default();
    let row = ParameterRow::new("temperature", "Temperature", 2700.0..=11000.0)
        .decimals(0)
        .unit("K");
    let mut value = 11000.;
    let mut show = |row: &ParameterRow<'_>| {
        frame_at(
            &context,
            &mut value,
            row,
            270.,
            true,
            vec![],
            egui::Modifiers::NONE,
            None,
        )
    };
    let ((_, aligned, _), _) = show(&row);
    let ((slider, numeric, label), output) = show(&row.intrinsic_label());
    assert!(output.shapes.iter().any(|shape| matches!(
        &shape.shape, egui::Shape::Text(text)
            if text.galley.job.text == "Temperature" && !text.galley.elided
    )));
    assert!(label.rect.right() < slider.rect.left());
    assert!(slider.rect.right() < numeric.rect.left());
    assert_eq!(numeric.rect.x_range(), aligned.rect.x_range());
}

#[test]
fn double_clicking_the_name_resets_the_value() {
    let context = egui::Context::default();
    let mut value = 0.5;
    let (_, _, label) = frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    let point = label.rect.center();
    // Two clicks inside egui's double-click interval, with time advancing between frames.
    for (time, pressed) in [(0., true), (0., false), (0.1, true), (0.1, false)] {
        frame_at(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            pointer(point, pressed),
            egui::Modifiers::NONE,
            Some(time),
        );
    }
    assert_eq!(value, 0., "double-clicking the name resets to the default");
}

#[test]
fn focus_alone_does_not_round_the_stored_value() {
    let context = egui::Context::default();
    let precise = 0.123456789;
    let mut value = precise;
    let (_, numeric, _) = frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    let point = numeric.rect.center();
    for pressed in [true, false] {
        frame(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            pointer(point, pressed),
            egui::Modifiers::NONE,
        );
    }
    for pressed in [true, false] {
        frame(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            pointer(egui::pos2(4., 4.), pressed),
            egui::Modifiers::NONE,
        );
    }
    assert_eq!(value, precise, "an inert focus round-trip keeps the value");
}

#[test]
fn focusing_an_out_of_range_number_preserves_it_but_typing_applies_the_bounds() {
    for (stored, typed, bounded) in [(1.3, "1.5", 1.), (-0.3, "-0.5", 0.)] {
        let context = egui::Context::default();
        let row = ParameterRow::new("bounded", "Value", 0. ..=1.);
        let mut value = stored;
        let draw = |value: &mut f64, events| {
            frame(
                &context,
                value,
                &row,
                270.,
                true,
                events,
                egui::Modifiers::NONE,
            )
        };
        let (_, numeric, _) = draw(&mut value, vec![]);
        let point = numeric.rect.center();
        for pressed in [true, false] {
            draw(&mut value, pointer(point, pressed));
        }
        let (_, editing, _) = draw(&mut value, vec![]);
        assert!(editing.has_focus());
        for pressed in [true, false] {
            draw(&mut value, pointer(egui::pos2(4., 4.), pressed));
        }
        assert_eq!(value, stored);

        for pressed in [true, false] {
            draw(&mut value, pointer(point, pressed));
        }
        draw(&mut value, vec![egui::Event::Text(typed.into())]);
        draw(
            &mut value,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        draw(&mut value, vec![]);
        assert_eq!(value, bounded);
    }
}

#[test]
fn an_interrupted_precision_drag_does_not_pin_the_value() {
    let context = egui::Context::default();
    let mut value = 0.;
    let (slider, _, _) = frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    let start = slider.rect.left_center() + egui::vec2(40., 0.);
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        pointer(start, true),
        egui::Modifiers::SHIFT,
    );
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![egui::Event::PointerMoved(start + egui::vec2(10., 0.))],
        egui::Modifiers::SHIFT,
    );
    let dragged = value;
    assert_ne!(dragged, 0.);
    // The row disappears mid-gesture and the pointer is released elsewhere. When it returns,
    // the pre-drag snapshot must not win over the accepted value.
    let mut other = 1.;
    frame(
        &context,
        &mut other,
        &identity_row(),
        315.,
        true,
        pointer(egui::pos2(4., 4.), false),
        egui::Modifiers::NONE,
    );
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    assert_eq!(value, dragged);
}

#[test]
fn a_precision_press_discards_unconfirmed_text_and_uses_the_stored_value() {
    let context = egui::Context::default();
    let mut value = 1.;
    let mut show = |events, modifiers| {
        let (slider, numeric, _) = frame(
            &context,
            &mut value,
            &identity_row(),
            315.,
            true,
            events,
            modifiers,
        );
        (slider.rect.center(), numeric.rect.center(), value)
    };
    let (start, number, _) = show(vec![], egui::Modifiers::NONE);
    for pressed in [true, false] {
        show(pointer(number, pressed), egui::Modifiers::NONE);
    }
    let (_, _, typing) = show(
        vec![egui::Event::Text("1.25".into())],
        egui::Modifiers::NONE,
    );
    assert_eq!(typing, 1.);
    let (_, _, pressed) = show(pointer(start, true), egui::Modifiers::SHIFT);
    assert_eq!(pressed, 1.);
    let (_, _, moved) = show(
        vec![egui::Event::PointerMoved(start + egui::vec2(10., 0.))],
        egui::Modifiers::SHIFT,
    );
    assert!(moved > 1. && moved < 1.03, "{moved}");
}

#[test]
fn shift_drag_on_the_track_moves_ten_times_finer() {
    let drag = |modifiers: egui::Modifiers| {
        let context = egui::Context::default();
        let mut value = 0.;
        let (slider, _, _) = frame(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            vec![],
            modifiers,
        );
        let start = slider.rect.left_center() + egui::vec2(40., 0.);
        frame(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            pointer(start, true),
            modifiers,
        );
        let pressed = value;
        frame(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            vec![egui::Event::PointerMoved(start + egui::vec2(10., 0.))],
            modifiers,
        );
        (pressed, value)
    };
    let (plain_press, plain) = drag(egui::Modifiers::NONE);
    let (fine_press, fine) = drag(egui::Modifiers::SHIFT);
    let plain_travel = plain - plain_press;
    let fine_travel = fine - fine_press;
    assert!(plain_travel.abs() > 0.1, "{plain_travel}");
    assert_eq!(fine_press, 0., "a precision press holds the accepted value");
    // Same direction, materially slower; the exact factor is a per-pixel implementation
    // detail and differs for logarithmic tracks.
    assert!(
        fine_travel.signum() == plain_travel.signum()
            && fine_travel.abs() < plain_travel.abs() / 5.
            && fine_travel.abs() > plain_travel.abs() / 20.,
        "fine {fine_travel} vs ordinary {plain_travel}"
    );
}

#[test]
fn precision_drag_paints_the_value_instead_of_the_pointer_position() {
    let draw = |context, value: &mut f64, events, modifiers, enabled| {
        let ((slider, _, _), output) = frame_at(
            context,
            value,
            &wide_row(),
            315.,
            enabled,
            events,
            modifiers,
            None,
        );
        let thumb = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Circle(circle) if slider.rect.contains(circle.center) => {
                    Some(circle.center.x)
                }
                _ => None,
            })
            .expect("the track paints a thumb");
        (slider.rect, thumb, output.platform_output.cursor_icon)
    };
    let ctx = &egui::Context::default();
    // Distinguish the thumb from the rail without relying on fill or size.
    ctx.all_styles_mut(|style| style.visuals.handle_shape = egui::style::HandleShape::Circle);
    let mut value = 0.;
    let (track, initial_thumb, _) = draw(ctx, &mut value, vec![], egui::Modifiers::SHIFT, true);
    let press = track.left_center() + egui::vec2(15., 0.);
    let (_, pressed_thumb, cursor) = draw(
        ctx,
        &mut value,
        pointer(press, true),
        egui::Modifiers::SHIFT,
        true,
    );
    assert_eq!(
        pressed_thumb, initial_thumb,
        "an off-thumb press must not move the thumb"
    );
    assert_eq!(cursor, egui::CursorIcon::None);

    let moved = press + egui::vec2(50., 0.);
    let (_, dragged_thumb, cursor) = draw(
        ctx,
        &mut value,
        vec![egui::Event::PointerMoved(moved)],
        egui::Modifiers::NONE,
        true,
    );
    assert_eq!(
        cursor,
        egui::CursorIcon::None,
        "releasing Shift does not end the drag"
    );
    let adjusted = value;
    assert!(adjusted > 0. && dragged_thumb > initial_thumb);
    let (_, released_thumb, cursor) = draw(
        ctx,
        &mut value,
        pointer(moved, false),
        egui::Modifiers::NONE,
        true,
    );
    assert_ne!(cursor, egui::CursorIcon::None);
    assert_eq!(
        value, adjusted,
        "release must not apply the absolute pointer position"
    );
    assert_eq!(
        dragged_thumb, released_thumb,
        "the thumb must already show the adjusted value during the drag"
    );

    let (_, _, cursor) = draw(
        ctx,
        &mut value,
        pointer(press, true),
        egui::Modifiers::SHIFT,
        true,
    );
    assert_eq!(cursor, egui::CursorIcon::None);
    let (_, _, cursor) = draw(ctx, &mut value, vec![], egui::Modifiers::SHIFT, false);
    assert_ne!(
        cursor,
        egui::CursorIcon::None,
        "disabling the row ends cursor hiding"
    );
}

#[test]
fn escape_suppresses_slider_and_numeric_motion_until_a_new_press() {
    for numeric in [false, true] {
        let context = egui::Context::default();
        let mut value = 0.;
        let draw = |value: &mut f64, events| {
            frame(
                &context,
                value,
                &wide_row(),
                315.,
                true,
                events,
                egui::Modifiers::NONE,
            )
        };
        let (slider, number, _) = draw(&mut value, vec![]);
        let start = if numeric { number } else { slider }.rect.center();
        let moved = start + egui::vec2(20., 0.);
        draw(&mut value, pointer(start, true));
        draw(&mut value, vec![egui::Event::PointerMoved(moved)]);
        assert_ne!(value, 0.);
        // The workspace discards the draft before drawing the Escape pass.
        value = 0.;
        draw(
            &mut value,
            vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
        );
        assert_eq!(value, 0., "the drag stop must not reapply the preview");
        let end = moved + egui::vec2(10., 0.);
        draw(&mut value, vec![egui::Event::PointerMoved(end)]);
        assert_eq!(value, 0.);
        draw(&mut value, pointer(end, false));
        assert_eq!(value, 0.);
        draw(&mut value, pointer(start, true));
        draw(&mut value, vec![egui::Event::PointerMoved(moved)]);
        assert_ne!(value, 0.);
    }
}

#[test]
fn a_precision_drag_interrupted_by_focus_loss_ignores_the_rest_of_the_press() {
    let ctx = &egui::Context::default();
    let mut value = 0.;
    let draw = |value: &mut f64, events, modifiers| {
        frame_at(ctx, value, &wide_row(), 315., true, events, modifiers, None)
    };
    let ((slider, _, _), _) = draw(&mut value, vec![], egui::Modifiers::NONE);
    let press = slider.rect.left_center() + egui::vec2(25., 0.);
    let moved = press + egui::vec2(10., 0.);
    draw(&mut value, pointer(press, true), egui::Modifiers::SHIFT);
    draw(
        &mut value,
        vec![egui::Event::PointerMoved(moved)],
        egui::Modifiers::SHIFT,
    );
    let adjusted = value;
    assert!(adjusted > 0.);

    for events in [
        vec![egui::Event::WindowFocused(false)],
        vec![],
        vec![
            egui::Event::WindowFocused(true),
            egui::Event::PointerMoved(press),
        ],
        pointer(press, false),
    ] {
        let (_, output) = draw(&mut value, events, egui::Modifiers::NONE);
        assert_ne!(output.platform_output.cursor_icon, egui::CursorIcon::None);
        assert_eq!(value, adjusted);
    }
    draw(&mut value, pointer(press, true), egui::Modifiers::NONE);
    assert!(
        value < 0.,
        "a fresh ordinary press resumes absolute tracking"
    );
}

#[test]
fn tab_focused_track_uses_default_and_custom_fine_keyboard_steps() {
    let fine = ParameterRow::new("fine", "Fine", 0.0..=0.1)
        .step(0.0001)
        .decimals(4);
    for (row, step) in [(percent_row(), 0.01), (fine, 0.0001)] {
        let context = egui::Context::default();
        let mut value = 0.;
        let draw = |value: &mut f64, events, modifiers| {
            frame(&context, value, &row, 270., true, events, modifiers)
        };
        draw(&mut value, vec![], egui::Modifiers::NONE);
        let (slider, _, _) = draw(
            &mut value,
            vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
            egui::Modifiers::NONE,
        );
        assert!(slider.has_focus());
        // egui installs the slider's arrow-key focus lock on its first already-focused pass.
        draw(&mut value, vec![], egui::Modifiers::NONE);
        for (modifiers, expected) in [
            (egui::Modifiers::NONE, step),
            (egui::Modifiers::SHIFT, step + step * 0.1),
        ] {
            let (slider, _, _) = draw(
                &mut value,
                vec![key(egui::Key::ArrowRight, modifiers)],
                modifiers,
            );
            assert!(slider.has_focus());
            assert!((value - expected).abs() < 1e-12, "{value} != {expected}");
        }
    }
}

#[test]
fn numeric_entry_commits_full_range_and_escape_cancels_without_hidden_rounding() {
    let context = egui::Context::default();
    let mut value = 0.123456789;
    let response = frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    for pressed in [true, false] {
        frame(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            pointer(response.1.rect.center(), pressed),
            egui::Modifiers::NONE,
        );
    }
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![egui::Event::Text("12.345678".into())],
        egui::Modifiers::NONE,
    );
    assert_eq!(value, 0.123456789);
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        egui::Modifiers::NONE,
    );
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    assert_eq!(value, 12.345678);
    for pressed in [true, false] {
        frame(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            pointer(response.1.rect.center(), pressed),
            egui::Modifiers::NONE,
        );
    }
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![egui::Event::Text("-8".into())],
        egui::Modifiers::NONE,
    );
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![key(egui::Key::Escape, egui::Modifiers::NONE)],
        egui::Modifiers::NONE,
    );
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    assert_eq!(value, 12.345678);
}

#[test]
fn tab_focus_allows_numeric_entry_without_a_mouse() {
    let context = egui::Context::default();
    let mut value = 0.;
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    // Tab order follows the row: the track first, then the value field.
    for _ in 0..2 {
        frame(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            vec![key(egui::Key::Tab, egui::Modifiers::NONE)],
            egui::Modifiers::NONE,
        );
    }
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![egui::Event::Text("-11.25".into())],
        egui::Modifiers::NONE,
    );
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        egui::Modifiers::NONE,
    );
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    assert_eq!(value, -11.25);
}

#[test]
fn tabbing_into_a_number_does_not_confirm_text_on_a_later_click() {
    let context = egui::Context::default();
    let mut values = [0.75, 18.];
    let mut show = |events| configured_rows_frame(&context, &mut values, "Value", true, events);
    show(vec![]);
    show(vec![key(egui::Key::Tab, egui::Modifiers::NONE)]);
    let rows = show(vec![key(egui::Key::Tab, egui::Modifiers::NONE)]);
    assert!(rows[0].numeric.has_focus());
    show(vec![egui::Event::Text("0.625".into())]);
    for pressed in [true, false] {
        show(pointer(rows[1].numeric.rect.center(), pressed));
    }
    show(vec![key(egui::Key::Enter, egui::Modifiers::NONE)]);
    assert_eq!(values, [0.75, 18.]);
}

#[test]
fn tab_confirms_text_when_moving_in_either_direction() {
    for modifiers in [egui::Modifiers::NONE, egui::Modifiers::SHIFT] {
        let context = egui::Context::default();
        let mut values = [0.75, 18.];
        let rows = configured_rows_frame(&context, &mut values, "Value", true, vec![]);
        for pressed in [true, false] {
            configured_rows_frame(
                &context,
                &mut values,
                "Value",
                true,
                pointer(rows[0].numeric.rect.center(), pressed),
            );
        }
        configured_rows_frame(
            &context,
            &mut values,
            "Value",
            true,
            vec![egui::Event::Text("0.625".into())],
        );
        assert_eq!(values, [0.75, 18.]);
        configured_rows_frame(
            &context,
            &mut values,
            "Value",
            true,
            vec![key(egui::Key::Tab, modifiers)],
        );
        let rows = configured_rows_frame(&context, &mut values, "Value", true, vec![]);
        let next = if modifiers.shift { 0 } else { 1 };
        assert!(rows[next].slider.has_focus(), "{modifiers:?}");
        assert_eq!(values, [0.625, 18.], "{modifiers:?}");
    }
}

#[test]
fn disabling_a_pending_numeric_edit_does_not_commit_it() {
    let context = egui::Context::default();
    let mut value = 0.;
    let response = frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![],
        egui::Modifiers::NONE,
    );
    for pressed in [true, false] {
        frame(
            &context,
            &mut value,
            &wide_row(),
            315.,
            true,
            pointer(response.1.rect.center(), pressed),
            egui::Modifiers::NONE,
        );
    }
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        true,
        vec![egui::Event::Text("5".into())],
        egui::Modifiers::NONE,
    );
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        false,
        vec![],
        egui::Modifiers::NONE,
    );
    frame(
        &context,
        &mut value,
        &wide_row(),
        315.,
        false,
        vec![],
        egui::Modifiers::NONE,
    );
    assert_eq!(value, 0.);
}

#[test]
fn disabled_track_ignores_pointer_input() {
    let context = egui::Context::default();
    let mut value = 1.2;
    let mut draw = |events| {
        frame(
            &context,
            &mut value,
            &identity_row(),
            270.,
            false,
            events,
            egui::Modifiers::NONE,
        )
    };
    let (slider, _, _) = draw(vec![]);
    for pressed in [true, false] {
        draw(pointer(slider.rect.center(), pressed));
    }
    assert_eq!(value, 1.2);
}

#[test]
fn named_steps_accept_exact_labels_and_shift_never_selects_a_fractional_choice() {
    let row = ParameterRow::choices("grade", "Filter", &["00", "0", "1", "2"]);
    let context = egui::Context::default();
    let mut value = 2.;
    let draw = |value: &mut f64, events| {
        frame(
            &context,
            value,
            &row,
            315.,
            true,
            events,
            egui::Modifiers::NONE,
        )
    };
    for (text, index) in [("00", 0.), ("0", 1.), ("1.5", 1.), ("2", 3.)] {
        let (_, numeric, _) = draw(&mut value, vec![]);
        for pressed in [true, false] {
            draw(&mut value, pointer(numeric.rect.center(), pressed));
        }
        draw(&mut value, vec![egui::Event::Text(text.into())]);
        draw(
            &mut value,
            vec![key(egui::Key::Enter, egui::Modifiers::NONE)],
        );
        assert_eq!(value, index, "typed {text}");
    }

    let (slider, _, _) = draw(&mut value, vec![]);
    slider.request_focus();
    draw(&mut value, vec![]);
    frame(
        &context,
        &mut value,
        &row,
        315.,
        true,
        vec![key(egui::Key::ArrowLeft, egui::Modifiers::SHIFT)],
        egui::Modifiers::SHIFT,
    );
    assert_eq!(value, 2.);
}

#[test]
fn named_numeric_steps_move_by_one_and_stop_at_both_ends() {
    let context = egui::Context::default();
    let row = ParameterRow::choices("grade", "Filter", &["00", "0", "1"]);
    let mut value = 0.;
    let draw = |value: &mut f64, events| {
        frame(
            &context,
            value,
            &row,
            315.,
            true,
            events,
            egui::Modifiers::NONE,
        )
    };
    let (_, numeric, _) = draw(&mut value, vec![]);
    numeric.request_focus();
    draw(&mut value, vec![]);
    for (key_code, expected) in [
        (egui::Key::ArrowDown, 0.),
        (egui::Key::ArrowUp, 1.),
        (egui::Key::ArrowUp, 2.),
        (egui::Key::ArrowUp, 2.),
        (egui::Key::ArrowDown, 1.),
    ] {
        let (_, numeric, _) = draw(&mut value, vec![key(key_code, egui::Modifiers::NONE)]);
        assert!(numeric.has_focus());
        assert_eq!(value, expected);
    }
}

#[test]
fn keyboard_steps_stop_at_supplied_endpoints() {
    for (initial, edge_key) in [(0.4, egui::Key::ArrowLeft), (1.6, egui::Key::ArrowRight)] {
        let context = egui::Context::default();
        let mut value = initial;
        let (slider, _, _) = frame(
            &context,
            &mut value,
            &identity_row(),
            270.,
            true,
            vec![],
            egui::Modifiers::NONE,
        );
        assert_eq!(value, initial);
        context.memory_mut(|memory| memory.request_focus(slider.id));
        frame(
            &context,
            &mut value,
            &identity_row(),
            270.,
            true,
            vec![key(edge_key, egui::Modifiers::NONE)],
            egui::Modifiers::NONE,
        );
        assert_eq!(value, initial);
    }
}
