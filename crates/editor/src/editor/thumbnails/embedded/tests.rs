use super::super::tests::{fixture, key};
use super::*;

#[test]
fn cold_authored_dng_preview_installs_and_releases_the_visible_placeholder_without_paint() {
    let path = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/preview.dng");
    let mut document = Document::default();
    document.register(Source::new(path)).unwrap();
    let visible = vec![wanted(&document, 0)];
    assert!(visible[0].1.source.store_key().is_none());
    let context = egui::Context::default();
    let mut editor = crate::editor::tests::fixture();
    editor.document = editor.document.replacement(document);
    editor.document.thumbnails.embedded = EmbeddedPreviews::new();
    editor.document.thumbnails.backend = Some(crate::source::SourceLoader::new().provider(None));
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

fn state() -> EmbeddedPreviews {
    EmbeddedPreviews::new()
}

fn wanted(document: &Document, index: usize) -> (usize, ImageKey, PathBuf) {
    let id = document.project.sources[index].id;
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
    document.project.sources.truncate(36);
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
    document.project.sources.truncate(1);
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
        let id = document.project.sources[0].id;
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
            "development" => document.project.input = crate::processing::InputSettings::Digital {},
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
                    .source_ids()
                    .enumerate()
                    .map(|(index, id)| {
                        let dimensions = [[160, 120], [120, 160], [160, 32]][index % 3];
                        (
                            key(&editor.document, id).source,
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
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95)
        .encode(
            &vec![127; 1616 * 1080 * 3],
            1616,
            1080,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    let base = crate::raw_fixture::bayer_dng();
    let raw = crate::preview_fixture::append(base.path(), [1616, 1080], &jpeg, false, Some(2));
    let (record, _) = crate::photo_acquisition::open_source(
        raw.path(),
        crate::source::DevelopmentRequest::new(crate::source::DevelopmentWhiteBalance::Unity),
    )
    .unwrap();
    let provider = crate::source::SourceLoader::new().provider(None);
    let native_key = crate::source::SourceKey::new(raw.path(), &record.development);
    let preview = pollster::block_on(provider.load_preview(native_key))
        .unwrap()
        .unwrap();
    let camera = colour_image(&preview).unwrap();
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
            editor.document.state.project.sources.truncate(1);
            editor.preferences.filmstrip_height = height;
            editor.set_test_busy(true);
            let key = key(
                &editor.document,
                editor.document.state.project.sources[0].id,
            );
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
            editor.document.thumbnails.processed.gpu = Some(thumbnail_renderer(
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
fn visible_cards_keep_the_grade_through_framing_target_and_correction_changes() {
    use crate::application::test_support::with_application;

    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let id = editor.document.project.sources[0].id;
    let services = editor.source_services.as_ref().unwrap();
    editor.document.thumbnails =
        Thumbnails::without_disk_for_source(services).with_sources(editor.document.cache.clone());
    editor.memory_pressure = memory::Pressure::Normal;
    editor.set_cache_limits(cache_limits::CacheLimits {
        cpu_bytes: 32 << 20,
        gpu_bytes: 32 << 20,
    });

    let context = egui::Context::default();
    let camera = context.load_texture(
        "test-camera",
        egui::ColorImage::filled([8, 4], egui::Color32::RED),
        egui::TextureOptions::LINEAR,
    );
    let accepted = key(&editor.document, id);
    editor
        .document
        .thumbnails
        .embedded
        .entries
        .push((accepted.source.clone(), CameraImage::Ready(camera.clone())));

    with_application(editor, |app| {
        let frame = |app: &crate::application::test_support::TestApplication<'_, Editor>| {
            let mut output = app.enter(|editor, cx| {
                context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1100., 800.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        let filmstrip = editor.show_filmstrip(ui, cx);
                        let mut lightbox = editor.show_lightbox(ui, cx);
                        lightbox.append(filmstrip);
                        lightbox.publish_demand(editor, &context, cx);
                    },
                )
            });
            output.textures_delta.clear();
            let is_camera = |shape: &egui::epaint::ClippedShape| matches!(&shape.shape, egui::Shape::Mesh(mesh) if mesh.texture_id == camera.id());
            let camera_count = output
                .shapes
                .iter()
                .filter(|shape| is_camera(shape))
                .count();
            let graded = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Callback(callback) => Some(callback.rect),
                    _ => None,
                })
                .collect::<Vec<_>>();
            (camera_count, graded)
        };
        let (camera_count, processed) = frame(app);
        assert_eq!(camera_count, 2, "both cards use the camera when cold");
        assert!(processed.is_empty());

        let ready = |editor: &Editor| {
            editor
                .document
                .thumbnails
                .ready_count(&editor.document, accepted.target)
                == 1
        };
        app.run_until(Duration::from_secs(30), ready);
        app.update(|editor| {
            let map = Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    editor.document.fixture_area(id),
                    [2, 2],
                    vec![DVec3::splat(1.05); 4],
                )
                .unwrap(),
            );
            *editor.document.project.input.flat_field_mut().unwrap() = Some(
                crate::flat_field::FlatFieldSettings::new("reference.dng", map),
            );
            editor.set_dmin(Some(DVec3::splat(0.8)));
            assert!(editor.correction().pending());
        });
        let (camera_count, processed) = frame(app);
        assert_eq!(
            camera_count, 2,
            "a waiting inspection cannot displace the JPEG"
        );
        assert!(processed.is_empty());

        let correction = app.read(Editor::correction);
        app.run_until(Duration::from_secs(30), |_| !correction.pending());
        let (camera_count, processed) = frame(app);
        assert_eq!(
            camera_count, 0,
            "developed inspection beats JPEG while the first grade prepares"
        );
        assert_eq!(processed.len(), 2);

        app.run_until(Duration::from_secs(30), ready);
        let (camera_count, graded) = frame(app);
        assert_eq!(camera_count, 0);
        assert_eq!(graded.len(), 2);

        let (commands, _requests) = mpsc::channel();
        app.update(|editor| {
            let thumbnails = &mut editor.document.thumbnails;
            assert!(thumbnails.embedded.get(&accepted.source).is_some());
            thumbnails.processed.services = Some(Services::Controlled(commands));
            editor.document.project.source_mut(id).unwrap().crop = Some(crate::crop::Crop {
                center: [128., 96.],
                size: [64, 112],
                angle: 0.,
            });
        });
        let assert_previous =
            |app: &crate::application::test_support::TestApplication<'_, Editor>| {
                let (camera_count, graded) = frame(app);
                assert_eq!(camera_count, 0, "a compatible grade beats a cached JPEG");
                assert_eq!(
                    graded.len(),
                    2,
                    "Filmstrip and Lightbox both draw the grade"
                );
                assert!(
                    graded.iter().all(|rect| rect.height() > rect.width()),
                    "the previous landscape grade uses the new portrait framing"
                );
            };
        assert_previous(app);

        app.update(|editor| editor.document.set_target(OutputTarget::Srgb));
        assert_previous(app);

        app.update(|editor| {
            let area = editor.document.fixture_area(id);
            let map = Arc::new(
                crate::flat_field::FlatField::from_nodes(area, [2, 2], vec![DVec3::splat(1.1); 4])
                    .unwrap(),
            );
            *editor.document.project.input.flat_field_mut().unwrap() = Some(
                crate::flat_field::FlatFieldSettings::new("reference.dng", map),
            );
        });
        assert_previous(app);

        app.update(|editor| {
            editor.set_cache_limits(cache_limits::CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: 0,
            })
        });
        assert_previous(app);
    });
}

#[test]
fn filmstrip_camera_preview_replaces_loading_only_and_cannot_become_selected_ready() {
    let mut editor = Editor::state();
    *editor.document = fixture();
    editor.document.visit.current_source = Some(editor.document.state.project.sources[0].id);
    let original = editor.document.state.project.clone();
    let context = egui::Context::default();
    context.enable_accesskit();
    let image_key = key(
        &editor.document,
        editor.document.state.project.sources[0].id,
    );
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
    let native_key = image_key.source.store_key().unwrap();
    assert!(
        editor
            .document
            .thumbnails
            .sources
            .get_proxy(&native_key)
            .is_none()
    );
    assert_eq!(editor.document.state.project, original);
    editor.set_dmin(Some(glam::DVec3::splat(0.5)));
    editor.document.source = false;
    editor
        .document
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 2.;
    let layers = editor
        .document
        .project
        .source_mut(image_key.source.id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| {
            layer.grade = GradeSettings {
                tone: crate::grade::ToneSettings {
                    contrast: 1.2,
                    pivot: 0.25,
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
            Arc::new(
                Proxy::from_cached(
                    [8, 4],
                    vec![[1000., 2000., 3000., 0.]; 32],
                    glam::DMat3::IDENTITY,
                )
                .unwrap(),
            ),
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
    let image_key = key(
        &editor.document,
        editor.document.state.project.sources[0].id,
    );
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
