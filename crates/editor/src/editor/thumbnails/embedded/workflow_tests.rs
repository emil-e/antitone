use super::super::tests::key;
use super::*;
use crate::application::test_support::with_application;

fn authored_preview_path() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/preview.dng")
}

fn document(count: usize) -> (Document, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let fixture = authored_preview_path();
    let paths: Vec<_> = (0..count)
        .map(|index| {
            let path = directory.path().join(format!("preview-{index}.dng"));
            std::fs::copy(&fixture, &path).unwrap();
            path
        })
        .collect();
    let mut document = Document::default();
    document.import(&paths).unwrap();
    (document, directory)
}

fn wanted(document: &Document) -> Vec<ThumbnailSourceKey> {
    document
        .project
        .photo_ids()
        .map(|id| key(document, id).source)
        .collect()
}

fn editor(document: Document, controlled_load: Option<mpsc::Sender<Work>>) -> Editor {
    let mut editor = crate::editor::tests::fixture();
    editor.document = editor.replacement(document);
    editor.thumbnail_images_mut().embedded = EmbeddedPreviews::new();
    editor.thumbnail_images_mut().embedded.controlled_load = controlled_load;
    editor.memory_pressure = memory::Pressure::Normal;
    editor.apply_cache_budgets();
    editor
        .thumbnail_images_mut()
        .set_backend(crate::capture::CaptureLoader::new().provider(None));
    editor
}

fn request(editor: &mut Editor, cx: &UiContext<'_, Editor>, context: &egui::Context) {
    let visible = wanted(&editor.document.accepted());
    request_visible(editor, &visible, context, cx);
}

pub(super) fn request_visible(
    editor: &mut Editor,
    visible: &[ThumbnailSourceKey],
    context: &egui::Context,
    cx: &UiContext<'_, Editor>,
) {
    editor
        .thumbnail_images_mut()
        .embedded
        .request_visible(visible.to_vec());
    editor
        .document
        .thumbnails
        .start_embedded(context, &cx.executor());
}

fn controlled() -> (mpsc::Sender<Work>, mpsc::Receiver<Work>) {
    mpsc::channel()
}

fn finish(work: Work) {
    if let Completion::Image(image) = pollster::block_on(load_preview(work.request, work.cancelled))
    {
        let _ = work.reply.send(image);
    }
}

#[test]
fn visible_authored_previews_advance_and_install_without_another_paint() {
    let (document, _directory) = document(2);
    let editing = editing::session::Editing::new(document).unwrap();
    let document = editing.accepted();
    let mut images = ThumbnailImages {
        embedded: EmbeddedPreviews::new(),
        ..Default::default()
    };
    let loader = crate::capture::CaptureLoader::new();
    images.set_backend(loader.provider(None));
    let thumbnails = Thumbnails::new(editing.reader(), images);
    let context = egui::Context::default();
    let correction = correction::State::default();
    with_application((), |app| {
        let executor = app.access().executor();
        let pass = || {
            thumbnails.pass(
                Preview::default(),
                &Default::default(),
                View {
                    active: None,
                    viewing: Default::default(),
                    correction: correction.handle(None),
                },
                &context,
                executor.clone(),
            )
        };
        {
            let mut view = pass();
            for photo in &document.project.photos {
                assert!(view.lookup(photo).camera_preview.is_none());
            }
        }
        app.run_until(Duration::from_secs(5), |_| {
            !thumbnails.images.borrow().embedded.pending()
        });
        let mut view = pass();
        for photo in &document.project.photos {
            let placeholder = view.lookup(photo).camera_preview.unwrap();
            assert_eq!(placeholder.texture.size(), [8, 16]);
        }
    });
    loader.close();
}

#[test]
fn authored_preview_installs_on_source_axes_before_project_orientation_is_known() {
    let mut document = Document::default();
    let path = authored_preview_path();
    let id = document
        .register(Photo::from_capture(path.clone()))
        .unwrap();
    let header = crate::raw::capture::inspect(&path).unwrap();
    document.record_info(id, crate::capture::CaptureInfo::from(&header));
    let editor = editor(document, None);
    let context = egui::Context::default();

    with_application(editor, |app| {
        let without_orientation = |editor: &Editor| {
            let document = editor.document.accepted();
            assert!(document.known_info(id).is_ok());
            let source = document.project.photo(id).unwrap();
            assert!(source.orientation.is_none());
            assert!(document.photo_facts(source).initial_orientation().is_none());
        };
        app.read(without_orientation);
        app.enter(|editor, cx| request(editor, cx, &context));
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.thumbnail_images().embedded.pending()
        });
        let texture = app.read(|editor| {
            without_orientation(editor);
            let key = key(&editor.document.accepted(), id);
            editor
                .thumbnail_images()
                .embedded
                .get(&key.source)
                .expect("a camera preview doesn't need project orientation")
                .id()
        });

        let mut output = context.run_ui(Default::default(), |_| {});
        let deltas = output.textures_delta.set.remove(&texture);
        output.textures_delta.clear();
        let deltas = deltas.expect("the worker uploads the authored preview");
        let egui::ImageData::Color(image) = &deltas[0].image;
        assert_eq!(image.size, [8, 16]);
        // The authored landscape JPEG has equal-width neutral blocks at 64 and 192.
        // Its EXIF pose maps them to top and bottom on the source axes.
        assert_eq!(image.pixels[4 * 8 + 4], egui::Color32::from_gray(64));
        assert_eq!(image.pixels[12 * 8 + 4], egui::Color32::from_gray(192));
    });
}

#[test]
fn cached_camera_previews_follow_roll_turn_and_per_photo_flip_in_both_roll_views() {
    let (document, _directory) = document(2);
    let [first, second] = document.project.photo_ids().collect::<Vec<_>>()[..] else {
        unreachable!("two preview fixtures")
    };
    let editor = editor(document, None);
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|editor, cx| request(editor, cx, &context));
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.thumbnail_images().embedded.pending()
        });
        let textures = app.read(|editor| {
            [first, second].map(|id| {
                let document = editor.document.accepted();
                let source = document.project.photo(id).unwrap();
                assert!(source.orientation.unwrap_or_default().is_identity());
                let images = editor.thumbnail_images();
                let texture = images
                    .embedded
                    .get(&key(&editor.document.accepted(), id).source)
                    .unwrap();
                assert_eq!(texture.size(), [8, 16]);
                texture.id()
            })
        });
        app.update(|editor| editor.set_view_mode(super::super::super::viewer_ui::Mode::Lightbox));

        let paint = |app: &mut crate::application::test_support::TestApplication<'_, Editor>| {
            let mut output = app.enter(|editor, cx| {
                context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1100., 800.),
                        )),
                        ..Default::default()
                    },
                    |ui| crate::platform::host::App::ui(editor, ui, cx),
                )
            });
            output.textures_delta.clear();
            output
        };
        let assert_drawn = |output: &egui::FullOutput, texture, ratio: f32, corners| {
            let draws: Vec<_> = output
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Mesh(mesh) if mesh.texture_id == texture => Some(mesh),
                    _ => None,
                })
                .collect();
            assert_eq!(draws.len(), 2, "camera texture on Lightbox and filmstrip");
            for mesh in draws {
                let rect = mesh.calc_bounds();
                assert!((rect.aspect_ratio() - ratio).abs() < 1e-4);
                for (position, uv) in [
                    rect.left_top(),
                    rect.right_top(),
                    rect.left_bottom(),
                    rect.right_bottom(),
                ]
                .into_iter()
                .zip(corners)
                {
                    assert!(mesh.vertices.iter().any(|vertex| {
                        vertex.pos == position && vertex.uv == egui::Pos2::from(uv)
                    }));
                }
            }
        };

        paint(app);
        let output = paint(app);
        for texture in textures {
            assert_drawn(
                &output,
                texture,
                0.5_f32,
                [[0., 0.], [1., 0.], [0., 1.], [1., 1.]],
            );
        }
        app.update(|editor| {
            let mut edit = editor.edit_project("Orient the previews").unwrap();
            edit.update(|project| {
                project
                    .input
                    .scan_orientation_mut()
                    .unwrap()
                    .turn_clockwise();
                let area: Rect = editor.document.accepted().fixture_area(second).into();
                let source = project.photo_mut(second).unwrap();
                source.orientation.get_or_insert_default().flip_horizontal = true;
                source.crop = Some(Crop::from_region(Rect {
                    width: area.width / 2,
                    ..area
                }));
            })
            .unwrap();
            editor.commit_project(edit).unwrap();
        });
        let output = paint(app);
        assert_drawn(
            &output,
            textures[0],
            2.,
            [[0., 1.], [0., 0.], [1., 1.], [1., 0.]],
        );
        assert_drawn(
            &output,
            textures[1],
            2.,
            [[0., 0.], [0., 1.], [1., 0.], [1., 1.]],
        );
    });
}

#[test]
fn composed_modal_keeps_camera_demand_and_textures_at_normal_and_narrow_sizes() {
    for width in [1100., 800.] {
        let (document, _directory) = document(2);
        let editor = editor(document, None);
        let modal = editor
            .activities
            .start(crate::editor::ActivityOptions::new("Independent foreground operation").modal());
        let context = egui::Context::default();
        with_application(editor, |app| {
            let frame =
                |app: &mut crate::application::test_support::TestApplication<'_, Editor>,
                 events: Vec<egui::Event>| {
                    let mut output = app.enter(|editor, access| {
                        context.run_ui(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(width, 800.),
                                )),
                                events,
                                ..Default::default()
                            },
                            |ui| crate::platform::host::App::ui(editor, ui, access),
                        )
                    });
                    output.textures_delta.clear();
                    output
                };
            for _ in 0..4 {
                frame(app, vec![]);
                if app.read(|editor| editor.thumbnail_images().embedded.pending()) {
                    break;
                }
            }
            assert!(app.read(|editor| { editor.thumbnail_images().embedded.pending() }));
            app.run_until(Duration::from_secs(5), |editor| {
                !editor.thumbnail_images().embedded.pending()
            });
            let textures: Vec<_> = app.read(|editor| {
                editor
                    .thumbnail_images()
                    .embedded
                    .entries
                    .iter()
                    .map(|(_, texture)| texture.texture().unwrap().id())
                    .collect()
            });
            assert_eq!(textures.len(), 2);
            let output = frame(app, vec![]);
            for texture in textures {
                assert!(
                    output.shapes.iter().any(|shape| matches!(&shape.shape,
                    egui::Shape::Mesh(mesh) if mesh.texture_id==texture)),
                    "visible camera textures must paint beneath disabled input"
                );
            }
            let next = || {
                [true, false]
                    .map(|pressed| egui::Event::Key {
                        key: egui::Key::ArrowRight,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    })
                    .to_vec()
            };
            frame(app, next());
            app.read(|editor| {
                assert!(editor.interaction_blocked() && editor.workspace_input.is_blocked());
                assert!(editor.document.view().id().is_none());
                assert_eq!(editor.document.active_index(), None);
                assert!(
                    editor.document.view().loaded().is_none()
                        && editor.document.view().pending_proxy().is_none()
                );
            });
            drop(modal);
            frame(app, vec![]);
            frame(app, next());
            app.read(|editor| {
                assert!(!editor.workspace_input.is_blocked());
                assert_eq!(
                    editor.document.active_index(),
                    Some(1),
                    "navigation resumes after input release"
                );
            });
        });
    }
}

#[test]
fn modal_input_preserves_current_camera_preview_and_advances_visible_demand() {
    let (document, _directory) = document(2);
    let ids = document.project.photo_ids().collect::<Vec<_>>();
    let (commands, requests) = controlled();
    let editor = editor(document, Some(commands));
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|editor, cx| request(editor, cx, &context));
        app.pump();
        let first = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        let modal = app.read(|editor| {
            editor.activities.start(
                crate::editor::ActivityOptions::new("Independent foreground operation").modal(),
            )
        });
        app.enter(|editor, cx| request(editor, cx, &context));
        assert!(!first.cancelled.load(Ordering::Relaxed));
        assert!(
            requests.try_recv().is_err(),
            "one preview producer owns current demand"
        );
        finish(first);
        app.run_until(Duration::from_secs(5), |editor| {
            editor
                .thumbnail_images()
                .embedded
                .get(&key(&editor.document.accepted(), ids[0]).source)
                .is_some()
        });
        app.pump();
        let second = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(second.request.key.id, ids[1]);
        assert!(!second.cancelled.load(Ordering::Relaxed));
        finish(second);
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.thumbnail_images().embedded.pending()
        });
        app.read(|editor| {
            assert!(editor.interaction_blocked() && editor.workspace_input.is_blocked());
            for id in ids {
                assert_eq!(
                    editor
                        .thumbnail_images()
                        .embedded
                        .get(&key(&editor.document.accepted(), id).source)
                        .unwrap()
                        .size(),
                    [8, 16]
                );
            }
        });
        drop(modal);
        app.read(|editor| assert!(!editor.workspace_input.is_blocked()));
    });
}

#[test]
fn document_retirement_discards_old_results_and_queues_current_demand() {
    let (first, _first_directory) = document(1);
    let (second, _second_directory) = document(1);
    let next = wanted(&second);
    let (commands, requests) = controlled();
    let editor = editor(first, Some(commands));
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|editor, access| request(editor, access, &context));
        app.pump();
        let first = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        app.enter(|editor, access| {
            editor.document = editor.replacement(second);
            request_visible(editor, &next, &context, access);
        });
        app.pump();
        assert!(first.cancelled.load(Ordering::Relaxed));
        let next_work = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next_work.request.key, next[0]);
        let Work { reply, .. } = first;
        assert!(
            reply
                .send(Ok(Some(egui::ColorImage::filled(
                    [1, 1],
                    egui::Color32::RED
                ))))
                .is_err(),
            "retired document has no result waiter"
        );
        finish(next_work);
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.thumbnail_images().embedded.pending()
        });
        app.read(|editor| {
            assert_eq!(editor.thumbnail_images().embedded.entries.len(), 1);
            assert_eq!(
                editor
                    .thumbnail_images()
                    .embedded
                    .get(&next[0])
                    .unwrap()
                    .size(),
                [8, 16]
            );
        });
    });
}

#[test]
fn document_camera_previews_finish_in_fullscreen_and_rewarm_when_resources_return() {
    for preview_bytes in [0, LIMIT] {
        let (document, _directory) = document(2);
        let paths = document
            .project
            .photo_ids()
            .map(|id| document.capture_path(id).unwrap())
            .collect();
        let editor = crate::editor::tests::authored_fixture(&[]);
        let mut editor = crate::editor::tests::complete_document_operation(
            editor,
            Duration::from_secs(30),
            |editor, cx| editor.add_raws(paths, cx),
        );
        let wanted = wanted(&editor.document.accepted());
        let (commands, requests) = controlled();
        editor.thumbnail_images_mut().embedded.enabled = true;
        editor.thumbnail_images_mut().embedded.controlled_load = Some(commands);
        editor
            .thumbnail_images_mut()
            .set_backend(crate::capture::CaptureLoader::new().provider(None));
        editor.set_cache_limits(cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 0,
        });
        editor.memory_pressure = memory::Pressure::Normal;
        editor.apply_cache_budgets();
        editor
            .thumbnail_images_mut()
            .embedded
            .set_budget(preview_bytes);
        let context = egui::Context::default();
        with_application(editor, |app| {
            app.enter(|editor, access| request_visible(editor, &wanted[..1], &context, access));
            app.pump();
            let first = requests.recv_timeout(Duration::from_secs(5)).unwrap();
            app.enter(|editor, access| {
                editor.toggle_fullscreen(&context);
                assert!(editor.fullscreen.is_some());
                let mut output =
                    context.run_ui(Default::default(), |ui| editor.hidden_filmstrip(ui, access));
                output.textures_delta.clear();
            });
            assert!(
                !first.cancelled.load(Ordering::Relaxed),
                "hidden is not cancelled"
            );
            finish(first);
            app.run_until(Duration::from_secs(5), |editor| {
                editor.thumbnail_images().embedded.entries.len() == 1
            });
            let second = requests.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(second.request.key, wanted[1]);
            assert!(!second.cancelled.load(Ordering::Relaxed));
            app.read(|editor| {
                assert!(
                    editor.thumbnail_images().embedded.visible.is_empty(),
                    "second photo was never visible or requested by a card"
                )
            });
            finish(second);
            app.run_until(Duration::from_secs(5), |editor| {
                !editor.thumbnail_images().embedded.pending()
            });
            app.read(|editor| {
                assert_eq!(editor.thumbnail_images().embedded.entries.len(), 2);
                assert!(editor.fullscreen.is_some());
                if preview_bytes == 0 {
                    assert_eq!(editor.thumbnail_images().embedded.byte_len(), 0);
                } else {
                    for image in &wanted {
                        assert_eq!(
                            editor
                                .thumbnail_images()
                                .embedded
                                .get(image)
                                .unwrap()
                                .size(),
                            [8, 16]
                        );
                    }
                }
            });
            app.pump();
            assert!(
                requests.try_recv().is_err(),
                "eviction must not restart completed offscreen work"
            );
            if preview_bytes == 0 {
                app.enter(|editor, access| {
                    editor.thumbnail_images_mut().embedded.set_budget(LIMIT);
                    editor
                        .document
                        .thumbnails
                        .start_embedded(&context, &access.executor());
                });
                for image in &wanted {
                    app.pump();
                    let work = requests.recv_timeout(Duration::from_secs(5)).unwrap();
                    assert_eq!(&work.request.key, image);
                    finish(work);
                    app.run_until(Duration::from_secs(5), |editor| {
                        editor.thumbnail_images().embedded.get(image).is_some()
                    });
                }
                app.read(|editor| {
                    assert!(editor.thumbnail_images().embedded.visible.is_empty());
                    assert!(editor.fullscreen.is_some());
                    assert!(!editor.thumbnail_images().embedded.pending());
                });
                app.pump();
                assert!(requests.try_recv().is_err());
            }
        });
    }
}

#[test]
fn application_retirement_signals_stop_and_discards_the_private_producers_result() {
    let (document, _directory) = document(1);
    let (commands, requests) = controlled();
    let editor = editor(document, Some(commands));
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|editor, access| request(editor, access, &context));
        app.pump();
        let work = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        app.close_execution();
        assert!(work.cancelled.load(Ordering::Relaxed));
        assert!(work.reply.send(Ok(None)).is_err());
        app.read(|editor| assert!(editor.thumbnail_images().embedded.entries.is_empty()));
    });
}

#[test]
fn closed_worker_acknowledges_current_demand_without_paint_or_retries() {
    let (document, _directory) = document(1);
    let (commands, requests) = controlled();
    let editor = editor(document, Some(commands));
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|editor, access| request(editor, access, &context));
        app.pump();
        let work = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(work);
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.thumbnail_images().embedded.pending()
        });
        app.read(|editor| {
            assert!(!editor.thumbnail_images().embedded.enabled);
            assert_eq!(editor.thumbnail_images().embedded.entries.len(), 1);
            assert!(matches!(
                editor.thumbnail_images().embedded.entries[0].1,
                CameraImage::Unavailable
            ));
        });
        app.enter(|editor, access| request(editor, access, &context));
        app.pump();
        assert!(requests.try_recv().is_err());
    });
}

#[test]
fn cancelled_preview_is_not_memoised_as_missing_and_can_be_requested_again() {
    let (document, _directory) = document(1);
    let (commands, requests) = controlled();
    let editor = editor(document, Some(commands));
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|editor, access| request(editor, access, &context));
        app.pump();
        let work = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        app.update(|editor| {
            editor.memory_pressure = memory::Pressure::Critical;
            editor.apply_cache_budgets();
        });
        assert!(work.cancelled.load(Ordering::Relaxed));
        finish(work);
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.thumbnail_images().embedded.pending()
        });
        app.read(|editor| assert!(editor.thumbnail_images().embedded.entries.is_empty()));
        app.enter(|editor, access| request(editor, access, &context));
        app.pump();
        app.read(|editor| assert!(!editor.thumbnail_images().embedded.pending()));
        assert!(
            requests.try_recv().is_err(),
            "critical pressure prevents a new request"
        );
        app.enter(|editor, access| {
            editor.memory_pressure = memory::Pressure::Normal;
            editor.apply_cache_budgets();
            request(editor, access, &context);
        });
        app.pump();
        finish(requests.recv_timeout(Duration::from_secs(5)).unwrap());
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.thumbnail_images().embedded.pending()
        });
        app.read(|editor| {
            assert_eq!(
                editor.thumbnail_images().embedded.entries[0]
                    .1
                    .texture()
                    .unwrap()
                    .size(),
                [8, 16]
            )
        });
    });
}
