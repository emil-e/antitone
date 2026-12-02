use super::*;
use crate::application::test_support::with_application;
use std::sync::atomic::{AtomicUsize, Ordering};

fn document(count: usize) -> (Document, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/raw/patches.dng");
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
        editor.presentation = Ok(Presentation::new(&device).await.unwrap());
        editor.document = editor.document.replacement(document);
        editor.set_dmin(editor.document.state.project.dmin().map(DVec3::from_array));
        editor.set_dmax(editor.document.state.project.dmax().map(DVec3::from_array));

        editor.document.thumbnails = (Thumbnails::with_developments(
            device.clone(),
            queue,
            Arc::new(crate::editor::display::DisplayFixture::for_device(&device)),
            Some(disk::DiskCache::at(disk.to_owned())),
            scheduler.clone(),
        ))
        .with_sources(editor.document.cache.clone());
        editor.set_cache_limits(cache_limits::CacheLimits {
            cpu_bytes: 0,
            gpu_bytes: 0,
        });
        editor.document.visit.canvas.original.last_edit =
            std::time::Instant::now() - Duration::from_secs(1);
        editor.developments = Some(scheduler);
        editor
    })
}

fn begin(
    editor: &mut Editor,
    access: &crate::application::UiContext<'_, Editor>,
    visible: Vec<SourceId>,
) {
    editor.document.thumbnails.visible = visible;
    editor.advance_thumbnail_demand(access);
}

fn gated(
    document: &Document,
) -> (
    source_loading::SourceLoader,
    mpsc::Receiver<()>,
    mpsc::Sender<()>,
    Arc<AtomicUsize>,
) {
    let path = document.source_path(document.project.order[0]).unwrap();
    let native = DevelopedSource::open(&path, document.project.acquisition_wb()).unwrap();
    let (entered, starts) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let scheduler = source_loading::SourceLoader::test_executor(move |_| {
        if observed.fetch_add(1, Ordering::Relaxed) == 0 {
            entered.send(()).unwrap();
            let _ = resume.recv();
        }
        Ok(Some(native.clone()))
    });
    (scheduler, starts, release, calls)
}

#[test]
fn visible_then_eager_demand_finishes_without_paint_at_zero_optional_limits() {
    let (document, _sources) = document(3);
    let first = document.project.order[0];
    let disk = tempfile::tempdir().unwrap();
    let scheduler = source_loading::SourceLoader::new();
    let editor = editor(document, disk.path(), scheduler.clone());
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, vec![first]));
        assert!(app.read(|editor| editor.document.thumbnails.processed.work.pending()));
        app.run_until(Duration::from_secs(30), |editor| {
            !editor.document.thumbnails.processed.work.pending()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.thumbnails.processed.attempted_sources.len(),
                3
            );
            assert_eq!(
                editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document, editor.document.target()),
                1
            );
            assert!(editor.document.thumbnails.processed.pending.is_none());
            assert_eq!(editor.document.cache.charges().retained, 0);
            for id in &editor.document.state.project.order {
                let key = tests::key(&editor.document, *id);
                assert!(
                    disk::DiskCache::at(disk.path().to_owned())
                        .load(&key.source)
                        .unwrap()
                        .is_some()
                );
            }
        });
    });
    scheduler.close_and_wait().unwrap();
}

#[test]
fn visible_preview_order_drives_work_and_a_new_pass_reuses_ready_images() {
    let (mut document, _sources) = document(3);
    document.project.set_dmin(Some([0.8; 3]));
    document.project.set_dmax(Some([0.02; 3]));
    let [first, _, third] = document.project.order[..] else {
        unreachable!();
    };
    let disk = tempfile::tempdir().unwrap();
    let scheduler = source_loading::SourceLoader::new();
    let editor = editor(document, disk.path(), scheduler.clone());
    let context = egui::Context::default();
    let pass = |editor: &mut Editor, ids: [SourceId; 2]| {
        let mut demand = ThumbnailProvider::begin(editor, Preview::default(), &context);
        let images = ids.map(|id| {
            let photo = editor.document.project.source(id).unwrap();
            let path = editor.document.source_path(id).unwrap();
            demand.lookup(editor, photo, &path).thumbnail.map(|result| {
                result.map(|thumbnail| match thumbnail.pixels {
                    ThumbnailPixels::Finished(texture) => texture,
                    ThumbnailPixels::Camera { image, .. } => image.texture().clone(),
                })
            })
        });
        (demand, images)
    };
    with_application(editor, |app| {
        app.enter(|editor, access| {
            let (demand, images) = pass(editor, [third, first]);
            assert!(images.iter().all(Option::is_none));
            demand.publish_demand(editor, &context, access);
            let processed = &editor.document.thumbnails.processed;
            assert_eq!(processed.pending_key().unwrap().source.id, third);
        });
        app.run_until(Duration::from_secs(30), |editor| {
            let processed = &editor.document.thumbnails.processed;
            !processed.work.pending() && processed.attempted_sources.len() == 3
        });
        app.enter(|editor, access| {
            let (demand, images) = pass(editor, [third, first]);
            let [old_third, old_first] = images.map(|image| image.unwrap().unwrap());
            demand.publish_demand(editor, &context, access);

            // Another viewer submits the same visible photos in a different order.
            let (demand, images) = pass(editor, [first, third]);
            let [new_first, new_third] = images.map(|image| image.unwrap().unwrap());
            assert!(Arc::ptr_eq(&old_first, &new_first));
            assert!(Arc::ptr_eq(&old_third, &new_third));
            demand.publish_demand(editor, &context, access);
            assert!(!editor.document.thumbnails.processed.work.pending());

            ThumbnailProvider::default().publish_demand(editor, &context, access);
            assert!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .cache
                    .entries
                    .is_empty()
            );
        });
    });
    scheduler.close_and_wait().unwrap();
}

#[test]
fn draft_development_is_shared_by_the_thumbnail_recipe_source_request_and_cache_key() {
    use crate::{project::DevelopmentMode, raw::sony_fixture};

    let raw = sony_fixture::source_with_as_shot(sony_fixture::Order::Little, vec![], [2, 1, 3]);
    let mut document = Document::default();
    document.project.input = Calibration {
        dmin: DVec3::splat(0.8),
        dmax: DVec3::splat(0.02),
    }
    .into();
    document.import(&[raw.path().to_owned()]).unwrap();
    let source = document.project.sources[0].clone();
    let mut editor = Editor::state();
    editor.document = editor.document.replacement(document);
    let accepted = editor.thumbnail_key(&source, raw.path());
    let loader = source_loading::SourceLoader::new();
    let cache = Arc::new(crate::source::SourceCache::new(1 << 20));
    let provider = loader.provider(Some(cache.clone()));
    let priority = source_loading::Priority::Visible;
    let unity = pollster::block_on(
        editor
            .thumbnail_source_input(&accepted)
            .proxy(provider.as_ref(), priority),
    )
    .unwrap();
    let unity_key = accepted.source.store_key().unwrap();
    assert_eq!(accepted.source.development.mode(), DevelopmentMode::Unity);
    assert!(Arc::ptr_eq(&cache.get_proxy(&unity_key).unwrap(), &unity));

    let mut draft = editor.edit_project("Digital input").unwrap();
    draft.update(|project| project.input = InputSettings::Digital);
    let key = editor.thumbnail_key(&source, raw.path());
    let recipe = key.recipe.as_ref().unwrap().as_ref().unwrap();
    let physical = editor.thumbnail_source_input(&key);
    assert_eq!(
        recipe.neutral.source_development.mode(),
        DevelopmentMode::AsShot
    );
    assert!(recipe.neutral.input == physical.input());
    assert!(recipe.neutral.source_development.resolved().is_err());

    let proxy = pollster::block_on(physical.proxy(provider.as_ref(), priority)).unwrap();
    let resolved = recipe.neutral.source_development.resolved().unwrap();
    assert_eq!(resolved.decode.white_balance, [2., 1., 3., 1.]);
    let cache_key = key.source.store_key().unwrap();
    assert_eq!(cache_key, physical.cached_key().unwrap());
    assert_ne!(cache_key, unity_key);
    assert!(!Arc::ptr_eq(&proxy, &unity));
    assert!(Arc::ptr_eq(&cache.get_proxy(&cache_key).unwrap(), &proxy));
    assert_eq!(proxy.matrix.to_cols_array_2d(), resolved.camera_to_ap1);
    loader.close_and_wait().unwrap();
}

#[test]
fn changing_thumbnail_demand_preserves_compatible_cards_and_refreshes_the_latest_roll() {
    let (mut document, _sources) = document(2);
    document.project.set_dmin(Some([0.8; 3]));
    document.project.set_dmax(Some([0.02; 3]));
    let visible = document.project.order.clone();
    let disk = tempfile::tempdir().unwrap();
    let scheduler = source_loading::SourceLoader::new();
    let editor = editor(document, disk.path(), scheduler.clone());
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|editor, access| {
            editor.document.thumbnails.repaint.set(context).unwrap();
            begin(editor, access, visible.clone());
        });
        let ready_count = |editor: &Editor| {
            editor
                .document
                .thumbnails
                .ready_count(&editor.document, editor.document.target())
        };
        app.run_until(Duration::from_secs(30), |editor| ready_count(editor) == 2);

        let now = std::time::Instant::now();
        let first_deadline = now + REFRESH_QUIET_PERIOD;
        let changed_again = first_deadline - Duration::from_millis(1);
        app.enter(|editor, access| {
            editor.set_gamma(0.75);
            editor.schedule_thumbnail(access, now, false);
            assert!(!editor.document.thumbnails.processed.work.pending());

            // A different control produces another key and supersedes the waiting recipe.
            editor.document.state.project.roll.exposure = 0.5;
            editor.schedule_thumbnail(access, changed_again, false);
            editor.schedule_thumbnail(access, first_deadline, false);
            assert!(!editor.document.thumbnails.processed.work.pending());
            assert_eq!(ready_count(editor), 0);
            for id in &visible {
                let source = editor.document.state.project.source(*id).unwrap();
                let path = editor.document.source_path(*id).unwrap();
                let wanted = editor.thumbnail_key(source, &path);
                assert!(
                    editor
                        .document
                        .thumbnails
                        .processed
                        .previous_product(&wanted)
                        .is_some()
                );
            }

            editor.schedule_thumbnail(access, changed_again + REFRESH_QUIET_PERIOD, false);
            assert!(editor.document.thumbnails.processed.work.pending());
        });

        // Completion can drive the rest of the roll without more paints or quiet periods.
        app.run_until(Duration::from_secs(30), |editor| ready_count(editor) == 2);
    });
    scheduler.close_and_wait().unwrap();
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
                if app.read(|editor| editor.document.thumbnails.processed.work.pending()) {
                    break;
                }
            }
            assert!(app.read(|editor| editor.document.thumbnails.processed.work.pending()));
            app.run_until(Duration::from_secs(30), |editor| {
                !editor.document.thumbnails.processed.work.pending()
                    && !editor.document.thumbnails.embedded.pending()
            });
            app.read(|editor| {
                assert_eq!(
                    editor
                        .document
                        .thumbnails
                        .ready_count(&editor.document, editor.document.target()),
                    2
                );
                assert!(
                    editor.document.visit.canvas.ready.is_none()
                        && editor.document.visit.pending_preview.is_none()
                );
            });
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
                assert!(editor.document.visit.current_source.is_none());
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
        scheduler.close_and_wait().unwrap();
    }
}

#[test]
fn a_closed_producer_retires_its_request_and_reports_failure_for_current_and_later_visible_cards() {
    let (document, _sources) = document(3);
    let ids = document.project.order.clone();
    let disk = tempfile::tempdir().unwrap();
    let scheduler = source_loading::SourceLoader::new();
    let mut editor = editor(document, disk.path(), scheduler.clone());
    let (commands, requests) = mpsc::channel();
    editor.document.thumbnails.processed.services = Some(Services::Controlled(commands));
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, ids[..2].to_vec()));
        app.pump();
        let submission = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(submission);
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.document.thumbnails.processed.work.pending()
        });
        app.read(|editor| {
            assert!(editor.document.thumbnails.processed.services.is_none());
            assert!(editor.document.thumbnails.processed.pending.is_none());
            for id in &ids[..2] {
                let key = tests::key(&editor.document, *id);
                assert!(
                    editor
                        .document
                        .thumbnails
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
            editor.document.thumbnails.visible = vec![ids[2]];
            editor.advance_thumbnail_demand(cx);
            let key = tests::key(&editor.document, ids[2]);
            assert!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .cache
                    .entries
                    .iter()
                    .any(|(cached, image)| cached == &key
                        && image
                            .as_ref()
                            .is_err_and(|error| error.contains("worker stopped")))
            );
            assert!(editor.document.thumbnails.processed.pending.is_none());
            assert!(!editor.document.thumbnails.processed.work.pending());
        });
        assert!(
            requests.try_recv().is_err(),
            "unavailable services must not receive another request"
        );
    });
    scheduler.close_and_wait().unwrap();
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
            !editor.document.thumbnails.processed.work.pending()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.thumbnails.processed.attempted_sources.len(),
                3
            );
            assert!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .cache
                    .entries
                    .is_empty()
            );
            assert_eq!(editor.document.cache.charges().retained, 0);
            for id in &editor.document.state.project.order {
                let key = tests::key(&editor.document, *id);
                assert!(
                    disk::DiskCache::at(disk.path().to_owned())
                        .load(&key.source)
                        .unwrap()
                        .is_some()
                );
            }
        });
    });
    scheduler.close_and_wait().unwrap();
}

#[test]
fn retiring_visible_gpu_demand_keeps_document_cpu_completion_and_disk_publication() {
    let (document, _sources) = document(1);
    let first = document.project.order[0];
    let (scheduler, starts, release, calls) = gated(&document);
    let disk = tempfile::tempdir().unwrap();
    let editor = editor(document, disk.path(), scheduler.clone());
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, vec![first]));
        app.pump();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while starts.try_recv().is_err() {
            app.pump();
            assert!(
                std::time::Instant::now() < deadline,
                "native acquisition did not start"
            );
            std::thread::yield_now();
        }
        app.enter(|editor, access| {
            ThumbnailProvider::default().publish_demand(editor, &egui::Context::default(), access);
            editor.document.thumbnails.processed.cancel();
        });
        assert!(app.read(|editor| editor.document.thumbnails.processed.work.pending()));
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(30), |editor| {
            !editor.document.thumbnails.processed.work.pending()
        });
        app.read(|editor| {
            let key = tests::key(&editor.document, first);
            assert!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .attempted_sources
                    .contains(&key.source)
            );
            assert!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .cache
                    .entries
                    .is_empty()
            );
            assert!(
                disk::DiskCache::at(disk.path().to_owned())
                    .load(&key.source)
                    .unwrap()
                    .is_some()
            );
            assert_eq!(editor.document.cache.charges().retained, 0);
        });
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    });
    scheduler.close_and_wait().unwrap();
}

#[test]
fn document_replacement_retires_old_publication_without_stopping_the_shared_worker() {
    let (first, _first_sources) = document(1);
    let (second, _second_sources) = document(1);

    let old_key = tests::key(&first, first.project.order[0]);
    let (scheduler, starts, release, calls) = gated(&first);
    let disk = tempfile::tempdir().unwrap();
    let editor = editor(first, disk.path(), scheduler.clone());
    let old_store = Arc::downgrade(&editor.document.cache);
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, Vec::new()));
        app.pump();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while starts.try_recv().is_err() {
            app.pump();
            assert!(
                std::time::Instant::now() < deadline,
                "native acquisition did not start"
            );
            std::thread::yield_now();
        }
        app.enter(|editor, access| {
            editor.document = editor.document.replacement(second);
            begin(editor, access, Vec::new());
        });
        app.pump();
        assert!(old_store.upgrade().is_none());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(30), |editor| {
            !editor.document.thumbnails.processed.work.pending()
        });
        app.read(|editor| {
            let current = tests::key(&editor.document, editor.document.state.project.order[0]);
            assert_eq!(
                editor.document.thumbnails.processed.attempted_sources,
                vec![current.source.clone()]
            );
            assert!(
                disk::DiskCache::at(disk.path().to_owned())
                    .load(&current.source)
                    .unwrap()
                    .is_some()
            );
            assert!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .cache
                    .entries
                    .is_empty()
            );
        });
        assert!(
            disk::DiskCache::at(disk.path().to_owned())
                .load(&old_key.source)
                .unwrap()
                .is_none()
        );
    });
    scheduler.close_and_wait().unwrap();
}

#[test]
fn document_retirement_drops_thumbnail_demand_queued_behind_unrelated_native_work() {
    let (document, _sources) = document(1);
    let id = document.project.order[0];
    let path = document.source_path(id).unwrap();
    let (scheduler, starts, release, calls) = gated(&document);
    let unrelated = scheduler
        .submit(
            source_loading::Request {
                path,
                wb: None,
                expected: None,
                key: None,
            },
            source_loading::Priority::Foreground,
        )
        .unwrap();
    starts.recv_timeout(Duration::from_secs(5)).unwrap();
    let disk = tempfile::tempdir().unwrap();
    let editor = editor(document, disk.path(), scheduler.clone());
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, vec![id]));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while scheduler.waiter_count() != 2 {
            app.pump();
            assert!(
                std::time::Instant::now() < deadline,
                "thumbnail did not queue its source demand"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        app.update(|editor| {
            editor.document = editor.document.replacement(Document::default());
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while scheduler.waiter_count() != 1 {
            app.pump();
            assert!(
                std::time::Instant::now() < deadline,
                "retired thumbnail still owns native demand"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        release.send(()).unwrap();
        futures_lite::future::block_on(unrelated).unwrap();
    });
    scheduler.close_and_wait().unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 1);
}

#[test]
fn application_retirement_drops_waiters_but_running_native_work_finishes_before_cleanup() {
    let (document, _sources) = document(1);

    let key = tests::key(&document, document.project.order[0]);
    let (scheduler, starts, release, calls) = gated(&document);
    let disk = tempfile::tempdir().unwrap();
    let editor = editor(document, disk.path(), scheduler.clone());
    let store = Arc::downgrade(&editor.document.cache);
    with_application(editor, |app| {
        app.enter(|editor, access| begin(editor, access, Vec::new()));
        app.pump();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while starts.try_recv().is_err() {
            app.pump();
            assert!(
                std::time::Instant::now() < deadline,
                "native acquisition did not start"
            );
            std::thread::yield_now();
        }
        app.close_execution();
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .thumbnails
                    .processed
                    .attempted_sources
                    .is_empty()
            )
        });
    });
    assert!(store.upgrade().is_none());
    release.send(()).unwrap();
    scheduler.close_and_wait().unwrap();
    assert!(
        disk::DiskCache::at(disk.path().to_owned())
            .load(&key.source)
            .unwrap()
            .is_none()
    );
}
