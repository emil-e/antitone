use super::{
    provider_fixture::{HeldSource, HeldSources, ProviderFixture},
    *,
};
use crate::{
    application::test_support::{TestApplication, with_application},
    editor::document::Document,
    processing::InputSettings,
    source::SourceProvider,
};
use std::{sync::mpsc, time::Duration};

#[test]
fn selected_photo_preparation_does_not_block_edits_and_publication_preserves_them() {
    let (provider, control) = held_provider();
    let mut editor = editor(provider);
    editor = crate::editor::tests::accepted_input(editor, InputSettings::Digital {});
    with_application(editor, |app| {
        start(app);
        let held = wait_selected(&control, app);
        let (selected, orientation, crop) = app.enter(|editor, cx| {
            assert!(editor.document.visit.source.pending());
            assert!(editor.document.visit.source.ready.is_none());
            assert!(!editor.interaction_blocked());
            let selected = editor.document.visit.current_source.unwrap();
            let menu = editor.application_menu_state();
            for action in [
                crate::platform::menu::Action::Export,
                crate::platform::menu::Action::Fit,
                crate::platform::menu::Action::ActualSize,
                crate::platform::menu::Action::ZoomIn,
                crate::platform::menu::Action::ZoomOut,
            ] {
                assert!(menu.enabled.contains(&action), "{action:?}");
            }
            editor.begin_linear_mask(None);
            assert!(editor.has_hosted_tool());
            editor.end_tool();
            editor.begin_radial_mask(None);
            assert!(editor.has_hosted_tool());
            editor.end_tool();
            editor.begin_dust_cleanup();
            assert!(editor.dusting());
            editor.end_tool();
            let previous = editor.photo_orientation();
            editor.apply_photo_action(crate::editor::photo_toolbar::Action::TurnRight, cx);
            assert_ne!(editor.photo_orientation(), previous);
            let before = editor.history_snapshot();
            editor.set_test_photo_settings(|photo| photo.exposure = 0.75);
            editor.record_edit(before, "Exposure", Some(selected));
            editor.begin_crop();
            let area = editor.selected_area().unwrap();
            let mut crop = crate::crop::Crop::from_region(area);
            crop.size[0] -= 8;
            editor.document.crop_state().unwrap().borrow_mut().draft = crop;
            editor.dispatch_tool(crate::editor::tool::Action::Primary, cx);
            assert!(!editor.cropping());
            assert_eq!(editor.photo_crop(), Some(crop));
            (selected, editor.photo_orientation(), crop)
        });
        control.allow_future();
        assert!(held.resume());
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert!(editor.document.visit.source.ready.is_some());
            assert_eq!(editor.document.visit.current_source, Some(selected));
            assert_eq!(editor.photo_orientation(), orientation);
            assert_eq!(editor.photo_crop(), Some(crop));
            assert_eq!(editor.photo_settings().exposure, 0.75);
            let document = editor.document.accepted();
            let source = document.project.source(selected).unwrap();
            assert_eq!(source.orientation.unwrap_or_default(), orientation);
            assert_eq!(source.crop, Some(crop));
            assert_eq!(
                source.adjustment_layers.as_ref().unwrap().records()[0]
                    .adjustment
                    .grade
                    .exposure,
                0.75
            );
        });
    });
}

#[test]
fn retiring_the_visit_drops_its_pending_canvas_proxy() {
    let loader = source_loading::SourceLoader::new();
    let mut editor = editor(loader.provider(None));
    let other_path = path().with_file_name("roll-1.dng");
    let other = editor
        .document
        .fixture()
        .register(crate::project::Source::new(other_path.clone()))
        .unwrap();
    let (release, gate) = futures_channel::oneshot::channel();
    with_application(editor, |app| {
        start(app);
        app.update(|editor| editor.document.visit.preview.proxy_gate = Some(gate));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert!(editor.source_context().is_some());
            assert!(editor.document.visit.preview.preparing_proxy());
        });
        app.enter(|editor, cx| editor.browse_photo(other, cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
                && !editor.document.visit.preview.preparing_proxy()
        });
        assert!(
            release.send(Ok(())).is_err(),
            "departed proxy can no longer publish"
        );
        app.read(|editor| {
            let ready = editor.document.visit.source.ready.as_ref().unwrap();
            assert_eq!(ready.key.path(), other_path);
            assert!(editor.document.visit.preview.developed_proxy().is_some());
            assert!(editor.document.visit.preview.proxy_error().is_none());
        });
    });
}

#[test]
fn a_picker_opened_during_photo_preparation_waits_for_its_captured_precise_input() {
    let (provider, control) = held_provider();
    let mut editor = editor(provider);
    editor.load_input(InputSettings::negative(crate::processing::Calibration {
        dmin: glam::DVec3::splat(0.7),
    }));
    with_application(editor, |app| {
        start(app);
        let held = wait_selected(&control, app);
        app.enter(|editor, cx| {
            assert!(!editor.interaction_blocked());
            editor.begin_test_picker(crate::editor::PickerCase::Dmin, cx);
        });
        app.pump();
        let previous = app.enter(|editor, _| {
            assert!(editor.picking());
            editor.set_test_pick_region(Some(crate::coverage::Coverage::rectangle(
                crate::raw::Rect {
                    x: 24,
                    y: 24,
                    width: 16,
                    height: 16,
                },
            )));
            assert!(editor.submit_test_picker());
            assert!(!editor.picking());
            editor.dmin()
        });
        let picker = wait_selected(&control, app);
        assert_eq!(picker.key, held.key);
        app.read(|editor| {
            assert!(editor.measurement_pending() && editor.interaction_blocked());
            assert_eq!(editor.dmin(), previous);
            assert!(editor.document.visit.source.pending());
        });
        control.allow_future();
        assert!(held.resume());
        assert!(picker.resume());
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.measurement_pending() && !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            let actual = editor.dmin().unwrap();
            assert!(
                (actual - glam::DVec3::splat(3000. / 4031.))
                    .abs()
                    .max_element()
                    < 1e-5
            );
            assert!(!editor.interaction_blocked());
        });
    });
}

#[test]
fn cancelling_measurement_waiting_for_source_withdraws_only_its_acquisition() {
    let (provider, control) = held_provider();
    let mut editor = editor(provider);
    editor.load_input(InputSettings::negative(crate::processing::Calibration {
        dmin: glam::DVec3::splat(0.7),
    }));
    with_application(editor, |app| {
        start(app);
        let held = wait_selected(&control, app);
        let before = app.read(|editor| editor.document.accepted().project.clone());
        app.enter(|editor, cx| {
            editor.begin_test_picker(crate::editor::PickerCase::Dmin, cx);
        });
        app.pump();
        app.enter(|editor, cx| {
            editor.set_test_pick_region(Some(crate::coverage::Coverage::rectangle(
                crate::raw::Rect {
                    x: 24,
                    y: 24,
                    width: 16,
                    height: 16,
                },
            )));
            editor.apply_pick(cx);
        });
        // No paint/thumbnail demand runs here; the picker has its own pending lease.
        let picker = wait_selected(&control, app);
        assert_eq!(picker.key, held.key);
        app.update(|editor| editor.activities.view().unwrap().request_cancel());
        app.run_until(Duration::from_secs(5), |_| picker.is_retired());
        assert!(
            !held.is_retired(),
            "the selected source still needs its lease"
        );
        app.read(|editor| {
            assert!(!editor.picking() && !editor.interaction_blocked());
            assert!(editor.document.visit.source.pending());
            assert_eq!(editor.document.accepted().project, before);
        });
        control.allow_future();
        assert!(held.resume());
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert!(editor.document.visit.source.ready.is_some());
            assert!(!editor.interaction_blocked());
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

fn path() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng")
}

fn editor(provider: Arc<dyn SourceProvider>) -> Editor {
    let mut editor = super::super::tests::fixture();
    let mut document = Document::default();
    document.import(&[path()]).unwrap();
    editor.document.install(document);
    editor.set_cache_limits(super::super::cache_limits::CacheLimits {
        cpu_bytes: 0,
        gpu_bytes: 0,
    });
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let renderers = crate::editor::display::DisplayFixture::for_device(&device);
    editor.document.visit.preview.working =
        crate::editor::working_view::WorkingView::new(renderers.renderer(&queue));
    editor.gpu = Some(crate::editor::GpuHandles {
        evaluation: renderers.evaluation().clone(),
        queue: queue.clone(),
    });
    editor.source_backend = Some(provider);
    editor.display.renderer = Some(renderers.renderer(&queue));
    editor
}

fn held_provider() -> (Arc<ProviderFixture>, HeldSources) {
    ProviderFixture::holding(
        source_loading::SourceLoader::new().provider(None),
        |key, _| key.path() == path(),
    )
}

fn start(app: &TestApplication<'_, Editor>) {
    app.enter(|editor, access| {
        editor.browse_photo(editor.document.accepted().project.sources[0].id, access);
    });
}

fn wait_selected(control: &HeldSources, app: &mut TestApplication<'_, Editor>) -> HeldSource {
    let request = control.wait_in(app, Duration::from_secs(10));
    assert_eq!(request.key.path(), path());
    assert_eq!(request.priority, source_loading::Priority::Foreground);
    request
}

#[test]
fn a_cache_miss_does_not_request_more_pixels_and_native_delivery_retires_a_blocked_lookup() {
    use crate::thumbnails::disk::DiskCache;

    let (provider, control) = held_provider();
    let mut editor = editor(provider);
    let directory = tempfile::tempdir().unwrap();
    let disk = DiskCache::at(directory.path().into());
    editor.document.thumbnails = editor.test_thumbnails(Some(disk.clone()));
    let document = editor.document.accepted();
    let key = crate::thumbnails::SourceKey::for_document(&document.project.sources[0], &document);
    with_application(editor, |app| {
        // A fast disk miss can otherwise finish on the first poll without a task.
        let pause = crate::background::testing::pause();
        start(app);
        let first = wait_selected(&control, app);
        drop(pause);
        app.run_until(Duration::from_secs(10), |editor| {
            editor
                .document
                .visit
                .source
                .preview
                .as_ref()
                .is_some_and(|task| task.is_finished())
        });
        assert!(control.take().is_none());
        app.read(|editor| assert!(editor.document.visit.pending_preview.is_none()));
        app.enter(|editor, cx| editor.activate_photo(None, cx));
        app.pump();
        assert!(first.is_retired());

        let native = DevelopedSource::open(&path(), Some([1.; 4])).unwrap();
        disk.store(&key, &native.camera_proxy().unwrap()).unwrap();
        assert!(disk.load(&key).unwrap().is_some());
        let pause = crate::background::testing::pause();
        start(app);
        let abandoned = wait_selected(&control, app);
        app.enter(|editor, cx| editor.activate_photo(None, cx));
        drop(pause);
        app.pump();
        assert!(abandoned.is_retired());
        app.read(|editor| {
            assert!(editor.document.visit.pending_preview.is_none());
            assert_eq!(editor.document.cache.protected_bytes(), 0);
            assert!(
                editor
                    .document
                    .cache
                    .get_proxy(&key.store_key().unwrap())
                    .is_none()
            );
        });

        let pause = crate::background::testing::pause();
        start(app);
        let second = wait_selected(&control, app);
        app.read(|editor| {
            let lookup = editor.document.visit.source.preview.as_ref().unwrap();
            assert!(!lookup.is_finished());
        });
        assert!(second.complete(Ok(native)));
        app.run_until(Duration::from_secs(10), |editor| {
            editor.document.visit.source.ready.is_some()
        });
        app.read(|editor| assert!(editor.document.visit.source.preview.is_none()));
        drop(pause);
        app.run_until(Duration::from_secs(10), |editor| {
            editor.document.visit.preview.developed_proxy().is_some()
        });
        app.read(|editor| assert!(editor.document.visit.pending_preview.is_none()));
        assert!(control.take().is_none());
    });
}

#[test]
fn retiring_source_ownership_does_not_clear_an_unrelated_document_activity() {
    let editor = super::super::tests::fixture();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            let id = editor
                .document
                .fixture()
                .register(crate::project::Source::new("not-opened.dng".into()))
                .unwrap();
            editor.browse_photo(id, cx);
            let _activity = editor
                .activities
                .start(crate::editor::ActivityOptions::new("Document work").modal());
            let activity = editor.activities.view().unwrap().title;
            editor.replace_photo_scope(editor.document.visit.current_source);
            assert!(editor.interaction_blocked());
            assert!(!editor.document.write.pending());
            assert_eq!(editor.activities.view().unwrap().title, activity);
        });
    });
}

#[test]
fn selected_native_pixels_need_only_the_source_loader() {
    let mut editor = Editor::state();
    editor.source_backend = Some(source_loading::SourceLoader::new().provider(None));
    let id = editor
        .document
        .fixture()
        .register(crate::project::Source::new(path()))
        .unwrap();
    with_application(editor, |app| {
        start(app);
        app.run_until(Duration::from_secs(10), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| {
            let ready = e
                .document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap_or_else(|| panic!("{}", e.status));
            assert!(
                e.document
                    .accepted()
                    .source_key(id)
                    .unwrap()
                    .matches(&ready.developed)
            );
            assert!(e.document.visit.preview.developed_proxy().is_none());
            assert!(!e.document.visit.preview.preparing_proxy());
        });
    });
}

#[test]
fn requested_source_becomes_ready_without_painting_and_preserves_authored_pixels() {
    let scheduler = source_loading::SourceLoader::new();
    let editor = editor(scheduler.provider(None));
    with_application(editor, |app| {
        start(app);
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| {
            let ready = e.document.visit.source.ready.as_ref().unwrap();
            assert_eq!(ready.key.path(), path());
            assert!(!e.document.visit.source.pending());
            assert!(e.activities.view().is_none());
            assert_eq!(e.document.cache.charges().retained, 0);
            let scan = ready.developed.clone();
            let value = crate::sampling::camera::reference(
                &scan,
                None,
                crate::raw::Rect {
                    x: 24,
                    y: 24,
                    width: 16,
                    height: 16,
                },
            )
            .unwrap();
            assert!(
                (value - glam::DVec3::splat(3000. / 4031.))
                    .abs()
                    .max_element()
                    <= 2. / 65535.
            );
        });
    });
}

#[test]
fn browsing_retires_acquired_source_delivery_without_blocking_unrelated_cpu_work() {
    let (provider, control) = ProviderFixture::holding_after_acquisition(
        source_loading::SourceLoader::new().provider(None),
        |key, _| key.path() == path(),
    );
    let mut editor = editor(provider);
    let next_path = path().with_file_name("bare-light.dng");
    editor
        .document
        .fixture()
        .import(std::slice::from_ref(&next_path))
        .unwrap();
    let next = editor.document.accepted().project.sources[1].id;
    with_application(editor, |app| {
        start(app);
        let held = wait_selected(&control, app);
        let visit = app.read(Editor::visit_lifetime);

        app.enter(|editor, cx| editor.select_roll_photo(0, egui::Modifiers::NONE, cx));
        app.pump();
        assert!(visit.upgrade().is_some());
        assert!(!held.is_retired());
        assert!(
            control.take().is_none(),
            "reselection must not start another load"
        );

        app.enter(|editor, cx| editor.select_roll_photo(1, egui::Modifiers::NONE, cx));
        app.pump();
        assert!(visit.upgrade().is_none());
        assert!(held.is_retired());
        let (entered, observed) = mpsc::channel();
        let access = app.access();
        let probe = access
            .spawn(move |_| async move {
                crate::background::run(move |_| entered.send(()).unwrap())
                    .await
                    .unwrap();
            })
            .unwrap();
        app.run_until(Duration::from_secs(10), |_| observed.try_recv().is_ok());
        assert!(
            !held.resume(),
            "a late reply cannot reach the retired visit"
        );
        drop(probe);
        app.run_until(Duration::from_secs(10), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert_eq!(e.document.visit.current_source, Some(next));
            assert_eq!(
                e.document.visit.source.ready.as_ref().unwrap().key.path(),
                next_path
            );
        });
    });
}

#[test]
fn retiring_a_visit_before_first_poll_never_admits_source_acquisition() {
    let (provider, control) = held_provider();
    with_application(editor(provider), |app| {
        start(app);
        app.update(|editor| {
            assert!(editor.document.visit.source.pending());
            editor.replace_photo_scope(editor.document.visit.current_source);
        });
        app.pump();
        assert!(control.take().is_none());
        app.read(|editor| {
            assert!(!editor.document.visit.source.pending());
            assert!(editor.document.visit.source.ready.is_none());
            assert!(editor.activities.view().is_none());
        });
    });
}

#[test]
fn a_source_provider_failure_finishes_the_visit_activity_without_publishing() {
    let scheduler = source_loading::SourceLoader::new();
    let (provider, control) = ProviderFixture::holding(scheduler.provider(None), |_, _| true);
    with_application(editor(provider), |app| {
        start(app);
        let held = wait_selected(&control, app);
        scheduler.close();
        assert!(held.resume());
        app.run_until(Duration::from_secs(10), |editor| {
            !editor.document.visit.source.pending()
        });
        app.read(|editor| {
            assert!(editor.document.visit.source.ready.is_none());
            assert!(editor.activities.view().is_none());
            assert!(
                editor
                    .status
                    .get()
                    .contains("RAW development worker stopped")
            );
        });
    });
}

#[test]
fn failed_candidate_keeps_pending_source_and_defers_its_completion_without_losing_it() {
    let (provider, control) = held_provider();
    let editor = editor(provider);
    let directory = tempfile::tempdir().unwrap();
    with_application(editor, |app| {
        start(app);
        let held = wait_selected(&control, app);
        let (view, accepted) =
            app.read(|e| (e.visit_lifetime(), e.document.accepted().project.clone()));
        app.enter(|e, cx| e.open_project(directory.path().join("missing.antitone"), cx));
        assert!(app.read(|e| e.document.files.opening() && e.interaction_blocked()));
        control.allow_future();
        assert!(held.resume());
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.files.opening() && !e.document.visit.source.pending()
        });
        app.update(|e| {
            assert!(view.upgrade().is_some());
            assert!(e.document.visit.source.ready.is_some());
            assert_eq!(e.document.accepted().project, accepted);
            assert!(e.activities.view().is_none());
            assert!(!e.document_command_available());
            e.dialogs.answer_for_test("OK");
            assert!(e.document_command_available());
        });
    });
}

#[test]
fn input_switch_retires_old_source_presentations_in_both_completion_orders() {
    for (complete_first, late_error) in [(true, false), (false, false), (false, true)] {
        let editor = super::super::tests::authored_fixture(&["patches.dng"]);
        let ready = editor.document.visit.source.ready.as_ref().unwrap().clone();
        let accepted = editor.document.accepted().project.sources.clone();
        with_application(editor, |app| {
            let (old_view, reply) = app.enter(|editor, cx| {
                editor.document.visit.source.ready = None;
                let reply = super::testing::pending(editor, cx);
                (editor.visit_lifetime(), reply)
            });
            let mut reply = Some(reply);
            if complete_first {
                assert!(reply.take().unwrap().send(Ok(ready.clone())).is_ok());
                app.pump();
                app.read(|editor| assert!(editor.document.visit.source.ready.is_some()));
            }
            app.enter(|editor, cx| {
                editor.request_input(crate::processing::InputSettings::Digital {}, cx);
                if editor.dialogs.is_open() {
                    editor.dialogs.answer_for_test("Switch stage");
                }
            });
            app.run_until(Duration::from_secs(5), |editor| {
                editor.document.input_change.is_none()
            });
            // Hold replacement completion so only the departed operation can affect publication.
            let _current_reply = app.enter(|editor, cx| super::testing::pending(editor, cx));
            let (view, status, current) = app.read(|editor| {
                assert_eq!(
                    editor.document.accepted().project.input,
                    crate::processing::InputSettings::Digital {}
                );
                assert!(old_view.upgrade().is_none());
                (
                    editor.visit_lifetime(),
                    editor.status.get(),
                    editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .map(|ready| ready.developed.clone()),
                )
            });
            if let Some(reply) = reply {
                assert!(
                    reply.is_canceled(),
                    "the old source continuation must retire"
                );
                let result = if late_error {
                    Err("retired source error".into())
                } else {
                    Ok(ready)
                };
                assert!(reply.send(result).is_err());
            }
            app.pump();
            app.read(|editor| {
                assert!(view.upgrade().is_some());
                assert_eq!(editor.status.get(), status);
                match (current, &editor.document.visit.source.ready) {
                    (Some(current), Some(ready)) => {
                        assert!(Arc::ptr_eq(&current, &ready.developed))
                    }
                    (None, None) => {}
                    _ => panic!("retired completion replaced current presentation"),
                }
                assert_eq!(editor.document.accepted().project.sources, accepted);
                assert!(!editor.document.write.pending());
            });
        });
    }
}

#[test]
fn save_preserves_pending_visit_and_later_edits_in_both_completion_orders() {
    for complete_first in [false, true] {
        let editor = super::super::tests::authored_fixture(&["patches.dng"]);
        let ready = editor.document.visit.source.ready.as_ref().unwrap().clone();
        let id = editor.document.visit.current_source.unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("written.antitone");
        let hold = crate::background::testing::pause();
        with_application(editor, |app| {
            let (view, captured) = app.enter(|e, cx| {
                e.document.visit.source.ready = None;
                e.start_source_acquisition(id, cx);
                assert!(e.document.visit.source.pending());
                let view = e.visit_lifetime();
                let expected = e.document.capture();
                let captured = expected.persisted_project();
                e.save_project(path.clone(), crate::project::Save::New, None, cx);
                assert!(e.document.write.pending());
                e.document
                    .fixture()
                    .project
                    .input
                    .film_baseline_mut()
                    .unwrap()
                    .exposure = 0.5;
                if complete_first {
                    e.source_result(Ok(ready.clone()));
                    assert!(e.document.visit.source.ready.is_some() && e.interaction_blocked());
                }
                (view, captured)
            });
            app.pump();
            drop(hold);
            app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
            app.update(|e| {
                if !complete_first {
                    e.source_result(Ok(ready));
                }
                assert!(view.upgrade().is_some());
                assert!(e.document.visit.source.ready.is_some());
                assert!(e.document.dirty());
                assert_eq!(
                    e.document.accepted().project.input.film_baseline().exposure,
                    0.5
                );
                assert_eq!(e.document.accepted().path.as_deref(), Some(path.as_path()));
            });
            assert_eq!(crate::project::Project::load(&path).unwrap(), captured);
            app.pump();
            app.read(|e| assert!(e.activities.view().is_none()));
        });
    }
}

#[test]
fn correction_accepts_while_selected_source_input_is_held_and_preserves_its_visit() {
    let (provider, control) = held_provider();
    let editor = editor(provider);
    with_application(editor, |app| {
        start(app);
        let held = wait_selected(&control, app);
        let (view, selected, key) = app.read(|e| {
            assert!(e.document.visit.source.pending());
            (
                e.visit_lifetime(),
                e.document.visit.current_source.unwrap(),
                e.document.visit.source.demand.clone().unwrap(),
            )
        });
        app.enter(|e, cx| {
            let mut candidate = e.document.capture();
            let source = candidate.project.source(selected).unwrap();
            let map = Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    candidate.fixture_area(source.id),
                    [2, 2],
                    vec![glam::DVec3::splat(2.); 4],
                )
                .unwrap(),
            );
            let field = crate::flat_field::FlatFieldSettings::new(source.path.clone(), map);
            *candidate.project.input.flat_field_mut().unwrap() = Some(field);
            e.start_correction(candidate, cx);
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while app.read(|e| e.interaction_blocked()) && std::time::Instant::now() < deadline {
            app.pump();
            std::thread::sleep(Duration::from_millis(1));
        }
        let accepted_before_source = app.read(|e| e.correction().prepared().is_some());
        control.allow_future();
        assert!(held.resume());
        assert!(
            accepted_before_source,
            "correction must accept without acquiring the held selected photo"
        );
        app.read(|e| {
            assert!(e.document.visit.source.pending());
            assert!(e.document.visit.source.ready.is_none());
            assert_eq!(e.document.visit.source.demand.as_ref(), Some(&key));
            assert!(view.upgrade().is_some());
            assert_eq!(e.document.visit.current_source, Some(selected));
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Correction")
            );
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert!(e.document.visit.source.ready.is_some(), "{}", e.status);
            assert!(e.source_context().unwrap().correction.prepared().is_some());
            assert!(view.upgrade().is_some());
            assert_eq!(e.document.visit.current_source, Some(selected));
        });
    });
}

#[test]
fn replacing_document_retires_pending_source_and_releases_document_cache() {
    let (provider, control) = held_provider();
    let editor = editor(provider);
    with_application(editor, |app| {
        start(app);
        let held = wait_selected(&control, app);
        let store = app.read(|e| Arc::downgrade(&e.document.cache));
        app.enter(|e, _| e.new_project());
        assert!(app.read(|e| !e.interaction_blocked() && !e.document.write.pending()));
        app.pump();
        assert!(store.upgrade().is_none());
        assert!(held.is_retired());
        let (entered, observed) = mpsc::channel();
        let probe = app
            .access()
            .spawn(move |_| async move {
                crate::background::run(move |_| entered.send(()).unwrap())
                    .await
                    .unwrap();
            })
            .unwrap();
        app.run_until(Duration::from_secs(10), |_| observed.try_recv().is_ok());
        assert!(!held.complete(Err(crate::source::Error::Unavailable("retired photo"))));
        drop(probe);
        app.read(|e| {
            assert!(e.document.accepted().project.sources.is_empty());
            assert!(e.document.visit.source.ready.is_none());
            assert!(!e.interaction_blocked() && e.activities.view().is_none());
        });
    });
}
