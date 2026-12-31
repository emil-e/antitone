use super::*;
use crate::{
    editor::canvas::ImageRequest,
    geometry::TextureMapping,
    rendering::preview::PhotographRequest,
    scopes::{BINS, PLANE_LEN, Plot},
};

pub(super) fn read_trace(editor: &Editor) -> Vec<[f32; 4]> {
    let input = editor.scope_request().unwrap();
    let settings = editor.scopes.settings(input.target());
    assert_eq!(editor.scopes.status(&input, settings), Some(Ok(())));
    let trace = editor.scopes.trace().expect("completed trace");
    let renderer = editor.display.renderer.as_ref().unwrap();
    let device = renderer.evaluation().device();
    let queue = renderer.queue();
    crate::editor::tests::trace_pixels(device, queue, trace)
}

pub(super) fn assert_trace(editor: &Editor) {
    let pixels = read_trace(editor);
    let settings = editor.scopes.settings(editor.document.target());
    match settings.plot {
        Plot::Vector | Plot::SceneVector => {
            assert_eq!(pixels.len(), PLANE_LEN);
            // Magnification can legitimately move the whole population off the plot.
            if settings.amplification == 1 {
                assert!(
                    pixels.iter().any(|pixel| pixel[3] > 0.),
                    "blank vectorscope"
                );
            }
        }
        Plot::Balance => {
            assert_eq!(pixels.len(), 2 * PLANE_LEN);
            for (axis, plane) in pixels.as_chunks::<PLANE_LEN>().0.iter().enumerate() {
                assert!(
                    plane.iter().any(|pixel| pixel[3] > 0.),
                    "empty balance row {axis}"
                );
            }
        }
        Plot::Rgb | Plot::Luma => {
            let (pixels, luma) = pixels.split_at(PLANE_LEN);
            assert_eq!(pixels.len(), luma.len());
            assert!(pixels.iter().zip(luma).all(|(p, q)| p[3] == q[3]));
            for x in 0..BINS as usize {
                for channel in 0..4 {
                    assert!(
                        pixels[x..]
                            .iter()
                            .step_by(BINS as usize)
                            .any(|p| p[channel] > 0.),
                        "missing waveform channel {channel} at column {x}"
                    );
                }
            }
        }
    }
}

pub(super) fn wait_native_scope(harness: &mut Harness<'_, Editor>) -> ImageRequest {
    wait_scope(harness);
    harness.read(assert_native_scope)
}

pub(super) fn wait_scope(harness: &mut Harness<'_, Editor>) {
    harness.step();
    wait_for(harness, |editor| {
        let Some(input) = editor.scope_request() else {
            return false;
        };
        let settings = editor.scopes.settings(input.target());
        match editor.scopes.status(&input, settings) {
            Some(Ok(())) => true,
            Some(Err(error)) => panic!("scope reduction failed: {error}"),
            None => false,
        }
    });
}

fn check_straightened_edge(harness: &mut Harness<'_, Editor>) {
    // At the middle of a tilted edge, the image's on-screen bounding box
    // includes entire blank columns. Clamping or filling them black leaves a trace.
    harness.update(|editor| {
        editor
            .document
            .with_crop_viewport(|viewport| viewport.zoom = Some(4.));
    });
    harness.step();
    harness.update(|editor| {
        let (layout, density) = editor.canvas_layout().unwrap();
        let full = layout.composition.uncropped();
        let mid_left = crate::geometry::FramePoint([0., f64::from(full.size()[1]) / 2.]);
        let source = full.frame_to_source(mid_left);
        let edge = layout.screen_point(egui::pos2(source.0[0] as f32, source.0[1] as f32));
        editor.document.with_crop_viewport(|viewport| {
            viewport.pan(layout, density, layout.canvas.center() - edge)
        });
    });
    let edge = wait_native_scope(harness);
    let mapping = edge.mapping();
    assert!(edge.visible()[0] >= BINS);
    let first_column =
        mapping.origin[0] + mapping.x_axis[0].max(0.) / BINS as f32 + mapping.y_axis[0].max(0.);
    assert!(
        first_column < 0.,
        "the first column must be outside the image"
    );
    let trace = harness.read(read_trace);
    assert!(trace.iter().step_by(BINS as usize).all(|p| *p == [0.; 4]));
    assert!(
        trace
            .as_chunks::<{ BINS as usize }>()
            .0
            .iter()
            .any(|row| row.last().unwrap()[3] > 0.)
    );
}

#[test]
fn native_scopes_follow_the_requested_view_even_while_the_canvas_only_has_a_proxy() {
    let file = crate::dng_fixture::Fixture {
        side: 1280,
        ramp: true,
        ..Default::default()
    }
    .write();
    editor_harness(|mut harness, _| {
        harness
            .input_mut()
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(2.);
        harness.enter(|editor, cx| editor.add_raws(vec![file.path().to_owned()], cx));
        wait_opened_photo(&mut harness);
        let proxy = harness.update(|editor| {
            editor.set_dmin(Some(DVec3::splat(0.8)));
            editor.document.view().set_source(false);
            editor.document.view().supply_camera_proxy();
            let mut preview = editor.document.view().preview_mut();
            preview.clear();
            preview.working.proxy_only = true;
            preview.fallback.hold_next_delivery()
        });
        let initial = wait_native_scope(&mut harness);
        let reductions = harness.read(|editor| {
            assert!(editor.displayed_frame().is_none());
            assert_trace(editor);
            editor.scopes.reduction_count()
        });
        assert!(proxy.release());
        wait_for(&mut harness, |editor| editor.displayed_frame().is_some());
        harness.read(|editor| {
            assert!(initial.same_calculation(&assert_native_scope(editor)));
            assert_eq!(editor.scopes.reduction_count(), reductions, "proxy arrival");
        });

        for (size, width) in [
            (egui::vec2(1100., 800.), 315.),
            (egui::vec2(800., 600.), 270.),
        ] {
            harness.update(|editor| {
                editor.document.view().fit();
                editor.scopes.visible = false;
                editor.preferences.scopes_visible = false;
            });
            set_layout(&mut harness, size, width);
            wait_for(&mut harness, |editor| editor.displayed_frame().is_some());
            let viewer_clip = harness
                .output()
                .shapes
                .iter()
                .find_map(|shape| {
                    matches!(shape.shape, egui::Shape::Callback(_)).then_some(shape.clip_rect)
                })
                .unwrap();
            harness.update(|editor| {
                editor.scopes.visible = true;
                editor.preferences.scopes_visible = true;
            });
            let fit = wait_native_scope(&mut harness);
            harness.render().unwrap();
            assert!(
                harness.output().shapes.iter().any(|shape| {
                    matches!(&shape.shape, egui::Shape::Callback(callback)
                    if callback.rect.center().x > viewer_clip.right()
                    && shape.clip_rect.expand(0.1).contains_rect(callback.rect))
                }),
                "scope drawing must stay in the inspector"
            );
            assert!(harness.output().shapes.iter().any(|shape| {
                matches!(&shape.shape, egui::Shape::Callback(callback)
                    if viewer_clip.contains(callback.rect.center()) && shape.clip_rect == viewer_clip)
            }), "opening scopes must not resize the viewer");

            let (proxy, reductions) = harness.read(|editor| {
                let paint = editor.displayed_frame().unwrap();
                let preview = editor.document.view().preview();
                assert!(Arc::ptr_eq(
                    paint.view(),
                    preview.fallback.rendered().unwrap()
                ));
                assert_eq!(fit.visible(), paint.size());
                assert_eq!(fit.frame().output, fit.visible());
                assert_ne!(fit.frame(), paint.view().frame());
                (paint.view().clone(), editor.scopes.reduction_count())
            });
            harness.update(|editor| editor.document.view().viewport_mut().zoom = Some(3.));
            let zoom = wait_native_scope(&mut harness);
            assert_ne!(zoom.frame(), fit.frame());
            assert_eq!(zoom.mapping(), TextureMapping::IDENTITY);
            let zoom_mapping = harness.read(|editor| {
                let paint = editor.displayed_frame().unwrap();
                assert!(Arc::ptr_eq(paint.view(), &proxy));
                assert_eq!(zoom.visible(), paint.size());
                assert_eq!(editor.scopes.reduction_count(), reductions + 1);
                paint.mapping()
            });
            let repeated = wait_native_scope(&mut harness);
            assert!(repeated.same_calculation(&zoom));
            harness.read(|editor| {
                assert_eq!(
                    editor.scopes.reduction_count(),
                    reductions + 1,
                    "unchanged viewport"
                );
            });

            harness.update(|editor| {
                let (layout, ppp) = editor.canvas_layout().unwrap();
                editor
                    .document
                    .view()
                    .viewport_mut()
                    .pan(layout, ppp, egui::vec2(100., -60.));
            });
            let pan = wait_native_scope(&mut harness);
            assert_eq!(pan.frame().output, zoom.frame().output);
            assert_ne!(pan.frame().min, zoom.frame().min);
            assert_eq!(pan.mapping(), TextureMapping::IDENTITY);
            harness.read(|editor| {
                let paint = editor.displayed_frame().unwrap();
                assert!(Arc::ptr_eq(paint.view(), &proxy));
                assert_ne!(paint.mapping(), zoom_mapping);
                assert_eq!(
                    editor.scopes.reduction_count(),
                    reductions + 2,
                    "panned viewport"
                );
            });
        }

        set_layout(&mut harness, egui::vec2(1100., 800.), 315.);
        workflow::select_scope(&mut harness, Plot::Rgb);
        let area = harness.update(|editor| {
            editor.document.view().fit();
            let area = editor.document.view().area().unwrap();
            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_clockwise();
            editor.photo_orientation_mut().flip_horizontal = true;
            *editor.photo_crop_mut() = Some(
                Crop {
                    center: [
                        f64::from(area.x) + f64::from(area.width) / 2.,
                        f64::from(area.y) + f64::from(area.height) / 2.,
                    ],
                    size: [area.width * 5 / 6, area.height / 4],
                    angle: 13_f64.to_radians(),
                }
                .constrained(area)
                .unwrap(),
            );
            area
        });
        let positive = wait_native_scope(&mut harness);
        harness.read(|editor| {
            let expected = Composition::with_crop(
                area,
                editor.document.accepted().project.input.scan_orientation(),
                editor.photo_orientation(),
                editor.photo_crop(),
            )
            .unwrap();
            assert_eq!(positive.frame().composition, expected);
            let recipe = editor.document.view().photograph().unwrap();
            assert_eq!(positive.capture().recipe().unwrap().as_ref(), &recipe);
        });

        stage(&mut harness, "Photo");
        harness.get_by_label("Crop & straighten").click();
        harness.step();
        let crop = wait_native_scope(&mut harness);
        assert_eq!(
            crop.frame().composition.crop(),
            Crop::from_region(area),
            "crop artwork needs the uncropped source under its frame"
        );
        let mapping = crop.mapping();
        assert_ne!(mapping, TextureMapping::IDENTITY);
        let valid = |x, y| {
            (0..2).all(|axis| {
                let uv = mapping.origin[axis] + x * mapping.x_axis[axis] + y * mapping.y_axis[axis];
                (0. ..=1.).contains(&uv)
            })
        };
        assert!(valid(0.5, 0.5));
        assert!(
            [(0., 0.), (1., 0.), (0., 1.), (1., 1.)]
                .into_iter()
                .any(|(x, y)| !valid(x, y)),
            "fixture must exercise rotated corners outside the source texture"
        );
        check_straightened_edge(&mut harness);
        harness.get_by_label("Cancel").click();
        harness.step();

        let before = harness.read(|editor| editor.document.accepted().project.clone());
        harness.update(|editor| {
            editor.document.view().set_source(true);
            editor.document.view().set_source_exposure(2.);
        });
        let source = wait_native_scope(&mut harness);
        let settings = harness.read(|editor| {
            let expected =
                PhotographRequest::inspection(editor.source_parameters(2.).unwrap()).unwrap();
            assert!(source.capture() == &expected);
            assert_eq!(editor.document.accepted().project, before);
            let settings = editor.scopes.settings(editor.document.target());
            assert!(
                editor.scopes.status(&positive, settings).is_none(),
                "positive bins cannot be current for source inspection"
            );
            settings
        });
        harness.update(|editor| editor.replace_photo_scope(None));
        harness.step();
        harness.render().unwrap();
        harness.read(|editor| {
            assert!(editor.scope_request().is_none());
            assert!(editor.scopes.status(&source, settings).is_none());
            assert!(editor.scopes.trace().is_none());
        });
    });
}
