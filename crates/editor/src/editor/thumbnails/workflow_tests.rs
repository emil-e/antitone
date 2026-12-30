use super::*;
use crate::{
    application::test_support::with_application,
    editor::source::provider_fixture::{HeldSources, ProviderFixture},
    source::Priority,
};

fn document(count: usize) -> (Document, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let fixture = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let paths: Vec<_> = (0..count)
        .map(|index| {
            let path = directory.path().join(format!("source-{index}.dng"));
            std::fs::copy(&fixture, &path).unwrap();
            path
        })
        .collect();
    let mut document = Document::default();
    document.import(&paths).unwrap();
    (document, directory)
}

fn editor(
    document: Document,
    disk: &std::path::Path,
    scheduler: source_loading::SourceLoader,
) -> Editor {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = crate::editor::tests::fixture();
        editor.display.presentation = Ok(Presentation::new(&device).await.unwrap());
        editor.document = editor.replacement(document);
        editor.set_dmin(
            editor
                .document
                .accepted()
                .project
                .dmin()
                .map(DVec3::from_array),
        );

        *editor.thumbnail_images_mut() = (ThumbnailImages::with_loader(
            device.clone(),
            queue,
            Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
            Some(disk::DiskCache::at(disk.to_owned())),
            scheduler.clone(),
        ))
        .with_sources(editor.document.cache.clone());
        editor.thumbnail_images_mut().card_limit = 0;
        editor.set_cache_limits(cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 0,
        });

        editor.set_source_backend(Some(scheduler.provider(None)), None);
        editor
    })
}

fn begin(
    editor: &mut Editor,
    access: &crate::application::UiContext<'_, Editor>,
    visible: Vec<SourceId>,
) {
    editor.thumbnail_images_mut().visible = visible;
    editor
        .document
        .thumbnails
        .advance(&access.executor(), &editor.display.output);
}

fn editor_with_held_delivery(document: Document, disk: &std::path::Path) -> (Editor, HeldSources) {
    let scheduler = source_loading::SourceLoader::new();
    let (backend, control) =
        ProviderFixture::holding_after_acquisition(scheduler.provider(None), |_, _| true);
    let editor = editor(document, disk, scheduler);
    editor.thumbnail_images_mut().set_backend(backend);
    (editor, control)
}

#[test]
fn visible_then_eager_demand_finishes_without_paint_at_zero_optional_limits() {
    let (document, _sources) = document(3);
    let first = document.project.sources[0].id;
    let disk = tempfile::tempdir().unwrap();
    let scheduler = source_loading::SourceLoader::new();
    let editor = editor(document, disk.path(), scheduler.clone());
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, vec![first]));
        assert!(app.read(|editor| editor.thumbnail_images().work.pending()));
        app.run_until(Duration::from_secs(30), |editor| {
            !editor.thumbnail_images().work.pending()
        });
        app.read(|editor| {
            assert_eq!(
                editor.thumbnail_images().processed.attempted_sources.len(),
                3
            );
            assert_eq!(
                editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document.accepted(), editor.document.target()),
                1
            );
            assert!(editor.thumbnail_images().processed.pending.is_none());
            assert_eq!(editor.document.cache.charges().retained, 0);
            for id in editor.document.accepted().project.source_ids() {
                let key = tests::key(&editor.document.accepted(), id);
                assert!(
                    disk::DiskCache::at(disk.path().to_owned())
                        .load(&key.source.store_key().unwrap())
                        .unwrap()
                        .is_some()
                );
            }
        });
    });
    scheduler.close();
}

#[test]
fn visible_preview_order_drives_work_and_a_new_pass_reuses_ready_images() {
    let (mut document, _sources) = document(3);
    document.project.set_dmin(Some([0.8; 3]));
    let [first, _, third] = document.project.source_ids().collect::<Vec<_>>()[..] else {
        unreachable!();
    };
    let disk = tempfile::tempdir().unwrap();
    let scheduler = source_loading::SourceLoader::new();
    let (device, queue) = crate::editor::tests::fixture_gpu();
    let display = crate::editor::display::DisplayFixture::for_device(device);
    let mut images = ThumbnailImages::with_provider(
        device,
        queue,
        &display,
        Some(disk::DiskCache::at(disk.path().to_owned())),
        scheduler.provider(None),
    );
    images.card_limit = 0;
    images.set_limits(cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 0,
    });
    let display = canvas::preview::Display::new(display.renderer(queue));
    let editing = editing::session::Editing::new(document).unwrap();
    let thumbnails = Thumbnails::new(editing.reader(), images);
    thumbnails.apply_pressure(memory::Pressure::Warning);
    let correction = crate::editor::correction::State::default();
    let context = egui::Context::default();
    with_application((), |app| {
        let executor = app.access().executor();
        let pass = || {
            thumbnails.pass(
                Preview::default(),
                &display,
                View {
                    active: None,
                    viewing: Default::default(),
                    correction: correction.handle(None),
                },
                &context,
                executor.clone(),
            )
        };
        let document = editing.accepted();
        let card = |pass: &mut Pass<'_>, id| {
            pass.lookup(document.project.source(id).unwrap())
                .thumbnail
                .map(|result| {
                    result.map(|thumbnail| match thumbnail.pixels {
                        ThumbnailPixels::Finished(texture) => texture,
                        ThumbnailPixels::Camera(image) => image.texture().clone(),
                    })
                })
        };
        {
            let mut view = pass();
            for id in [third, first, third] {
                assert!(card(&mut view, id).is_none());
            }
        }
        assert_eq!(thumbnails.visible_order(), [third, first]);
        {
            let images = thumbnails.images.borrow();
            assert_eq!(images.processed.pending_key().unwrap().source.id, third);
        }
        let idle = |_: &()| !thumbnails.images.borrow().work.pending();
        app.run_until(Duration::from_secs(30), idle);
        assert_eq!(
            thumbnails.images.borrow().processed.attempted_sources.len(),
            2
        );

        thumbnails.apply_pressure(memory::Pressure::Normal);
        thumbnails.advance(&executor, &display.output);
        app.run_until(Duration::from_secs(30), idle);
        assert_eq!(
            thumbnails.images.borrow().processed.attempted_sources.len(),
            3
        );
        let show = |ids: [SourceId; 2]| {
            let mut view = pass();
            ids.map(|id| card(&mut view, id).unwrap().unwrap())
        };
        let [old_third, old_first] = show([third, first]);
        let [new_first, new_third] = show([first, third]);
        assert!(Arc::ptr_eq(&old_first, &new_first));
        assert!(Arc::ptr_eq(&old_third, &new_third));
        assert!(!thumbnails.images.borrow().work.pending());

        let mut output = context.run_ui(Default::default(), |ui| {
            let mut view = pass();
            let image = view
                .lookup(document.project.source(first).unwrap())
                .thumbnail
                .unwrap()
                .unwrap();
            let slot = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(96., 96.));
            let bounds = image.fitted_rect(slot);
            assert!(slot.contains_rect(bounds));
            image.show(ui, bounds).unwrap();
        });
        output.textures_delta.clear();
        assert!(
            output
                .shapes
                .iter()
                .any(|shape| matches!(shape.shape, egui::Shape::Callback(_)))
        );
        assert_eq!(thumbnails.visible_order(), [first]);

        drop(pass());
        assert!(thumbnails.visible_order().is_empty());
        assert!(
            thumbnails
                .images
                .borrow()
                .processed
                .cache
                .entries
                .is_empty()
        );
    });
    scheduler.close();
}

#[test]
fn digital_draft_reuses_the_negative_proxy_and_meters_only_for_a_grade() {
    use crate::sony_fixture;

    let raw = sony_fixture::source_with_as_shot(sony_fixture::Order::Little, vec![], [2, 1, 3]);
    let mut document = Document::default();
    document.project.input = Calibration {
        dmin: DVec3::splat(0.8),
    }
    .into();
    document.import(&[raw.path().to_owned()]).unwrap();
    let source = document.project.sources[0].clone();
    let mut editor = Editor::state();
    editor.document = editor.replacement(document);
    let accepted = editor.thumbnail_key(&source);
    let evaluation = crate::editor::tests::fixture_evaluation();
    let queue = &crate::editor::tests::fixture_gpu().1;
    let loader = source_loading::SourceLoader::new();
    let cache = Arc::new(crate::source::PixelCache::new(8 << 20));
    let (observed, loads) = mpsc::channel();
    let backend = ProviderFixture::observing(loader.provider(None), move |key, _| {
        observed.send(key.clone()).unwrap();
    });
    let acquisition = Acquisition::new(backend, cache.clone(), None);
    let acquire = |source: &ThumbnailSourceKey,
                   recipe: Option<&mut Arc<crate::image_recipe::ImageRecipe>>| {
        pollster::block_on(async {
            let request = acquisition
                .photos
                .proxy(raw.path(), source.facts.clone(), Priority::Visible)
                .await
                .unwrap();
            request
                .acquire(acquisition.proxies.samples(), recipe, evaluation, queue)
                .await
                .unwrap()
                .0
        })
    };
    let negative = acquire(&accepted.source, None);
    let cache_key = accepted.source.store_key().unwrap();
    let capture = cache.get(&cache_key).unwrap();
    assert!(accepted.source.facts.reference.get().is_none());
    assert!(Arc::ptr_eq(
        &cache.get_proxy(&cache_key).unwrap(),
        &negative
    ));

    let mut draft = editor.edit_project("Digital input").unwrap();
    draft
        .update(|project| project.input = InputSettings::Digital {})
        .unwrap();
    let mut digital = editor.thumbnail_key(&source);
    assert_eq!(digital.source, accepted.source);
    assert_eq!(digital.source.store_key().unwrap(), cache_key);
    assert_ne!(digital.version, accepted.version);
    assert!(Arc::ptr_eq(&acquire(&digital.source, None), &negative));
    let memo = &digital.source.facts.reference;
    assert!(memo.get().is_none());

    let recipe = digital.version.recipe_mut().unwrap();
    assert_eq!(recipe.neutral.binding.info(), cache_key.info());
    assert_eq!(
        recipe.neutral.input(),
        InputSettings::Digital {}.interpretation()
    );
    let transforms = cache_key.info().transforms;
    assert_eq!(
        transforms.as_shot.unwrap(),
        transforms.unity * glam::DMat3::from_diagonal(DVec3::new(2., 1., 3.))
    );
    let proxy = acquire(&digital.source, Some(recipe));
    assert!(memo.get().is_some(), "graded Digital must resolve exposure");
    assert_eq!(recipe.neutral.starting_exposure(), memo.get());
    assert!(Arc::ptr_eq(&proxy, &negative));
    assert!(Arc::ptr_eq(&cache.get(&cache_key).unwrap(), &capture));
    assert_eq!(loads.try_iter().collect::<Vec<_>>(), [cache_key]);
    loader.close();
}

#[test]
fn changing_thumbnail_demand_preserves_compatible_cards_and_refreshes_the_latest_roll() {
    let (mut document, _sources) = document(2);
    document.project.set_dmin(Some([0.8; 3]));
    let visible = document.project.source_ids().collect::<Vec<_>>();
    let disk = tempfile::tempdir().unwrap();
    let scheduler = source_loading::SourceLoader::new();
    let editor = editor(document, disk.path(), scheduler.clone());
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|editor, access| {
            editor.thumbnail_images().repaint.set(context).unwrap();
            begin(editor, access, visible.clone());
        });
        let ready_count = |editor: &Editor| {
            editor
                .document
                .thumbnails
                .ready_count(&editor.document.accepted(), editor.document.target())
        };
        app.run_until(Duration::from_secs(30), |editor| ready_count(editor) == 2);

        let now = std::time::Instant::now();
        let first_deadline = now + REFRESH_QUIET_PERIOD;
        let changed_again = first_deadline - Duration::from_millis(1);
        app.enter(|editor, access| {
            editor.set_gamma(0.75);
            editor.document.thumbnails.schedule(
                &access.executor(),
                &editor.display.output,
                now,
                false,
            );
            assert!(!editor.thumbnail_images().work.pending());

            // A different control produces another key and supersedes the waiting recipe.
            editor
                .document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 0.5;
            editor.document.thumbnails.schedule(
                &access.executor(),
                &editor.display.output,
                changed_again,
                false,
            );
            editor.document.thumbnails.schedule(
                &access.executor(),
                &editor.display.output,
                first_deadline,
                false,
            );
            assert!(!editor.thumbnail_images().work.pending());
            assert_eq!(ready_count(editor), 0);
            for id in &visible {
                let document = editor.document.accepted();
                let source = document.project.source(*id).unwrap();
                let wanted = editor.thumbnail_key(source);
                assert!(
                    editor
                        .thumbnail_images()
                        .processed
                        .previous_product(&wanted)
                        .is_some()
                );
            }

            editor.document.thumbnails.schedule(
                &access.executor(),
                &editor.display.output,
                changed_again + REFRESH_QUIET_PERIOD,
                false,
            );
            assert!(editor.thumbnail_images().work.pending());
        });

        // Completion can drive the rest of the roll without more paints or quiet periods.
        app.run_until(Duration::from_secs(30), |editor| ready_count(editor) == 2);
    });
    scheduler.close();
}

#[test]
fn composed_modal_keeps_processed_card_demand_at_normal_and_narrow_sizes() {
    for width in [1100., 800.] {
        let (document, _sources) = document(2);
        let disk = tempfile::tempdir().unwrap();
        let scheduler = source_loading::SourceLoader::new();
        let editor = editor(document, disk.path(), scheduler.clone());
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
                if app.read(|editor| editor.thumbnail_images().work.pending()) {
                    break;
                }
            }
            assert!(app.read(|editor| editor.thumbnail_images().work.pending()));
            app.run_until(Duration::from_secs(30), |editor| {
                !editor.thumbnail_images().work.pending()
                    && !editor.thumbnail_images().embedded.pending()
            });
            app.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .thumbnails
                        .ready_count(&editor.document.accepted(), editor.document.target()),
                    2
                );
                assert!(
                    editor.document.view().loaded().is_none()
                        && editor.document.view().pending_proxy().is_none()
                );
            });
            frame(app, vec![]);
            app.read(|e| e.document.thumbnails.finish_visible_draws());
            let output = frame(app, vec![]);
            assert!(
                output
                    .shapes
                    .iter()
                    .filter(|shape| matches!(&shape.shape, egui::Shape::Callback(_)))
                    .count()
                    >= 2,
                "both completed cards must supply image callbacks under the modal"
            );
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
        scheduler.close();
    }
}

#[test]
fn a_closed_producer_retires_its_request_and_reports_failure_for_current_and_later_visible_cards() {
    let (document, _sources) = document(3);
    let ids = document.project.source_ids().collect::<Vec<_>>();
    let disk = tempfile::tempdir().unwrap();
    let scheduler = source_loading::SourceLoader::new();
    let editor = editor(document, disk.path(), scheduler.clone());
    let (commands, requests) = mpsc::channel();
    editor.thumbnail_images_mut().processed.services = Some(Services::Controlled(commands));
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, ids[..2].to_vec()));
        app.pump();
        let submission = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(submission);
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.thumbnail_images().work.pending()
        });
        app.read(|editor| {
            assert!(editor.thumbnail_images().processed.services.is_none());
            assert!(editor.thumbnail_images().processed.pending.is_none());
            for id in &ids[..2] {
                let key = tests::key(&editor.document.accepted(), *id);
                assert!(
                    editor
                        .thumbnail_images()
                        .processed
                        .cache
                        .entries
                        .iter()
                        .any(|(cached, image)| cached == &key
                            && image
                                .as_ref()
                                .is_err_and(|error| error.contains("worker stopped")))
                );
            }
        });
        app.enter(|editor, cx| {
            editor.thumbnail_images_mut().visible = vec![ids[2]];
            editor
                .document
                .thumbnails
                .advance(&cx.executor(), &editor.display.output);
            let key = tests::key(&editor.document.accepted(), ids[2]);
            assert!(
                editor
                    .thumbnail_images()
                    .processed
                    .cache
                    .entries
                    .iter()
                    .any(|(cached, image)| cached == &key
                        && image
                            .as_ref()
                            .is_err_and(|error| error.contains("worker stopped")))
            );
            assert!(editor.thumbnail_images().processed.pending.is_none());
            assert!(!editor.thumbnail_images().work.pending());
        });
        assert!(
            requests.try_recv().is_err(),
            "unavailable services must not receive another request"
        );
    });
    scheduler.close();
}

#[test]
fn zero_retention_prepares_offscreen_cpu_disk_work_without_gpu_residency_or_paint() {
    let (document, _sources) = document(3);
    let disk = tempfile::tempdir().unwrap();
    let scheduler = source_loading::SourceLoader::new();
    let editor = editor(document, disk.path(), scheduler.clone());
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, Vec::new()));
        app.run_until(Duration::from_secs(30), |editor| {
            !editor.thumbnail_images().work.pending()
        });
        app.read(|editor| {
            assert_eq!(
                editor.thumbnail_images().processed.attempted_sources.len(),
                3
            );
            assert!(editor.thumbnail_images().processed.cache.entries.is_empty());
            assert_eq!(editor.document.cache.charges().retained, 0);
            for id in editor.document.accepted().project.source_ids() {
                let key = tests::key(&editor.document.accepted(), id);
                assert!(
                    disk::DiskCache::at(disk.path().to_owned())
                        .load(&key.source.store_key().unwrap())
                        .unwrap()
                        .is_some()
                );
            }
        });
    });
    scheduler.close();
}

#[test]
fn retiring_visible_gpu_demand_keeps_document_cpu_completion_and_disk_publication() {
    let (document, _sources) = document(1);
    let first = document.project.sources[0].id;
    let path = document.source_path(first).unwrap();
    let disk = tempfile::tempdir().unwrap();
    let (editor, control) = editor_with_held_delivery(document, disk.path());
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, vec![first]));
        let held = control.wait_in(app, Duration::from_secs(10));
        assert_eq!(held.key.path(), path);
        assert_eq!(held.priority, Priority::Visible);
        app.enter(|editor, access| {
            editor.thumbnail_pass(&egui::Context::default(), Default::default(), access);
            editor.thumbnail_images_mut().processed.cancel();
        });
        app.pump();
        assert!(app.read(|editor| editor.thumbnail_images().work.pending()));
        assert!(
            !held.is_retired(),
            "GPU retirement must preserve document demand"
        );
        assert!(held.resume());
        app.run_until(Duration::from_secs(30), |editor| {
            assert!(
                control.take().is_none(),
                "retirement requested a duplicate source"
            );
            !editor.thumbnail_images().work.pending()
        });
        app.read(|editor| {
            let key = tests::key(&editor.document.accepted(), first);
            assert!(
                editor
                    .thumbnail_images()
                    .processed
                    .attempted_sources
                    .contains(&key.source)
            );
            assert!(editor.thumbnail_images().processed.cache.entries.is_empty());
            assert!(
                disk::DiskCache::at(disk.path().to_owned())
                    .load(&key.source.store_key().unwrap())
                    .unwrap()
                    .is_some()
            );
            assert_eq!(editor.document.cache.charges().retained, 0);
        });
    });
}

#[test]
fn document_replacement_retires_old_publication_without_stopping_the_shared_worker() {
    let (first, _first_sources) = document(1);
    let (second, _second_sources) = document(1);

    let old_key = tests::key(&first, first.project.sources[0].id);
    let old_path = first.source_path(first.project.sources[0].id).unwrap();
    let next_path = second.source_path(second.project.sources[0].id).unwrap();
    let disk = tempfile::tempdir().unwrap();
    let (editor, control) = editor_with_held_delivery(first, disk.path());
    let old_store = Arc::downgrade(&editor.document.cache);
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, Vec::new()));
        let old = control.wait_in(app, Duration::from_secs(10));
        assert_eq!(old.key.path(), old_path);
        assert_eq!(old.priority, Priority::Eager);
        app.enter(|editor, access| {
            editor.document = editor.replacement(second);
            begin(editor, access, Vec::new());
        });
        let next = control.wait_in(app, Duration::from_secs(10));
        assert_eq!(next.key.path(), next_path);
        assert_eq!(next.priority, Priority::Eager);
        assert!(old_store.upgrade().is_none());
        assert!(old.is_retired());
        assert!(
            !old.resume(),
            "the departed document must not receive the acquired lease"
        );
        assert!(next.resume());
        app.run_until(Duration::from_secs(30), |editor| {
            !editor.thumbnail_images().work.pending()
        });
        app.read(|editor| {
            let document = editor.document.accepted();
            let current = tests::key(&document, document.project.sources[0].id);
            assert_eq!(
                editor.thumbnail_images().processed.attempted_sources,
                vec![current.source.clone()]
            );
            assert!(
                disk::DiskCache::at(disk.path().to_owned())
                    .load(&current.source.store_key().unwrap())
                    .unwrap()
                    .is_some()
            );
            assert!(editor.thumbnail_images().processed.cache.entries.is_empty());
        });
        assert!(
            disk::DiskCache::at(disk.path().to_owned())
                .load(&old_key.source.store_key().unwrap())
                .unwrap()
                .is_none()
        );
    });
}

#[test]
fn retiring_thumbnail_document_does_not_cancel_an_independent_foreground_request() {
    let (document, _sources) = document(1);
    let id = document.project.sources[0].id;
    let path = document.source_path(id).unwrap();

    let scheduler = source_loading::SourceLoader::new();
    let (backend, control) = ProviderFixture::holding(scheduler.provider(None), |_, _| true);
    let disk = tempfile::tempdir().unwrap();
    let load = crate::editor::source::acquire(&document, id, backend.clone()).unwrap();
    let editor = editor(document, disk.path(), scheduler);
    editor.thumbnail_images_mut().set_backend(backend);

    with_application(editor, |app| {
        let foreground = app
            .access()
            .spawn(move |_| async move { load.await.map(|photo| photo.key.file().clone()) })
            .unwrap();
        let other_request = control.wait_in(app, Duration::from_secs(10));
        assert_eq!(other_request.priority, Priority::Foreground);

        app.enter(|editor, access| begin(editor, access, vec![id]));
        let thumbnail = control.wait_in(app, Duration::from_secs(10));
        assert_eq!(thumbnail.priority, Priority::Visible);
        assert_eq!(thumbnail.key, other_request.key);
        app.update(|editor| {
            editor.document = editor.replacement(Document::default());
        });
        app.run_until(Duration::from_secs(5), |_| thumbnail.is_retired());
        assert!(!thumbnail.resume());
        assert!(!other_request.is_retired());
        assert!(other_request.resume());

        app.run_until(Duration::from_secs(10), |_| foreground.is_finished());
        let file = foreground
            .get()
            .expect("foreground delivered")
            .as_ref()
            .unwrap();
        assert_eq!(file, &crate::source::FileKey::new(&path));
        app.read(|editor| {
            assert!(editor.document.accepted().project.sources.is_empty());
            assert!(!editor.thumbnail_images().work.pending());
        });
    });
}

#[test]
fn application_shutdown_retires_acquired_thumbnail_before_disk_publication() {
    let (document, _sources) = document(1);
    let id = document.project.sources[0].id;
    let key = tests::key(&document, id);
    let path = document.source_path(id).unwrap();
    let disk = tempfile::tempdir().unwrap();
    let (editor, control) = editor_with_held_delivery(document, disk.path());
    let store = Arc::downgrade(&editor.document.cache);

    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, Vec::new()));
        let held = control.wait_in(app, Duration::from_secs(10));
        assert_eq!(held.key.path(), path);
        assert_eq!(held.priority, Priority::Eager);
        app.close_execution();
        assert!(held.is_retired());
        assert!(
            !held.resume(),
            "shutdown must not leave the source waiter alive"
        );
        app.read(|editor| {
            assert!(
                editor
                    .thumbnail_images()
                    .processed
                    .attempted_sources
                    .is_empty()
            );
        });
    });

    assert!(store.upgrade().is_none());
    assert!(
        disk::DiskCache::at(disk.path().to_owned())
            .load(&key.source.store_key().unwrap())
            .unwrap()
            .is_none()
    );
}
