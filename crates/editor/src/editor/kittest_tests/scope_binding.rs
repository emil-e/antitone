use super::*;
use crate::{gpu_scopes::ScopeImage, rendering::preview::PhotographRequest, scopes::Plot};

pub(super) fn scope_sample_count(editor: &Editor, input: &ScopeImage) -> u32 {
    let gpu = editor.scopes.gpu.as_ref().unwrap();
    let settings = editor.scopes.settings(input.target());
    assert_eq!(input.status(gpu, settings), Some(Ok(())));

    let photo_view = editor.document.view();
    let working = &photo_view.preview().working;
    let device = working.device().unwrap();
    let queue = working.queue().unwrap();
    let size = gpu.totals.size();
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scope sample-count readback"),
        size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(&gpu.totals, 0, &staging, 0, size);
    let submission = queue.submit([encoder.finish()]);
    let (send, receive) = std::sync::mpsc::channel();
    staging.map_async(wgpu::MapMode::Read, .., move |result| {
        send.send(result).unwrap();
    });
    let timeout = Duration::from_secs(30);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(timeout),
        })
        .unwrap();
    receive.recv_timeout(timeout).unwrap().unwrap();
    let mapped = staging.get_mapped_range(..).unwrap();
    let totals: &[u32] = bytemuck::cast_slice(&mapped);
    match settings.plot {
        Plot::Vector => totals[0],
        Plot::Rgb | Plot::Luma => totals[1..].iter().sum(),
    }
}

pub(super) fn assert_full_scope(editor: &Editor, input: &ScopeImage) {
    assert_eq!(
        scope_sample_count(editor, input),
        input.frame().output.into_iter().product::<u32>(),
        "every sample in the scope raster should be covered by the photograph"
    );
}

pub(super) fn painted_scope(harness: &mut Harness<'_, Editor>) -> ScopeImage {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        harness.step();
        harness.render().unwrap();
        if let Some(input) = harness.read(|editor| {
            let input = editor.scope_request()?;
            let settings = editor.scopes.settings(input.target());
            let gpu = editor.scopes.gpu.as_ref().unwrap();
            match input.status(gpu, settings)? {
                Ok(()) => {
                    assert_scope_binding(editor, &input);
                    Some(input)
                }
                Err(error) => panic!("scope reduction failed: {error}"),
            }
        }) {
            return input;
        }
        assert!(
            Instant::now() < deadline,
            "the painted scope did not complete"
        );
    }
}

#[test]
fn scopes_reduce_the_painted_image_in_source_crop_and_navigation_views() {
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
        harness.enter(|editor, cx| {
            editor.set_dmin(Some(DVec3::splat(0.8)));
            editor.document.view().set_source(false);
            let photo_view = editor.document.view();
            let working = &mut photo_view.preview_mut().working;
            working.clear();
            // Keep the real reduced camera view stable across pans; isolate mapping
            // changes from any newly acquired physical image.
            working.task = cx.spawn(|_| std::future::pending());
        });
        let gpu = harness.read(|editor| editor.scopes.gpu.as_ref().unwrap().clone());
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
            let fit = painted_scope(&mut harness);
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

            let reductions = gpu.reduction_count();
            harness.update(|editor| editor.document.view().viewport_mut().zoom = Some(3.));
            let zoom = painted_scope(&mut harness);
            assert_ne!(zoom.mapping(), fit.mapping());
            assert!(Arc::ptr_eq(zoom.view(), fit.view()));
            assert_eq!(gpu.reduction_count(), reductions + 1);
            let repeated = painted_scope(&mut harness);
            assert_eq!(repeated.mapping(), zoom.mapping());
            assert_eq!(
                gpu.reduction_count(),
                reductions + 1,
                "unchanged paint reuses its scope"
            );

            harness.update(|editor| {
                let (layout, ppp) = editor.canvas_layout().unwrap();
                editor
                    .document
                    .view()
                    .viewport_mut()
                    .pan(layout, ppp, egui::vec2(100., -60.));
            });
            let pan = painted_scope(&mut harness);
            assert_eq!(pan.frame().output, zoom.frame().output);
            assert_ne!(pan.mapping(), zoom.mapping());
            assert!(Arc::ptr_eq(pan.view(), zoom.view()));
            assert_eq!(
                gpu.reduction_count(),
                reductions + 2,
                "pan needs a fresh trace even without a new texture"
            );
        }

        set_layout(&mut harness, egui::vec2(1100., 800.), 315.);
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
        let positive = painted_scope(&mut harness);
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
            assert_eq!(
                positive.view().capture().recipe().unwrap().as_ref(),
                &recipe
            );
        });

        stage(&mut harness, "Photo");
        harness.get_by_label("Crop & straighten").click();
        harness.step();
        let crop = painted_scope(&mut harness);
        assert_eq!(
            crop.frame().composition.crop(),
            Crop::from_region(area),
            "crop artwork needs the uncropped source under its frame"
        );
        let mapping = crop.mapping();
        assert_ne!(mapping, crate::geometry::TextureMapping::IDENTITY);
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
        let count = harness.read(|editor| scope_sample_count(editor, &crop));
        let samples = crop.frame().output.into_iter().product::<u32>();
        assert!(
            (1..samples).contains(&count),
            "rotated crop scope should admit photograph pixels but omit blank corners: {count}/{samples}"
        );
        harness.get_by_label("Cancel").click();
        harness.step();

        let before = harness.read(|editor| editor.document.accepted().project.clone());
        harness.update(|editor| {
            editor.document.view().set_source(true);
            editor.document.view().set_source_exposure(2.);
        });
        let source = painted_scope(&mut harness);
        let settings = harness.read(|editor| {
            let expected =
                PhotographRequest::inspection(editor.source_parameters(2.).unwrap()).unwrap();
            assert!(source.view().matches_photograph(&expected));
            assert!(!Arc::ptr_eq(source.view(), positive.view()));
            assert_eq!(editor.document.accepted().project, before);
            editor.scopes.settings(editor.document.target())
        });
        assert!(
            positive.status(&gpu, settings).is_none(),
            "positive bins cannot be current for source inspection"
        );
        harness.update(|editor| editor.replace_photo_scope(None));
        harness.step();
        harness.render().unwrap();
        harness.read(|editor| assert!(editor.scope_request().is_none()));
        assert!(
            source.status(&gpu, settings).is_none(),
            "no canvas image means no current trace"
        );
    });
}
