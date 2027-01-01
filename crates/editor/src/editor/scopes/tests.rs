use super::*;

#[test]
fn standalone_panels_measure_one_viewer_and_retire_independently() {
    use crate::{
        acquisition::Acquisition,
        application::test_support::with_application,
        canvas::Canvas,
        capture::{CaptureLoader, PixelCache},
        editor::{
            Document, canvas::preview::Display, editing::session::Editing,
            kittest_tests::offscreen_renderer, tests::fixture_gpu, viewer::Browser,
        },
        photographic::stages::look::Looks,
        project_fixtures::ProjectFixture,
        rendering::preview::PreviewRenderer,
    };
    use egui_kittest::TestRenderer;
    use std::time::Duration;

    let file = crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |_, _| [18000; 3]);
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    document.project.set_dmin(Some([48000. / 65535.; 3]));
    let id = document.project.photos[0].id;
    let editing = Editing::new(document).unwrap();
    let loader = CaptureLoader::new();
    let (device, queue) = fixture_gpu();
    let display = Display::new(PreviewRenderer::new(
        crate::evaluation::Context::new(device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ));
    let mut viewer = Browser::new(
        editing.writer(),
        display.photo_preview(),
        Some(Acquisition::new(
            loader.provider(None),
            Arc::new(PixelCache::new(0)),
            None,
        )),
    );
    let renderer = display.renderer.unwrap();
    let vector = Scopes::new(renderer.clone());
    let mut waveform = Scopes::new(renderer);
    waveform.kind = ScopeKind::Waveform;

    let context = egui::Context::default();
    ui::configure_fonts(&context);
    let surface = std::cell::RefCell::new((vector, waveform, offscreen_renderer(device, queue)));
    with_application((), |app| {
        let executor = app.access().executor();
        viewer
            .select(id, &executor, |result| {
                result.unwrap();
            })
            .unwrap();
        let wait = Duration::from_secs(30);
        app.run_until(wait, |_| !viewer.loading() && !viewer.updating(false));
        app.run_until(wait, |_| {
            let (vector, waveform, renderer) = &mut *surface.borrow_mut();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(320., 760.),
                )),
                ..Default::default()
            };
            let mut image = None;
            let mut output = context.run_ui(input, |ui| {
                let colour = ui.push_id("colour", |ui| vector.layout(ui, 0.)).inner;
                let levels = ui.push_id("levels", |ui| waveform.layout(ui, 0.)).inner;
                let (_, response) =
                    ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                let mut canvas = Canvas::new(ui, &response, None, OutputTarget::Srgb);
                let layout =
                    viewer.navigate(&mut canvas, viewer.drawable_composition().unwrap().unwrap());
                image = viewer
                    .handle()
                    .paint(&mut canvas, layout.view(), &executor)
                    .requested;
                vector.paint(colour, image.as_ref(), &executor);
                waveform.paint(levels, image.as_ref(), &executor);
            });
            renderer.handle_delta(&mut output.textures_delta);
            renderer.render(&context, &output).unwrap();
            let Some(image) = image else { return false };
            let status = |panel: &Scopes| panel.status(&image, panel.settings(image.target()));
            for panel in [&*vector, &*waveform] {
                match status(panel) {
                    None => return false,
                    Some(result) => result.unwrap(),
                }
            }
            vector.paint(None, Some(&image), &executor);
            assert_eq!(status(vector), None);
            assert_eq!(status(waveform), Some(Ok(())));
            true
        });
    });
    loader.close();
}

#[test]
fn vectorscope_is_the_initial_editor_plot() {
    let scopes = Scopes::default();
    let settings = scopes.settings(OutputTarget::Srgb);
    assert!(scopes.visible);
    assert_eq!(settings.plot, Plot::Vector);
    assert_eq!(settings.amplification, 1);
}

#[test]
fn scope_notices_stay_within_small_plots_and_bound_long_errors() {
    for dpi in [1., 2.] {
        let context = egui::Context::default();
        context.set_pixels_per_point(dpi);
        for width in [88., 250.] {
            let plot = egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(width, 96.));
            for align in [egui::Align2::LEFT_BOTTOM, egui::Align2::CENTER_CENTER] {
                for text in [
                    "Scopes unavailable".into(),
                    "GPU reduction failed: ".to_owned() + &"long diagnostic ".repeat(100),
                ] {
                    let long_error = text.len() > 100;
                    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
                        let truncated = scope_notice(
                            ui.painter(),
                            plot,
                            text.clone(),
                            egui::Color32::LIGHT_RED,
                            align,
                        );
                        assert_eq!(
                            truncated, long_error,
                            "only elided notices need hover details"
                        );
                    });
                    output.textures_delta.clear();
                    let text = output
                        .shapes
                        .iter()
                        .find_map(|shape| {
                            if let egui::Shape::Text(text) = &shape.shape {
                                assert_eq!(shape.clip_rect, plot);
                                Some(text)
                            } else {
                                None
                            }
                        })
                        .unwrap();
                    assert!(plot.contains_rect(text.visual_bounding_rect()));
                    assert!(text.galley.rows.len() <= 3);
                    assert_eq!(text.galley.elided, long_error);
                }
            }
        }
    }
}

#[test]
fn plot_switch_and_amplification_keep_slot_height_and_processing_state() {
    let context = egui::Context::default();
    ui::configure_fonts(&context);
    for (width, height) in [(315., 600.), (270., 396.)] {
        let mut scopes = Scopes::default();
        let mut rectangles = Vec::new();
        for plot in [
            Plot::Rgb,
            Plot::Luma,
            Plot::Vector,
            Plot::SceneVector,
            Plot::Balance,
        ] {
            scopes.vector = if plot == Plot::SceneVector {
                VectorMode::Scene
            } else {
                VectorMode::Display
            };
            scopes.kind = if plot.is_vector() {
                ScopeKind::Vector
            } else if plot == Plot::Balance {
                ScopeKind::Balance
            } else {
                ScopeKind::Waveform
            };
            scopes.waveform = if plot == Plot::Luma {
                Waveform::Luma
            } else {
                Waveform::Rgb
            };
            scopes.zoom_by(3);
            for _ in 0..3 {
                let mut slot = None;
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, height),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            slot = scopes.panel(ui, 120.);
                        });
                    },
                );
                output.textures_delta.clear();
                let slot = slot.unwrap();
                let settings = scopes.settings(OutputTarget::DisplayP3);
                assert_eq!(settings.plot, plot);
                assert_eq!(settings.amplification, if plot.is_vector() { 8 } else { 1 });
                assert!(slot.painter.clip_rect().contains_rect(slot.plot));
                rectangles.push(slot.plot);
            }
        }
        for pair in rectangles.windows(2) {
            assert_eq!(pair[0], pair[1]);
        }
    }
}

fn panel_frame(
    scopes: &mut Scopes,
    context: &egui::Context,
    size: egui::Vec2,
    events: Vec<egui::Event>,
) -> (Slot, egui::FullOutput) {
    let mut slot = None;
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                slot = scopes.panel(ui, 120.);
            });
        },
    );
    output.textures_delta.clear();
    (slot.unwrap(), output)
}

#[test]
fn scope_height_follows_width_and_is_bounded_in_short_windows() {
    let context = egui::Context::default();
    ui::configure_fonts(&context);
    let mut scopes = Scopes::default();
    let mut previous = 0.;
    let ratio = Scopes::default().height_ratio;
    for width in [270., 315., 480.] {
        let (slot, output) = panel_frame(&mut scopes, &context, egui::vec2(width, 900.), vec![]);
        assert!(
            output.shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::LineSegment { points, stroke }
                if points[0].y > slot.plot.bottom() && stroke.width > 0. && stroke.color.a() > 0)
            }),
            "divider must be visible even when idle"
        );
        assert!(
            (slot.plot.height() - slot.plot.width() * ratio).abs() <= 0.5,
            "width={width}: {:?}",
            slot.plot
        );
        assert!(slot.plot.height() > previous);
        previous = slot.plot.height();
    }
    let (short, _) = panel_frame(&mut scopes, &context, egui::vec2(480., 360.), vec![]);
    assert!(short.plot.height() >= 96. && short.plot.height() < previous);
    assert!(short.painter.clip_rect().contains_rect(short.plot));
    assert!(short.plot.bottom() + 12. <= short.painter.clip_rect().bottom() - 120.);
    assert_eq!(
        scopes.height_ratio, ratio,
        "window limits must not overwrite preference"
    );
}

#[test]
fn scope_divider_drag_release_reset_and_width_scaling_are_stable_at_both_dpis() {
    for dpi in [1., 2.] {
        let context = egui::Context::default();
        ui::configure_fonts(&context);
        context.set_pixels_per_point(dpi);
        let mut scopes = Scopes::default();
        let size = egui::vec2(315., 900.);
        for _ in 0..3 {
            panel_frame(&mut scopes, &context, size, vec![]);
        }
        let (initial, _) = panel_frame(&mut scopes, &context, size, vec![]);
        let divider_center = |slot: &Slot| {
            slot.plot.center_bottom()
                + egui::vec2(0., context.global_style().spacing.item_spacing.y + 4.)
        };
        let start = divider_center(&initial);
        let end = start + egui::vec2(0., 60.);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (_, hover) = panel_frame(
            &mut scopes,
            &context,
            size,
            vec![egui::Event::PointerMoved(start)],
        );
        assert_eq!(
            hover.platform_output.cursor_icon,
            egui::CursorIcon::ResizeVertical
        );
        panel_frame(&mut scopes, &context, size, vec![button(start, true)]);
        panel_frame(
            &mut scopes,
            &context,
            size,
            vec![egui::Event::PointerMoved(end)],
        );
        panel_frame(&mut scopes, &context, size, vec![button(end, false)]);
        let (resized, _) = panel_frame(&mut scopes, &context, size, vec![]);
        assert!(
            (resized.plot.height() - initial.plot.height() - 60.).abs() < 0.1,
            "dpi={dpi}: {:?} -> {:?}",
            initial.plot,
            resized.plot
        );
        for _ in 0..20 {
            let (idle, _) = panel_frame(&mut scopes, &context, size, vec![]);
            assert_eq!(idle.plot, resized.plot);
        }
        let ratio = scopes.height_ratio;
        let (wider, _) = panel_frame(&mut scopes, &context, egui::vec2(480., 900.), vec![]);
        assert!(
            (wider.plot.height() - wider.plot.width() * ratio).abs() <= 0.5 / dpi,
            "ratio={ratio}: {:?}",
            wider.plot
        );
        let (restored, _) = panel_frame(&mut scopes, &context, size, vec![]);
        let reset = divider_center(&restored);
        for _ in 0..2 {
            panel_frame(
                &mut scopes,
                &context,
                size,
                vec![egui::Event::PointerMoved(reset), button(reset, true)],
            );
            panel_frame(&mut scopes, &context, size, vec![button(reset, false)]);
        }
        let (reset, _) = panel_frame(&mut scopes, &context, size, vec![]);
        assert_eq!(scopes.height_ratio, super::DEFAULT_HEIGHT_RATIO);
        assert_eq!(reset.plot, initial.plot);
    }
}

#[test]
fn viewing_and_scope_preferences_do_not_dirty_the_project() {
    let mut editor = super::super::tests::fixture();
    let project = editor.document.accepted().project.clone();
    for source in [true, false] {
        editor.document.view().set_source(source);
        editor.document.view().set_source_exposure(2.);
        editor.scopes.zoom_by(3);
        editor.scopes.height_ratio = 1.2;
        editor.scopes.visible = false;
        assert_eq!(editor.document.accepted().project, project);
        if source {
            assert!(editor.scope_request().is_none());
        }
    }
    editor.set_test_busy(true);
    assert!(editor.scope_request().is_none());
    editor.set_test_busy(false);
    assert!(editor.scope_request().is_none());
}

#[test]
fn no_photograph_requested_leaves_the_scope_plot_blank() {
    let context = egui::Context::default();
    ui::configure_fonts(&context);
    let mut scopes = Scopes::default();
    let mut well = egui::Rect::NOTHING;
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        let slot = scopes.layout(ui, 180.).expect("expanded scope");
        well = slot.trace_well;
        crate::application::test_support::with_application((), |app| {
            scopes.paint(Some(slot), None, &app.access().executor());
        });
    });
    output.textures_delta.clear();
    assert!(well.is_positive());
    assert!(!output.shapes.iter().any(|shape| match &shape.shape {
        egui::Shape::Text(text) => well.intersects(text.visual_bounding_rect()),
        egui::Shape::Callback(callback) => well.intersects(callback.rect),
        _ => false,
    }));
}

#[test]
fn amplified_vector_graticule_is_clipped_to_the_square_trace_raster() {
    let context = egui::Context::default();
    let trace = egui::Rect::from_center_size(egui::pos2(150., 100.), egui::vec2(100., 100.));
    let settings = Settings {
        plot: Plot::Vector,
        amplification: 8,
        ..Default::default()
    };
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(300., 200.),
            )),
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default()
                .show(ui, |ui| vector_graticule(ui.painter(), trace, settings));
        },
    );
    output.textures_delta.clear();
    let circles: Vec<_> = output
        .shapes
        .iter()
        .filter(|shape| matches!(shape.shape, egui::Shape::Circle(_)))
        .collect();
    assert_eq!(circles.len(), 2);
    for circle in circles {
        assert_eq!(circle.clip_rect, trace);
    }
}

#[test]
fn scene_guides_follow_the_white_balance_wheel_at_every_zoom() {
    let context = egui::Context::default();
    ui::configure_fonts(&context);
    let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::splat(92.));
    for amplification in [1, 2, 4, 8] {
        let settings = Settings {
            plot: Plot::SceneVector,
            amplification,
            ..Default::default()
        };
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            vector_graticule(ui.painter(), rect, settings);
        });
        output.textures_delta.clear();
        let mut labels = Vec::new();
        for shape in output.shapes {
            match shape.shape {
                egui::Shape::Text(text) => {
                    let bounds = text.visual_bounding_rect();
                    assert!(rect.contains_rect(bounds));
                    let label = text.galley.job.text.as_str();
                    let balance = crate::color::Balance {
                        warmth: if label == "+W" { 1. } else { 0. },
                        tint: if label == "+T" { 1. } else { 0. },
                    };
                    let wheel = ui::ColorControl::WhiteBalance.position(balance);
                    let axis = egui::vec2(wheel.x as f32, -wheel.y as f32).normalized();
                    let drawn = bounds.center() - rect.center();
                    assert!(drawn.dot(axis) > 0. && drawn.dot(axis.rot90()).abs() < 1.);
                    labels.push(label.to_owned());
                }
                egui::Shape::Rect(_) => panic!("display reference on scene plot"),
                _ => {}
            }
        }
        labels.sort();
        assert_eq!(labels, ["+T", "+W"]);
    }
}

#[test]
fn vector_reference_markers_are_coloured_separately_from_the_graticule() {
    let context = egui::Context::default();
    let settings = Settings {
        plot: Plot::Vector,
        ..Default::default()
    };
    let mut output = context.run_ui(egui::RawInput::default(), |ui| {
        vector_graticule(
            ui.painter(),
            egui::Rect::from_min_size(egui::pos2(10., 10.), egui::vec2(200., 200.)),
            settings,
        );
    });
    output.textures_delta.clear();
    let markers: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| {
            if let egui::Shape::Rect(rect) = &shape.shape {
                Some(rect.stroke.color)
            } else {
                None
            }
        })
        .collect();
    assert_eq!(markers.len(), 6);
    assert_eq!(markers[0], egui::Color32::from_rgb(230, 80, 80));
    assert_eq!(markers[2], egui::Color32::from_rgb(80, 80, 230));
    for shape in &output.shapes {
        if let egui::Shape::Circle(circle) = &shape.shape {
            assert_eq!(circle.stroke.color, egui::Color32::from_rgb(82, 72, 110));
            assert!(!markers.contains(&circle.stroke.color));
        }
    }
}

#[test]
fn skin_guide_and_reference_boxes_follow_plot_geometry_at_every_gain() {
    let context = egui::Context::default();
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        for side in [88., 200.] {
            let trace = egui::Rect::from_min_size(egui::pos2(30., 30.), egui::Vec2::splat(side));
            let mut previous = None;
            for amplification in [1, 2, 4, 8] {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(300., 300.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        vector_graticule(
                            ui.painter(),
                            trace,
                            Settings {
                                target,
                                plot: Plot::Vector,
                                amplification,
                            },
                        )
                    },
                );
                output.textures_delta.clear();
                let mut boxes = Vec::new();
                let mut dashes = Vec::new();
                for shape in &output.shapes {
                    match &shape.shape {
                        egui::Shape::Rect(rect) => {
                            assert_eq!(shape.clip_rect, trace);
                            assert!(trace.contains_rect(rect.rect));
                            boxes.push(rect.rect);
                        }
                        egui::Shape::LineSegment { points, stroke }
                            if stroke.color == egui::Color32::from_rgb(160, 123, 68) =>
                        {
                            assert_eq!(shape.clip_rect, trace);
                            assert!(points.iter().all(|&point| trace.contains(point)));
                            assert!(points[0].distance(points[1]) <= 4.01);
                            dashes.push(*points);
                        }
                        _ => {}
                    }
                }
                let basis = Basis::new(target);
                let scale = side as f64 / (2. * basis.extent / amplification as f64);
                let expected: Vec<_> = references()
                    .into_iter()
                    .filter_map(|(_, rgb)| {
                        let point = basis.vector(rgb) * scale;
                        let marker = egui::Rect::from_center_size(
                            trace.center() + egui::vec2(point.x as f32, -point.y as f32),
                            egui::vec2(5., 5.),
                        );
                        trace.contains_rect(marker).then_some(marker)
                    })
                    .collect();
                assert_eq!(boxes, expected);
                if amplification == 1 {
                    assert_eq!(boxes.len(), 6);
                }
                if amplification == 8 {
                    assert!(boxes.is_empty());
                }
                assert!(dashes.len() >= 3);
                if let Some(old_dashes) = &previous {
                    assert_eq!(&dashes, old_dashes);
                }
                previous = Some(dashes);
            }
        }
    }
}

#[test]
fn waveform_has_no_skin_or_colour_direction_overlay() {
    let context = egui::Context::default();
    for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            waveform_graticule(
                ui.painter(),
                egui::Rect::from_min_size(egui::pos2(30., 30.), egui::vec2(200., 200.)),
                target,
            );
        });
        output.textures_delta.clear();
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| {
                if let egui::Shape::Text(text) = &shape.shape {
                    Some(text.galley.job.text.as_str())
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(labels, ["0", "25", "50", "75", "100"]);
    }
}
