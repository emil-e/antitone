use super::super::tests::{fixture, key};
use super::*;

fn jpeg(width: u32, height: u32, flip: i32) -> crate::raw::EmbeddedThumbnail {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95)
        .encode(
            &vec![127; width as usize * height as usize * 3],
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    crate::raw::EmbeddedThumbnail {
        data: bytes,
        rgb_dimensions: None,
        flip,
        color_space: 1,
    }
}

#[test]
fn authored_dng_extraction_reaches_the_oriented_display_referred_placeholder_decoder() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/preview.dng");
    let mut raw = crate::raw::RawFile::open(&path).unwrap();
    let thumbnail = raw.embedded_thumbnail().unwrap().unwrap();
    let image = decode(thumbnail).unwrap().unwrap();
    assert_eq!(image.size, [8, 16]);
    for y in 0..16 {
        let code = if y < 8 { 64 } else { 192 };
        for x in 0..8 {
            assert_eq!(
                image.pixels[y * 8 + x],
                egui::Color32::from_rgb(code, code, code)
            );
        }
    }
    assert!(
        raw.camera_image().is_err(),
        "a camera JPEG is not developed/inverted RAW"
    );
}

#[test]
fn authored_dng_preview_worker_installs_and_releases_the_visible_placeholder_without_paint() {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/preview.dng");
    let mut document = Document::default();
    document.import(&[path]).unwrap();
    let visible = vec![wanted(&document, 0)];
    let context = egui::Context::default();
    let mut editor = crate::editor::tests::fixture();
    editor.document = editor.document.replacement(document);
    editor.document.thumbnails.embedded = EmbeddedPreviews::new();
    editor.document.thumbnails.backend = Some(Arc::new(crate::source::SourceLoader::new()));
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            super::workflow_tests::request_visible(editor, &visible, &context, cx)
        });
        assert!(app.read(|editor| editor.document.thumbnails.embedded.pending()));
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.thumbnails.embedded.pending()
        });
        app.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .thumbnails
                    .embedded
                    .get(&visible[0].1.source)
                    .unwrap()
                    .size(),
                [8, 16]
            );
        });
        // The proper-thumbnail coordinator removes replaced images from this wanted list.
        app.update(|editor| editor.document.thumbnails.embedded.request_visible(&[]));
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .thumbnails
                    .embedded
                    .get(&visible[0].1.source)
                    .is_some()
            );
            assert!(!editor.document.thumbnails.embedded.pending());
        });
        app.update(|editor| editor.document.thumbnails.embedded.set_budget(0));
        app.read(|editor| assert_eq!(editor.document.thumbnails.embedded.byte_len(), 0));
    });
}

#[test]
fn jpeg_decode_is_bounded_oriented_and_display_referred_without_upscaling() {
    let normal = decode(jpeg(8, 4, 0)).unwrap().unwrap();
    assert_eq!(normal.size, [8, 4]);
    for pixel in &normal.pixels {
        assert_eq!(*pixel, egui::Color32::from_rgb(127, 127, 127));
    }
    let rotated = decode(jpeg(8, 4, 6)).unwrap().unwrap();
    assert_eq!(rotated.size, [4, 8]);
    let reduced = decode(jpeg(400, 200, 5)).unwrap().unwrap();
    assert_eq!(reduced.size, [128, 256]);
    assert!(decode(jpeg(2049, 1, 0)).unwrap().is_some());
    assert!(decode(jpeg(8193, 1, 0)).is_err());
    assert!(
        decode(crate::raw::EmbeddedThumbnail {
            data: vec![1, 2, 3],
            rgb_dimensions: None,
            flip: 0,
            color_space: 1
        })
        .is_err()
    );
    let mut unknown = jpeg(8, 4, 0);
    unknown.color_space = 65535;
    assert!(decode(unknown).unwrap().is_none());
    assert!(decode(jpeg(8, 4, 9)).unwrap().is_none());
}

#[test]
fn cached_camera_pixels_undo_capture_orientation_without_changing_the_decoded_reference() {
    let upright = image::RgbImage::from_fn(2, 3, |x, y| image::Rgb([(2 * y + x + 1) as u8, 0, 0]));
    for (capture_flip, size, expected_red) in [
        (6, [3, 2], [2, 4, 6, 1, 3, 5]),
        (4, [3, 2], [1, 3, 5, 2, 4, 6]),
    ] {
        let preview = crate::embedded_preview::Preview::srgb_fixture(upright.clone(), capture_flip);
        let image = colour_image(&preview).unwrap();
        assert_eq!(image.size, size);
        assert_eq!(
            image
                .pixels
                .iter()
                .map(|pixel| pixel.r())
                .collect::<Vec<_>>(),
            expected_red
        );
        assert_eq!(preview.rgb, upright);
    }
}

#[test]
fn adobe_rgb_camera_placeholder_is_converted_for_display_instead_of_relabelled() {
    let image = decode(crate::raw::EmbeddedThumbnail {
        data: vec![64, 128, 192],
        rgb_dimensions: Some([1, 1]),
        flip: 0,
        color_space: 2,
    })
    .unwrap()
    .unwrap();
    let pixel = image.pixels[0];
    for (actual, expected) in [pixel.r(), pixel.g(), pixel.b()]
        .into_iter()
        .zip([0, 129, 196])
    {
        assert!(actual.abs_diff(expected) <= 1);
    }
}

#[test]
fn embedded_icc_and_exif_are_honoured_without_camera_inversion() {
    use image::ImageEncoder;
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 95);
    let icc = lcms2::Profile::new_srgb().icc().unwrap();
    encoder.set_icc_profile(icc).unwrap();
    // Little-endian TIFF IFD with explicit EXIF orientation 1: overrides the native fallback flip.
    encoder
        .set_exif_metadata(vec![
            b'I', b'I', 42, 0, 8, 0, 0, 0, 1, 0, 0x12, 1, 3, 0, 1, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0,
        ])
        .unwrap();
    encoder
        .encode(&[127; 8 * 4 * 3], 8, 4, image::ExtendedColorType::Rgb8)
        .unwrap();
    let image = decode(crate::raw::EmbeddedThumbnail {
        data: bytes,
        rgb_dimensions: None,
        flip: 6,
        color_space: 65535,
    })
    .unwrap()
    .unwrap();
    assert_eq!(image.size, [8, 4]);
    assert_eq!(image.pixels[0], egui::Color32::from_rgb(127, 127, 127));
}

fn state() -> EmbeddedPreviews {
    EmbeddedPreviews::new()
}

fn wanted(document: &Document, index: usize) -> (usize, ImageKey, PathBuf) {
    let id = document.project.order[index];
    (index, key(document, id), document.source_path(id).unwrap())
}

fn complete(
    previews: &mut EmbeddedPreviews,
    (request, identity): (Request, Arc<AtomicBool>),
    document: &crate::editor::document_scope::DocumentScope,
    context: &egui::Context,
    available: bool,
) {
    assert!(previews.complete(
        Finished {
            identity,
            key: request.key,
            image: Completion::Image(Ok(
                available.then(|| egui::ColorImage::filled([2, 1], egui::Color32::RED))
            )),
        },
        document,
        context,
    ));
}

#[test]
fn visible_jpeg_pass_keeps_recent_navigation_feedback_until_budget_pressure() {
    let document: crate::editor::document_scope::DocumentScope = fixture().into();
    let context = egui::Context::default();
    let mut previews = state();
    let wanted = vec![wanted(&document, 0), wanted(&document, 1)];
    previews.request_visible(&wanted);
    let first = previews
        .begin(
            &document.state,
            Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
            &document.initialization,
        )
        .unwrap();
    previews.request_visible(&wanted);
    assert!(
        previews
            .begin(
                &document.state,
                Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
                &document.initialization
            )
            .is_none(),
        "only one current JPEG demand"
    );
    complete(&mut previews, first, &document, &context, true);
    assert!(previews.get(&wanted[0].1.source).is_some());
    let second = previews
        .begin(
            &document.state,
            Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
            &document.initialization,
        )
        .unwrap();
    complete(&mut previews, second, &document, &context, true);
    assert!(previews.get(&wanted[1].1.source).is_some());
    previews.request_visible(&wanted[1..]);
    assert!(previews.get(&wanted[0].1.source).is_some());
    previews.set_budget(0);
    assert!(previews.get(&wanted[0].1.source).is_none());
    assert!(
        previews.get(&wanted[1].1.source).is_some(),
        "visible feedback survives zero optional retention"
    );
    previews.request_visible(&[]);
    assert_eq!(previews.byte_len(), 0);
}

#[test]
fn camera_feedback_for_a_36_shot_roll_survives_scrolling_and_shares_the_image_budget() {
    let mut document: crate::editor::document_scope::DocumentScope = fixture().into();
    document.project.order.truncate(36);
    let context = egui::Context::default();
    let mut thumbnails = Thumbnails {
        embedded: state(),
        ..Default::default()
    };
    for index in 0..36 {
        let wanted = vec![wanted(&document, index)];
        thumbnails.embedded.request_visible(&wanted);
        let (request, identity) = thumbnails
            .embedded
            .begin(
                &document.state,
                Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
                &document.initialization,
            )
            .unwrap();
        assert!(thumbnails.embedded.complete(
            Finished {
                identity,
                key: request.key,
                image: Completion::Image(Ok(Some(egui::ColorImage::filled(
                    [256, 256],
                    egui::Color32::RED,
                )))),
            },
            &document,
            &context,
        ));
        thumbnails.apply_test_budgets(thumbnails.budgets);
    }
    for index in (0..36).rev().chain(0..36) {
        let wanted = vec![wanted(&document, index)];
        thumbnails.embedded.request_visible(&wanted);
        assert!(thumbnails.embedded.get(&wanted[0].1.source).is_some());
        assert!(
            thumbnails
                .embedded
                .begin(
                    &document.state,
                    Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
                    &document.initialization
                )
                .is_none(),
            "warm scrolling must not extract JPEGs again"
        );
    }
    let retained = thumbnails.embedded.byte_len();
    assert!(
        retained >= 36 * 256 * 256 * 4,
        "charge actual texture pixels"
    );
    assert!(
        !thumbnails
            .processed
            .cache
            .can_retain(thumbnails.budgets.images - retained + 1),
        "camera and processed textures must not each spend the full image allowance"
    );
    thumbnails.set_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 0,
    });
    assert_eq!(
        thumbnails
            .embedded
            .entries
            .iter()
            .filter(|(_, image)| image.texture().is_some())
            .count(),
        1,
        "only visible feedback survives zero retention"
    );
    thumbnails.embedded = thumbnails.embedded.for_document();
    assert!(
        thumbnails.embedded.entries.is_empty(),
        "replacement document must release JPEG ownership"
    );
}

#[test]
fn missing_cancelled_and_stopped_preview_proposals_do_not_retry_or_add_pending_demand() {
    let mut document: crate::editor::document_scope::DocumentScope = fixture().into();
    document.project.order.truncate(1);
    let context = egui::Context::default();
    let wanted = vec![wanted(&document, 0)];
    let mut previews = state();
    previews.request_visible(&wanted);
    let request = previews
        .begin(
            &document.state,
            Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
            &document.initialization,
        )
        .unwrap();
    complete(&mut previews, request, &document, &context, false);
    previews.request_visible(&wanted);
    assert!(
        previews
            .begin(
                &document.state,
                Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
                &document.initialization
            )
            .is_none(),
        "missing preview does not loop on each frame"
    );
    previews.entries.clear();
    previews.request_visible(&wanted);
    let request = previews
        .begin(
            &document.state,
            Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
            &document.initialization,
        )
        .unwrap();
    previews.cancel();
    assert!(previews.pending());
    assert!(
        previews
            .begin(
                &document.state,
                Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
                &document.initialization
            )
            .is_none(),
        "cancellation cannot add another pending demand"
    );
    complete(&mut previews, request, &document, &context, true);
    assert!(previews.entries.is_empty());
    previews.request_visible(&wanted);
    let request = previews
        .begin(
            &document.state,
            Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
            &document.initialization,
        )
        .unwrap();
    let (request, identity) = request;
    let key = request.key.clone();
    assert!(previews.complete(
        Finished {
            identity,
            key: request.key,
            image: Completion::Stopped
        },
        &document,
        &context,
    ));
    assert!(!previews.pending());
    assert!(!previews.enabled);
    assert_eq!(previews.entries[0].0, key);
}

#[test]
fn critical_pressure_cancels_jpeg_installation_but_preserves_visible_textures() {
    let document: crate::editor::document_scope::DocumentScope = fixture().into();
    let context = egui::Context::default();
    let wanted = vec![wanted(&document, 0), wanted(&document, 1)];
    let previews = state();
    let mut thumbnails = Thumbnails {
        embedded: previews,
        ..Default::default()
    };
    thumbnails.embedded.entries.push((
        wanted[0].1.source.clone(),
        CameraImage::Ready(context.load_texture(
            "visible-camera",
            egui::ColorImage::filled([2, 1], egui::Color32::RED),
            egui::TextureOptions::LINEAR,
        )),
    ));
    thumbnails.embedded.request_visible(&wanted);
    let request = thumbnails
        .embedded
        .begin(
            &document.state,
            Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
            &document.initialization,
        )
        .unwrap();
    thumbnails.apply_test_budgets(memory::CacheBudgets {
        images: 0,
        sources: 0,
        pressure: memory::Pressure::Critical,
    });
    complete(&mut thumbnails.embedded, request, &document, &context, true);
    thumbnails.embedded.request_visible(&wanted);
    assert!(thumbnails.embedded.get(&wanted[0].1.source).is_some());
    assert!(thumbnails.embedded.get(&wanted[1].1.source).is_none());
    assert!(!thumbnails.embedded.pending());
}

#[test]
fn retired_document_source_and_development_reject_previews() {
    let context = egui::Context::default();
    for stale in ["document", "source", "development", "cancel"] {
        let mut document: crate::editor::document_scope::DocumentScope = fixture().into();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("photo.ARW");
        std::fs::write(&path, b"initial").unwrap();
        let id = document.project.order[0];
        document.project.source_mut(id).unwrap().path = path.clone();
        document.capture_source_files().unwrap();
        let wanted = vec![wanted(&document, 0)];
        let mut previews = state();
        previews.request_visible(&wanted);
        let request = previews
            .begin(
                &document.state,
                Some(crate::source::SourceLoader::new().provider(Some(document.cache.clone()))),
                &document.initialization,
            )
            .unwrap();
        match stale {
            "document" => document = Document::default().into(),
            "source" => document.project.remove_from_filmstrip(id).unwrap(),
            "development" => document.project.development_mut().unwrap().white_balance[0] = 2.,
            "cancel" => previews.cancel(),
            _ => unreachable!(),
        }
        complete(&mut previews, request, &document, &context, true);
        assert!(!previews.pending());
        assert!(previews.entries.is_empty(), "{stale} must not install");
    }
}

#[test]
fn a_replacement_rejects_completion_even_when_requesting_the_same_source() {
    let document: crate::editor::document_scope::DocumentScope = fixture().into();
    let context = egui::Context::default();
    let mut original = state();
    let (request, identity) = original
        .begin(&document.state, None, &document.initialization)
        .unwrap();
    let mut replacement = original.for_document();
    drop(original);
    let successor = replacement
        .begin(&document.state, None, &document.initialization)
        .unwrap();
    assert_eq!(request.key, successor.0.key);

    assert!(!replacement.complete(
        Finished {
            identity,
            key: request.key,
            image: Completion::Stopped
        },
        &document,
        &context,
    ));
    assert!(replacement.pending());
    assert!(replacement.enabled);
    assert!(replacement.entries.is_empty());
    complete(&mut replacement, successor, &document, &context, true);
    assert!(replacement.get(&wanted(&document, 0).1.source).is_some());
}

#[test]
fn camera_images_and_badges_fit_polished_wells_and_clip_without_squeezing_or_hiding_filenames() {
    let mut edges = [false; 2];
    for height in [52., 80., 140., 240.] {
        for scale in [1., 2.] {
            for width in [700., 1100.] {
                let mut editor = crate::editor::tests::fixture();
                *editor.document = fixture();
                editor.set_test_busy(true);
                editor.preferences.filmstrip_height = height;
                let before = editor.document.state.project.clone();
                let context = egui::Context::default();
                context.set_pixels_per_point(scale);
                let textures: Vec<_> = editor
                    .document
                    .project
                    .order
                    .iter()
                    .enumerate()
                    .map(|(index, id)| {
                        let dimensions = [[160, 120], [120, 160], [160, 32]][index % 3];
                        (
                            key(&editor.document, *id).source,
                            context.load_texture(
                                "camera-layout",
                                egui::ColorImage::filled(dimensions, egui::Color32::RED),
                                egui::TextureOptions::LINEAR,
                            ),
                        )
                    })
                    .collect();
                let mut frame = |time: f64, scroll: f32| {
                    editor.document.thumbnails.embedded.entries = textures
                        .iter()
                        .map(|(key, texture)| (key.clone(), CameraImage::Ready(texture.clone())))
                        .collect();
                    let mut output = context.run_ui(
                        egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(
                                egui::Pos2::ZERO,
                                egui::vec2(width, 800.),
                            )),
                            time: Some(time),
                            events: vec![
                                egui::Event::PointerMoved(egui::pos2(256., 800. - height * 0.5)),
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
                };
                let mut output = frame(0., 0.);
                for step in 1..3 {
                    output = frame(f64::from(step) / 60., 0.);
                }
                let shift = output
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Mesh(mesh)
                            if textures
                                .iter()
                                .any(|(_, texture)| texture.id() == mesh.texture_id) =>
                        {
                            Some(mesh.calc_bounds().center().x - shape.clip_rect.left())
                        }
                        _ => None,
                    })
                    .unwrap();
                for step in 3..40 {
                    output = frame(f64::from(step) / 60., if step == 3 { -shift } else { 0. });
                }
                let wells: Vec<_> = output
                    .shapes
                    .iter()
                    .filter_map(|shape| {
                        let egui::Shape::Rect(rect) = &shape.shape else {
                            return None;
                        };
                        if rect.stroke.width != 0. {
                            return None;
                        }
                        let inside_card = output.shapes.iter().any(|shape| match &shape.shape {
                            egui::Shape::Rect(card) => {
                                card.stroke.width > 0. && card.rect.contains_rect(rect.rect)
                            }
                            _ => false,
                        });
                        let contains_camera_image = output.shapes.iter().any(|shape| {
                            let egui::Shape::Mesh(mesh) = &shape.shape else {
                                return false;
                            };
                            textures
                                .iter()
                                .any(|(_, texture)| texture.id() == mesh.texture_id)
                                && rect.rect.expand(0.5).contains_rect(mesh.calc_bounds())
                        });
                        (inside_card && contains_camera_image).then_some(rect.rect)
                    })
                    .collect();
                let mut images = 0;
                let mut badges = 0;
                let mut captions = 0;
                for shape in &output.shapes {
                    match &shape.shape {
                        egui::Shape::Mesh(mesh) => {
                            let Some((_, texture)) = textures
                                .iter()
                                .find(|(_, texture)| texture.id() == mesh.texture_id)
                            else {
                                continue;
                            };
                            let rect = mesh.calc_bounds();
                            let well = wells
                                .iter()
                                .find(|well| well.expand(0.5).contains_rect(rect))
                                .unwrap();
                            assert!((rect.center() - well.center()).length() < 0.01);
                            let dimensions = texture.size_vec2();
                            assert!(
                                (rect.aspect_ratio() - dimensions.x / dimensions.y).abs() < 0.001
                            );
                            assert!(well.expand(0.5).contains_rect(shape.clip_rect));
                            for vertex in &mesh.vertices {
                                let expected = (vertex.pos - rect.min) / rect.size();
                                assert!((vertex.uv.to_vec2() - expected).length() < 1e-5);
                            }
                            if rect.intersect(shape.clip_rect).is_positive() {
                                edges[0] |= rect.left() < shape.clip_rect.left();
                                edges[1] |= rect.right() > shape.clip_rect.right();
                            }
                            images += 1;
                        }
                        egui::Shape::Text(text) if text.galley.job.text.starts_with("Camera") => {
                            let bounds = text.galley.rect.translate(text.pos.to_vec2());
                            let well = wells
                                .iter()
                                .find(|well| well.expand(0.5).contains_rect(bounds))
                                .unwrap();
                            assert!(well.expand(0.5).contains_rect(shape.clip_rect));
                            assert!(matches!(
                                text.galley.job.text.as_str(),
                                "Camera" | "Camera preview"
                            ));
                            badges += 1;
                        }
                        egui::Shape::Text(text) if text.galley.job.text.starts_with("photo-") => {
                            assert_eq!(text.galley.rows.len(), 1);
                            assert!(text.galley.job.text.ends_with(".ARW"));
                            captions += 1;
                        }
                        _ => {}
                    }
                }
                assert!(images > 0);
                assert_eq!(badges, images);
                assert_eq!(captions, wells.len());
                assert_eq!(editor.preferences.filmstrip_height, height);
                assert_eq!(editor.document.state.project, before);
                assert!(
                    editor.document.visit.canvas.ready.is_none()
                        && editor.document.visit.pending_preview.is_none()
                );
            }
        }
    }
    assert_eq!(
        edges,
        [true, true],
        "exercise JPEG clipping at both scroll edges"
    );
}

#[test]
fn sufficient_camera_preview_and_developed_card_have_matching_display_size() {
    let camera = decode(jpeg(1616, 1080, 0)).unwrap().unwrap();
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let developed = Arc::new(
        pollster::block_on(CameraCalculation::new(
            &device,
            &queue,
            [256, 171],
            &vec![[1000, 2000, 3000, 0]; 256 * 171],
            glam::DMat3::IDENTITY,
            None,
            OutputTarget::DisplayP3,
        ))
        .unwrap(),
    );
    for height in [52., 140., 240.] {
        for scale in [1., 2.] {
            let mut editor = Editor::state();
            editor.presentation = Ok(pollster::block_on(Presentation::new(&device)).unwrap());
            *editor.document = fixture();
            editor.document.state.project.order.truncate(1);
            editor.preferences.filmstrip_height = height;
            editor.set_test_busy(true);
            let key = key(&editor.document, editor.document.state.project.order[0]);
            let context = egui::Context::default();
            context.set_pixels_per_point(scale);
            let texture = context.load_texture(
                "sufficient camera preview",
                camera.clone(),
                egui::TextureOptions::LINEAR,
            );
            editor
                .document
                .thumbnails
                .embedded
                .entries
                .push((key.source.clone(), CameraImage::Ready(texture.clone())));
            let frame = |editor: &mut Editor| {
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1100., 800.),
                        )),
                        ..Default::default()
                    },
                    |ui| editor.filmstrip(ui, &crate::application::UiContext::render_only()),
                );
                output.textures_delta.clear();
                output
            };
            frame(&mut editor);
            let before = frame(&mut editor);
            let camera_rect = before
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(mesh) if mesh.texture_id == texture.id() => {
                        Some(mesh.calc_bounds())
                    }
                    _ => None,
                })
                .unwrap();
            editor.document.thumbnails.processed.gpu = Some(ThumbnailGpu::fixture(
                &device,
                &queue,
                &crate::editor::display::DisplayFixture::for_device(&device),
            ));
            editor
                .document
                .thumbnails
                .processed
                .cache
                .insert(key, Ok(Product::camera(developed.clone())));
            let after = frame(&mut editor);
            let developed_rect = after
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Callback(callback) => Some(callback.rect),
                    _ => None,
                })
                .unwrap();
            // The JPEG's 1616:1080 aspect and integer proxy resizing differ slightly
            // from the source's 3:2 inset. Their fitted edges should still agree to a pixel.
            for (before, after) in [
                (camera_rect.left(), developed_rect.left()),
                (camera_rect.top(), developed_rect.top()),
                (camera_rect.right(), developed_rect.right()),
                (camera_rect.bottom(), developed_rect.bottom()),
            ] {
                assert!(
                    (before - after).abs() * scale <= 1.,
                    "replacement changed thumbnail size: {camera_rect:?} -> {developed_rect:?}"
                );
            }
        }
    }
}

#[test]
fn filmstrip_camera_preview_replaces_loading_only_and_cannot_become_selected_ready() {
    let mut editor = Editor::state();
    *editor.document = fixture();
    editor.document.visit.current_source = Some(editor.document.state.project.order[0]);
    let original = editor.document.state.project.clone();
    let context = egui::Context::default();
    context.enable_accesskit();
    let image_key = key(&editor.document, editor.document.state.project.order[0]);
    editor.document.thumbnails.embedded.entries.push((
        image_key.source.clone(),
        CameraImage::Ready(context.load_texture(
            "test-camera",
            egui::ColorImage::filled([8, 4], egui::Color32::RED),
            egui::TextureOptions::LINEAR,
        )),
    ));
    let frame = |editor: &mut Editor| {
        let mut output = context.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 800.),
                )),
                ..Default::default()
            },
            |ui| editor.filmstrip(ui, &crate::application::UiContext::render_only()),
        );
        output.textures_delta.clear();
        let name = editor
            .document
            .project
            .source(editor.document.visit.current_source.unwrap())
            .unwrap()
            .path
            .file_name()
            .unwrap()
            .to_string_lossy();
        let selected = output
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(name.as_ref()))
            .unwrap();
        assert_eq!(selected.1.toggled(), Some(egui::accesskit::Toggled::True));
        let bounds = selected.1.bounds().unwrap();
        assert!(
            !output
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .any(|(_, node)| {
                    node.label() == Some("Photo updating")
                        && node.bounds().is_some_and(|marker| {
                            marker.x0 >= bounds.x0
                                && marker.x1 <= bounds.x1
                                && marker.y0 >= bounds.y0
                                && marker.y1 <= bounds.y1
                        })
                }),
            "available camera feedback does not need a loading icon"
        );
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Rect(rect)
                if f64::from(rect.rect.left()) == bounds.x0
                    && f64::from(rect.rect.top()) == bounds.y0
                    && f64::from(rect.rect.right()) == bounds.x1
                    && f64::from(rect.rect.bottom()) == bounds.y1
                    && rect.stroke.width > 0.
                    && rect.stroke.color == context.style_of(egui::Theme::Dark).visuals.selection.stroke.color)));
        output
            .shapes
            .into_iter()
            .filter_map(|shape| match shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert!(
        frame(&mut editor)
            .iter()
            .any(|label| label == "Camera preview")
    );
    assert!(
        editor.document.visit.canvas.ready.is_none()
            && editor.document.visit.pending_preview.is_none()
    );
    assert_eq!(editor.document.thumbnails.sources.proxy_count(), 0);
    assert_eq!(editor.document.state.project, original);
    editor.set_dmin(Some(glam::DVec3::splat(0.5)));
    editor.set_dmax(Some(glam::DVec3::splat(0.02)));
    editor.document.source = false;
    editor.document.project.roll.exposure = 2.;
    editor
        .document
        .project
        .source_mut(image_key.source.id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap()
        .layers[0]
        .adjustment
        .photo = AdjustmentLayerSettings {
        contrast: 1.2,
        pivot: 0.25,
        contrast_colour_mix: 0.5,
        saturation: 1.3,
        vibrance: 0.5,
        ..AdjustmentLayerSettings::default()
    };
    assert!(editor.calibration().is_some());
    assert!(
        frame(&mut editor)
            .iter()
            .any(|label| label == "Camera preview")
    );
    assert_eq!(
        editor
            .document
            .thumbnails
            .embedded
            .get(&image_key.source)
            .unwrap()
            .size(),
        [8, 4]
    );
    assert!(
        editor.document.visit.canvas.ready.is_none()
            && editor.document.visit.pending_preview.is_none()
    );
    editor
        .document
        .thumbnails
        .sources
        .publish_proxy(
            image_key.source.store_key().unwrap(),
            Arc::new(Proxy {
                identity: None,
                width: 8,
                height: 4,
                pixels: vec![[1000., 2000., 3000., 0.]; 32].into(),
                matrix: glam::DMat3::IDENTITY,
            }),
        )
        .unwrap();
    assert!(
        frame(&mut editor)
            .iter()
            .any(|label| label == "Camera preview"),
        "keep the camera image until the GPU thumbnail, not just its CPU proxy, is ready"
    );
    let proper = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        CameraCalculation::new(
            &device,
            &queue,
            [8, 4],
            &[[1000, 2000, 3000, 0]; 32],
            glam::DMat3::IDENTITY,
            None,
            editor.document.target(),
        )
        .await
        .unwrap()
    });
    let image_key = key(&editor.document, editor.document.state.project.order[0]);
    editor
        .document
        .thumbnails
        .processed
        .cache
        .insert(image_key.clone(), Ok(Product::camera(Arc::new(proper))));
    assert!(
        !frame(&mut editor)
            .iter()
            .any(|label| label == "Camera preview")
    );
    assert!(
        editor
            .document
            .thumbnails
            .embedded
            .get(&image_key.source)
            .is_some()
    );
    assert!(
        editor.document.visit.canvas.ready.is_none()
            && editor.document.visit.pending_preview.is_none()
    );
    editor
        .document
        .thumbnails
        .processed
        .cache
        .insert(image_key.clone(), Err("authoritative RAW failure".into()));
    assert!(
        !frame(&mut editor)
            .iter()
            .any(|label| label == "Camera preview")
    );
    assert!(
        editor
            .document
            .thumbnails
            .embedded
            .get(&image_key.source)
            .is_some()
    );
}
