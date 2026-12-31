use super::*;
use crate::{
    application::test_support::{TestApplication, with_application},
    capture::CaptureProvider,
    editor::{
        Document, capture_loading,
        source::provider_fixture::{HeldCaptures, ProviderFixture},
    },
};
use std::{cell::RefCell, path::PathBuf, sync::mpsc, time::Duration};

pub(in crate::editor) const LIMIT: Duration = Duration::from_secs(20);

pub(in crate::editor) fn fixture(scheduler: capture_loading::CaptureLoader) -> Editor {
    fixture_with_provider(scheduler.provider(None))
}

pub(super) fn fixture_with_provider(provider: Arc<dyn CaptureProvider>) -> Editor {
    let mut editor = crate::editor::tests::fixture();
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let initial = capture_loading::CaptureLoader::new();
    editor.set_capture_backend(Some(initial.provider(None)), None);
    let renderers = crate::editor::display::DisplayFixture::for_device(&device);
    editor.gpu = Some(crate::editor::GpuHandles {
        evaluation: renderers.evaluation().clone(),
        queue: queue.clone(),
    });
    editor.display.renderer = Some(renderers.renderer(&queue));
    editor.disable_thumbnails();
    let root =
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join("tests/fixtures/raw");
    let paths = [root.join("roll-0.dng"), root.join("roll-1.dng")];
    let mut document = Document::default();
    document.project.input = editor.input();
    document.import(&paths).unwrap();
    editor.document.cache.set_budget(0);
    editor.document.install(document);
    let owner = RefCell::new(Some(editor));
    {
        let mut app = TestApplication::new(&owner, || {});
        app.enter(|e, cx| e.browse_photo(e.document.accepted().project.photos[0].id, cx));
        app.run_until(LIMIT, |e| !e.document.view().loading());
        app.read(|e| assert!(e.document.view().loaded().is_some(), "{}", e.status));
        app.close_execution();
    }
    let mut editor = owner.into_inner().unwrap();
    editor.set_capture_backend(Some(provider), None);
    // Source promotion applies the configured cache budget. Disable optional
    // retention afterward; the live selected source may still be reused.
    editor.document.cache.set_budget(0);
    initial.close();
    editor
}

pub(super) fn preparing(editor: &Editor) -> bool {
    editor.document.spatial.preparing() || editor.analysis_preparing()
}

pub(super) fn start(app: &TestApplication<'_, Editor>) {
    app.enter(|editor, cx| {
        editor.request_analysis(cx);
        assert!(
            editor.document.analysis_operation().is_some(),
            "{}",
            editor.status
        );
    });
}

fn paused() -> (Arc<ProviderFixture>, HeldCaptures) {
    let once = AtomicBool::new(true);
    ProviderFixture::holding_after_acquisition(
        capture_loading::CaptureLoader::new().provider(None),
        move |_, _| once.swap(false, Ordering::Relaxed),
    )
}

#[test]
fn automatic_areas_reach_fitting_without_review_or_painting() {
    let scheduler = capture_loading::CaptureLoader::new();
    let editor = fixture(scheduler.clone());
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        let mut reply = app.update(testing::fitting);
        let earlier = app.read(|e| e.edit_project("Earlier command").unwrap());
        start(app);
        app.read(|e| assert!(e.commit_project(earlier).is_err()));
        let request = testing::request(app, &mut reply);
        assert_eq!(request.areas.entries.len(), 2);
        assert!(request.areas.entries.iter().all(|e| e.areas.ready()));
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(e.document.analysis_review().is_none());
            assert!(e.analysis_fitting() && e.interaction_blocked());
            assert_eq!(e.document.cache.charges().retained, 0);
        });
        reply.result.send(Ok(None)).ok().unwrap();
        app.run_until(LIMIT, |e| e.document.analysis_operation().is_none());
        app.read(|e| assert_eq!(e.document.accepted().project, before));
    });
    scheduler.close();
}

#[test]
fn cached_regions_do_not_let_analysis_run_under_a_later_input_reservation() {
    let scheduler = capture_loading::CaptureLoader::new();
    with_application(fixture(scheduler.clone()), |app| {
        let warm = app.enter(|e, cx| e.regions().prepare(&e.context(cx)).unwrap());
        app.run_until(LIMIT, |e| !e.document.spatial.preparing());
        assert!(
            futures_util::FutureExt::now_or_never(warm)
                .unwrap()
                .is_some()
        );
        let before = app.read(|e| e.document.accepted());
        start(app);
        let reservation = app.read(|e| {
            assert!(!e.workspace_input.is_blocked());
            e.workspace_input.block()
        });
        app.run_until(LIMIT, |e| {
            !e.document._analysis.is_active() || e.interaction_blocked()
        });
        app.read(|e| {
            assert!(!e.document._analysis.is_active());
            assert!(!e.interaction_blocked() && e.workspace_input.is_blocked());
            assert_eq!(e.document.accepted().project, before.project);
        });
        drop(reservation);
    });
    scheduler.close();
}

#[test]
fn automatic_preparation_cannot_expand_consent_to_a_new_photo_edit() {
    let scheduler = capture_loading::CaptureLoader::new();
    with_application(fixture(scheduler.clone()), |app| {
        let mut reply = app.update(testing::preparation);
        start(app);
        let document = testing::request(app, &mut reply);
        let areas = assemble_review(&document, || false, |_, _| {})
            .unwrap()
            .unwrap();
        assert!(areas.entries.iter().any(|row| row.areas.picture.is_some()));
        let edited = app.update(|editor| {
            let mut edit = editor.edit_project("Later exposure").unwrap();
            edit.update(|project| {
                let grade = crate::grade::GradeSettings {
                    exposure: 1.25,
                    ..Default::default()
                };
                project.photos[0].adjustment_layers =
                    Some(crate::project::AdjustmentLayers::with_global(grade).unwrap());
            })
            .unwrap();
            editor.commit_project(edit).unwrap();
            editor.document.accepted()
        });
        reply.result.send(Ok(Some(areas))).unwrap();
        app.run_until(LIMIT, |e| {
            !e.document._analysis.is_active() || e.analysis_fitting()
        });
        app.read(|e| {
            assert!(!e.analysis_fitting() && !e.interaction_blocked());
            assert!(e.status.get().contains("superseded"), "{}", e.status);
            assert_eq!(e.document.accepted().project, edited.project);
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Later exposure")
            );
        });
    });
    scheduler.close();
}

#[test]
fn cancel_before_first_poll_acknowledges_without_source_admission() {
    let scheduler = capture_loading::CaptureLoader::new();
    let (provider, control) = ProviderFixture::holding(scheduler.provider(None), |_, _| true);
    let editor = fixture_with_provider(provider);
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        start(app);
        app.update(Editor::cancel_analysis);
        app.run_until(LIMIT, |e| !preparing(e));
        app.read(|e| {
            assert!(!e.interaction_blocked() && e.document.analysis_review().is_none());
            assert_eq!(e.document.accepted().project, before);
            assert!(e.activities.view().is_none());
        });
        assert!(control.take().is_none());
    });
    scheduler.close();
}

#[test]
fn source_cancellation_acknowledges_without_blocking_unrelated_cpu_work() {
    let (provider, control) = paused();
    let editor = fixture_with_provider(provider);
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        start(app);
        let held = control.wait_in(app, LIMIT);
        app.update(Editor::cancel_analysis);
        app.run_until(LIMIT, |e| !preparing(e));
        app.read(|e| {
            assert!(!e.interaction_blocked() && e.document.analysis_review().is_none());
            assert_eq!(e.document.accepted().project, before);
        });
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
        app.run_until(LIMIT, |_| observed.try_recv().is_ok());
        assert!(!held.resume());
        drop(probe);
        app.read(|e| assert_eq!(e.document.accepted().project, before));
    });
}

#[test]
fn document_drop_and_application_close_retire_preparation_before_source_delivery() {
    for close_application in [false, true] {
        let (provider, control) = paused();
        let editor = fixture_with_provider(provider);
        with_application(editor, |app| {
            start(app);
            let held = control.wait_in(app, LIMIT);
            let cancelled =
                app.read(|e| e.document.analysis_operation().unwrap().cancelled.clone());
            if close_application {
                app.close_execution();
            } else {
                app.update(|e| e.document = Document::default().into());
                app.pump();
            }
            assert!(cancelled.is_cancelled());
            assert!(held.is_retired());
            app.read(|e| assert!(e.document.analysis_review().is_none()));
            assert!(!held.resume());
        });
    }
}

#[test]
fn new_document_retires_areas_and_rejects_late_source_delivery() {
    let (provider, control) = paused();
    let editor = fixture_with_provider(provider);
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        start(app);
        let held = control.wait_in(app, LIMIT);
        app.enter(|e, _| {
            e.new_project();
        });
        app.pump();
        app.read(|e| {
            assert!(!e.analysis_preparing());
            assert_ne!(e.document.accepted().project, before);
            assert!(e.document.accepted().project.photos.is_empty());
        });
        assert!(!held.resume());
        app.run_until(LIMIT, |e| !e.document.write.pending());
        app.read(|e| {
            assert!(e.document.accepted().project.photos.is_empty());
            assert!(e.document.analysis_review().is_none());
            assert!(!e.analysis_preparing());
            assert!(!e.interaction_blocked());
        });
    });
}

#[test]
fn unavailable_services_finish_the_activity_without_opening_review() {
    let scheduler = capture_loading::CaptureLoader::new();
    let mut editor = fixture(scheduler.clone());
    let before = editor.document.accepted().project.clone();
    editor.set_capture_backend(None, None);
    with_application(editor, |app| {
        start(app);
        assert!(app.read(|e| preparing(e) && e.interaction_blocked()));
        app.run_until(LIMIT, |e| !preparing(e));
        app.read(|e| {
            assert!(!e.analysis_preparing());
            assert!(e.document.analysis_review().is_none());
            assert_eq!(e.document.accepted().project, before);
            assert!(!e.interaction_blocked());
            assert!(e.activities.view().is_none());
            assert!(e.status.get().contains("unavailable"));
        });
    });
    scheduler.close();
}
