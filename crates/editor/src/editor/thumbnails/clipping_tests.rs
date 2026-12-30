use super::*;

const WIDTH: f32 = 768.;

fn frame(editor: &mut Editor, context: &egui::Context, time: f64, scroll: f32) -> egui::FullOutput {
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(WIDTH, 800.),
            )),
            time: Some(time),
            events: vec![
                egui::Event::PointerMoved(egui::pos2(256., 750.)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    phase: egui::TouchPhase::Move,
                    delta: egui::vec2(scroll, 0.),
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        },
        |ui| editor.filmstrip(ui, &crate::application::UiContext::render_only()),
    );
    output.textures_delta.clear();
    output
}

fn cards(output: &egui::FullOutput) -> Vec<(egui::Rect, egui::Rect)> {
    output
        .shapes
        .iter()
        .filter_map(|shape| {
            if let egui::Shape::Rect(rect) = &shape.shape
                && rect.corner_radius == egui::CornerRadius::same(4)
                && rect.rect.width() >= 64.
                && rect.stroke.width > 0.
            {
                Some((rect.rect, shape.clip_rect))
            } else {
                None
            }
        })
        .collect()
}

fn callbacks(output: &egui::FullOutput) -> Vec<(egui::Rect, egui::Rect)> {
    output
        .shapes
        .iter()
        .filter_map(|shape| {
            if let egui::Shape::Callback(callback) = &shape.shape {
                Some((callback.rect, shape.clip_rect))
            } else {
                None
            }
        })
        .collect()
}

pub(super) fn paint(
    device: &wgpu::Device,
    queue: &crate::gpu::submission::Queue,
    context: &egui::Context,
    renderer: &mut egui_wgpu::Renderer,
    mut output: egui::FullOutput,
    full_ui: bool,
    size_in_points: [u32; 2],
) -> Vec<[u16; 4]> {
    for (id, deltas) in &output.textures_delta.set {
        for delta in deltas {
            queue.with_upload_queue(|queue| renderer.update_texture(device, queue, *id, delta));
        }
    }
    output.textures_delta.clear();
    let pixels_per_point = output.pixels_per_point;
    let width = (size_in_points[0] as f32 * pixels_per_point) as u32;
    let height = (size_in_points[1] as f32 * pixels_per_point) as u32;
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: [width, height],
        pixels_per_point,
    };
    let jobs = context.tessellate(
        output
            .shapes
            .into_iter()
            .filter(|shape| full_ui || matches!(shape.shape, egui::Shape::Callback(_)))
            .collect(),
        pixels_per_point,
    );
    let mut encoder = device.create_command_encoder(&Default::default());
    let commands = queue.with_upload_queue(|queue| {
        renderer.update_buffers(device, queue, &mut encoder, &jobs, &screen)
    });
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("thumbnail clipping regression"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = target.create_view(&Default::default());
    {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        renderer.render(&mut pass.forget_lifetime(), &jobs, &screen);
    }
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("thumbnail clipping pixels"),
        size: u64::from(width) * u64::from(height) * 8,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        target.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 8),
                rows_per_image: Some(height),
            },
        },
        target.size(),
    );
    queue.submit(commands.into_iter().chain([encoder.finish()]));
    let (send, receive) = mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        send.send(result).unwrap()
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    receive.recv().unwrap().unwrap();
    let pixels = bytemuck::cast_slice(&buffer.get_mapped_range(..).unwrap()).to_vec();
    buffer.unmap();
    pixels
}

#[test]
fn scrolled_thumbnail_edges_match_crops_of_the_unclipped_gpu_image() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let shared = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        // Odd dimensions avoid nearest-texel ties when comparing clipped and full viewports.
        let pixels = (0..17)
            .flat_map(|y| {
                (0..25).map(move |x| {
                    [
                        12000 + x * 900,
                        15000 + y * 1000,
                        4000 + x * 500 + y * 120,
                        0,
                    ]
                })
            })
            .collect::<Vec<[u16; 4]>>();
        let image = Arc::new(
            CameraCalculation::new_shared(
                shared.evaluation().clone(),
                shared.looks().clone(),
                shared.drt(OutputTarget::DisplayP3),
                [25, 17],
                &pixels,
                glam::DMat3::IDENTITY,
                None,
            )
            .await
            .unwrap(),
        );
        for height in [80., 140., 210.] {
            for contrast in [None, Some(0.4), Some(1.6)] {
                for scale in [1., 2.] {
                    let mut editor = crate::editor::tests::fixture();
                    editor.initialize_viewer(
                        crate::editor::display::DisplayFixture::for_device(&device)
                            .renderer(&queue),
                    );
                    editor.document.install(super::tests::fixture());
                    editor.thumbnail_images_mut().processed.gpu = Some(thumbnail_renderer(
                        &device,
                        &queue,
                        &crate::editor::display::DisplayFixture::for_device(&device),
                    ));
                    if let Some(contrast) = contrast {
                        for source in &mut editor.document.fixture().project.sources {
                            let layers = source.adjustment_layers.as_mut().unwrap();
                            layers
                                .edit(layers.records()[0].id, |layer| {
                                    layer.grade = GradeSettings {
                                        tone: crate::grade::ToneSettings {
                                            contrast,
                                            preserve_colour: 0.5,
                                            ..Default::default()
                                        },
                                        saturation: crate::grade::SaturationSettings {
                                            amount: 1.3,
                                            vibrance: 0.5,
                                        },
                                        ..GradeSettings::default()
                                    }
                                })
                                .unwrap();
                        }
                    } else {
                        editor.set_dmin(None);
                    }
                    editor.set_test_busy(true);
                    editor.preferences.filmstrip_height = height;
                    let before = editor.document.accepted().project.clone();
                    for id in editor
                        .document
                        .accepted()
                        .project
                        .source_ids()
                        .collect::<Vec<_>>()
                    {
                        editor.thumbnail_images_mut().processed.cache.insert(
                            super::tests::key(&editor.document.accepted(), id),
                            Ok(Product::camera(image.clone())),
                        );
                    }
                    let context = egui::Context::default();
                    context.set_pixels_per_point(scale);
                    let mut renderer = egui_wgpu::Renderer::new(
                        &device,
                        wgpu::TextureFormat::Rgba16Float,
                        Default::default(),
                    );
                    for step in 0..3 {
                        frame(&mut editor, &context, f64::from(step) / 60., 0.);
                    }
                    editor.document.thumbnails.finish_visible_draws();
                    let output = frame(&mut editor, &context, 3. / 60., 0.);
                    let reference_rect = callbacks(&output)[0].0;
                    let (reference_card, _) = cards(&output)[0];
                    let reference_shape = output
                        .shapes
                        .iter()
                        .find(|shape| matches!(shape.shape, egui::Shape::Callback(_)))
                        .unwrap()
                        .clone();
                    let mut output = frame(
                        &mut editor,
                        &context,
                        4. / 60.,
                        -reference_rect.width() * 0.8,
                    );
                    for step in 5..40 {
                        output = frame(&mut editor, &context, f64::from(step) / 60., 0.);
                    }
                    let cells = cards(&output);
                    let draws = callbacks(&output);
                    let actual = paint(
                        &device,
                        &queue,
                        &context,
                        &mut renderer,
                        output,
                        false,
                        [WIDTH as u32, 800],
                    );
                    let width = (WIDTH * scale) as usize;
                    let y = (reference_rect.center().y * scale).floor() as usize;
                    let mut edges = [false; 2];
                    let mut draws = draws.iter();
                    for (card, strip_clip) in &cells {
                        let full = reference_rect
                            .translate(egui::vec2(card.left() - reference_card.left(), 0.));
                        let visible = full.intersect(*strip_clip);
                        let pixel_min = (visible.min.to_vec2() * scale).round();
                        let pixel_max = (visible.max.to_vec2() * scale).round();
                        // A scrolled card can expose only its border or padding.
                        if pixel_min.x >= pixel_max.x || pixel_min.y >= pixel_max.y {
                            continue;
                        }
                        let (draw, _) = draws.next().expect("visible image must get a GPU draw");
                        assert_eq!((draw.min.to_vec2() * scale).round(), pixel_min);
                        assert_eq!((draw.max.to_vec2() * scale).round(), pixel_max);
                        if visible.width() >= full.width() {
                            continue;
                        }
                        let edge = if full.left() < strip_clip.left() {
                            0
                        } else {
                            1
                        };
                        edges[edge] = true;
                        let pixel_left = (full.left() * scale).round() as isize;
                        let pixel_width = (full.right() * scale).round() as isize - pixel_left;
                        // Negative half-pixel endpoints round away from zero. Replay the full
                        // image at exactly that rounded size, without depending on caption layout.
                        let reference_rect = egui::Rect::from_min_size(
                            egui::pos2(10., (full.top() * scale).round() / scale),
                            egui::vec2(
                                pixel_width as f32 / scale,
                                ((full.bottom() * scale).round() - (full.top() * scale).round())
                                    / scale,
                            ),
                        );
                        let mut expected_shape = reference_shape.clone();
                        let egui::Shape::Callback(callback) = &mut expected_shape.shape else {
                            unreachable!()
                        };
                        callback.rect = reference_rect;
                        expected_shape.clip_rect = reference_rect;
                        let reference = paint(
                            &device,
                            &queue,
                            &context,
                            &mut renderer,
                            egui::FullOutput {
                                shapes: vec![expected_shape],
                                pixels_per_point: scale,
                                ..Default::default()
                            },
                            false,
                            [WIDTH as u32, 800],
                        );
                        let shift = pixel_left - (reference_rect.left() * scale).round() as isize;
                        let start = (visible.left() * scale).ceil() as usize + 1;
                        let end = (visible.right() * scale).floor() as usize - 1;
                        assert!(start < end, "edge must have comparable pixels");
                        for x in start..end {
                            let expected_x = (x as isize - shift) as usize;
                            assert_eq!(
                                actual[y * width + x],
                                reference[y * width + expected_x],
                                "{height}pt / {scale}x / card={card:?} / draw={draw:?} / full={full:?} / reference={reference_rect:?} / shift={shift} / x={x}"
                            );
                        }
                    }
                    assert!(draws.next().is_none(), "draw outside a visible image");
                    assert_eq!(
                        edges,
                        [true, true],
                        "must exercise both scroll edges at {height}pt / {scale}x"
                    );
                    assert_eq!(editor.document.accepted().project, before);
                    assert_eq!(editor.preferences.filmstrip_height, height);
                }
            }
        }
    });
}
