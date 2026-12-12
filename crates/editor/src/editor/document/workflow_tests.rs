use super::*;
use std::sync::Arc;
#[cfg(target_os = "macos")]
mod rebase_exposure;
use crate::{
    application::test_support::with_application,
    editor::{document::Document, source, source_loading, tests::fixture},
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

fn path(name: &str) -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw")
        .join(name)
}

fn editor(scheduler: source_loading::SourceLoader) -> Editor {
    let mut editor = fixture();
    editor.document.install(Document::default());
    editor.set_dmin(None);
    let (device, queue) = pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    editor.document.visit.working_view =
        crate::editor::working_view::WorkingView::new(device.clone(), queue.clone());
    editor.source_services = Some(source::Services::fixture(
        scheduler,
        &device,
        &queue,
        &crate::editor::display::DisplayFixture::for_device(&device),
    ));
    editor
}

#[test]
fn ordinary_photo_loading_retains_the_native_lease_in_the_fresh_document_cache() {
    let scheduler = source_loading::SourceLoader::new();
    let directory = tempfile::tempdir().unwrap();
    let project = directory.path().join("opened.antitone");
    with_application(editor(scheduler.clone()), |app| {
        app.enter(|e, cx| e.add_raws(vec![path("patches.dng")], cx));
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        let (snapshot, previous) =
            app.read(|e| (e.document.capture(), Arc::downgrade(&e.document.cache)));
        snapshot.save(&project, crate::project::Save::New).unwrap();
        app.enter(|e, cx| e.open_project(project, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.files.opening() && !e.document.visit.source.pending()
        });
        app.read(|e| {
            assert!(previous.upgrade().is_none());
            assert!(!previous.ptr_eq(&Arc::downgrade(&e.document.cache)));
            let ready = e
                .document
                .visit
                .canvas
                .ready
                .as_ref()
                .expect("opened source ready");
            let key = crate::source::SourceKey::for_load(
                &ready.path,
                ready.file.clone(),
                &ready.record.development,
            );
            assert!(Arc::ptr_eq(
                &e.document.cache.get(&key).unwrap(),
                &ready.developed
            ));
        });
        drop(snapshot);
    });
    scheduler.close();
}

#[test]
fn import_history_correction_and_new_run_without_backend_or_painting() {
    let scheduler = source_loading::SourceLoader::new();
    with_application(editor(scheduler.clone()), |app| {
        app.enter(|e, access| {
            e.add_raws(vec![path("patches.dng")], access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.visit.source.pending()
        });
        let (accepted, selected, visit) = app.read(|e| {
            assert!(e.document.visit.canvas.ready.is_some(), "{}", e.status);
            assert_eq!(e.document.state.project.sources.len(), 1);
            assert!(e.document.dirty());
            (
                e.document.state.project.clone(),
                e.document.visit.current_source,
                e.visit_lifetime(),
            )
        });
        app.enter(|e, access| {
            e.start_correction(e.document.capture(), access);
        });
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert_eq!(e.document.state.project, accepted);
            assert_eq!(e.document.visit.current_source, selected);
            assert!(visit.upgrade().is_some());
        });
        app.enter(|e, access| {
            e.restore_history(crate::editor::history::Direction::Undo, access);
        });
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert!(
                e.document.state.project.sources.is_empty(),
                "status={} undo={:?}",
                e.status,
                e.history_label(crate::editor::history::Direction::Undo)
            );
            assert!(e.document.visit.canvas.ready.is_none());
        });
        app.enter(|e, access| {
            e.restore_history(crate::editor::history::Direction::Redo, access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked()
                && !e.document.visit.source.pending()
                && !e.correction().pending()
        });
        app.read(|e| {
            assert_eq!(e.document.state.project, accepted);
            assert!(e.document.visit.canvas.ready.is_some());
        });
        let cache = app.read(|e| Arc::downgrade(&e.document.cache));
        app.enter(|e, _| {
            e.new_project();
        });
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert_eq!(e.document.state.project, crate::project::Project::default());
            assert!(!e.document.dirty());
            assert!(e.document.visit.canvas.ready.is_none());
            assert!(
                e.history_label(crate::editor::history::Direction::Undo)
                    .is_none()
            );
        });
        assert!(cache.upgrade().is_none());
    });
    scheduler.close();
}

#[test]
fn input_stage_switch_accepts_intent_and_consumers_acquire_each_photographs_wb() {
    use crate::processing::InputSettings;
    let directory = tempfile::tempdir().unwrap();
    let original = std::fs::read(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let red = directory.path().join("red-neutral.dng");
    std::fs::write(&red, super::super::tests::dng_with_red_as_shot(&original)).unwrap();
    assert_ne!(
        crate::scan::DevelopedSource::open(&red, None)
            .unwrap()
            .white_balance(),
        crate::source::UNITY_WB
    );
    let scheduler = source_loading::SourceLoader::new();
    with_application(editor(scheduler.clone()), |app| {
        app.enter(|e, cx| e.add_raws(vec![path("patches.dng"), red], cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.visit.source.pending()
        });
        let baseline = app.read(|e| e.document.project.sources.clone());
        for (target, history) in [
            (InputSettings::Digital {}, None),
            (InputSettings::default(), None),
            (InputSettings::Digital {}, Some(history::Direction::Undo)),
            (InputSettings::default(), Some(history::Direction::Redo)),
        ] {
            app.enter(|e, cx| {
                if let Some(direction) = history {
                    e.restore_history(direction, cx);
                } else {
                    e.request_input(target.clone(), cx);
                }
            });
            app.run_until(Duration::from_secs(15), |e| {
                !e.interaction_blocked() && e.document.input_change.is_none()
            });
            let (requests, provider) = app.read(|e| {
                assert_eq!(e.document.project.input, target, "{}", e.status);
                assert_eq!(
                    e.document.project.sources, baseline,
                    "switching does not rewrite saved photos"
                );
                let inputs: Vec<_> = e
                    .document
                    .project
                    .source_ids()
                    .map(|id| e.document.source_input(id).unwrap())
                    .collect();
                (inputs, e.source_provider().unwrap())
            });
            for input in requests {
                let expected = crate::photo_acquisition::open_source(
                    input.path(),
                    crate::photo_acquisition::development_request(&target),
                )
                .unwrap()
                .0
                .development;
                let (prepared, record, _) = pollster::block_on(
                    input.source(provider.as_ref(), source_loading::Priority::Foreground),
                )
                .unwrap()
                .into_parts();
                assert_eq!(
                    record.development.layout.active_area,
                    prepared.source.layout().unwrap().active_area
                );
                assert_eq!(record.development.white_balance, expected.white_balance);
                assert_eq!(prepared.source.white_balance(), expected.white_balance);
            }
            app.read(|e| {
                assert_eq!(e.document.project.sources, baseline);
                assert_eq!(
                    e.history_label(history::Direction::Undo),
                    Some("Input stage")
                );
            });
        }
    });
    scheduler.close();
}

#[test]
fn input_switch_clears_live_correction_atomically_and_history_restores_activation() {
    use crate::{
        flat_field::{FlatField, FlatFieldSettings},
        processing::InputSettings,
    };

    let scheduler = source_loading::SourceLoader::new();

    with_application(editor(scheduler.clone()), |app| {
        app.enter(|e, cx| e.add_raws(vec![path("patches.dng")], cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.visit.source.pending()
        });
        app.enter(|e, cx| {
            assert!(e.document.visit.canvas.ready.is_some(), "{}", e.status);
            e.set_dmin(Some(glam::DVec3::splat(0.6)));
            e.document.source = false;

            let mut candidate = e.document.capture();
            let source = candidate
                .project
                .source(e.document.visit.current_source.unwrap())
                .unwrap();
            let map = Arc::new(
                FlatField::from_nodes(
                    candidate.fixture_area(source.id),
                    [2, 2],
                    vec![glam::DVec3::splat(2.); 4],
                )
                .unwrap(),
            );
            let field = FlatFieldSettings::new(source.path.clone(), map);
            *candidate.project.input.flat_field_mut().unwrap() = Some(field);
            e.start_correction(candidate, cx);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked()
                && !e.document.visit.source.pending()
                && !e.correction().pending()
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.canvas.proxy_task.is_none()
        });
        let (negative, correction, expected_pixels) = app.read(|e| {
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            let services = e.source_services.as_ref().unwrap();
            let ready = e.document.visit.canvas.ready.as_ref().unwrap();
            let cold = crate::editor::display::DisplayFixture::for_device(&services.device);
            let (uncorrected, _) = crate::editor::prepare_source(
                ready.path.clone(),
                e.document.project.acquisition_wb(),
                Some(&ready.record.source),
                None,
            )
            .unwrap();
            let proxy = cold
                .renderer(&services.queue)
                .developed_proxy(&uncorrected.developed, crate::editor::canvas::PROXY_EDGE)
                .unwrap();
            (
                e.document.project.input.clone(),
                e.document.state.project.input.flat_field().cloned(),
                digital_proxy_pixels(e, &uncorrected, &proxy, None),
            )
        });
        // The fixture really exercises an active GPU correction, not just saved settings.
        let corrected_pixels = app.read(|e| {
            digital_proxy_pixels(
                e,
                e.document.visit.canvas.ready.as_ref().unwrap(),
                e.document.visit.canvas.developed_proxy.as_ref().unwrap(),
                e.correction()
                    .prepared()
                    .map(|correction| correction.gpu.clone()),
            )
        });
        assert!(
            corrected_pixels
                .iter()
                .zip(&expected_pixels)
                .any(|(a, b)| (a[0] - b[0]).abs() > 0.01)
        );
        app.enter(|e, cx| {
            e.request_input(InputSettings::Digital {}, cx);
            assert_eq!(e.document.project.input, negative);
            assert!(e.dialogs.is_open());
            e.dialogs.answer_for_test("Switch stage");
        });
        app.pump();
        app.read(|e| {
            assert_eq!(e.document.project.input, InputSettings::Digital {});
            assert!(e.correction().prepared().is_none());
            assert!(e.document.project.input.flat_field().is_none());
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked()
                && !e.document.visit.source.pending()
                && !e.correction().pending()
                && e.document.visit.canvas.proxy_task.is_none()
        });
        app.read(|e| {
            assert_eq!(
                e.document.project.input,
                InputSettings::Digital {},
                "{}",
                e.status
            );
            assert!(e.correction().prepared().is_none() && !e.document.source);
            assert!(e.source_context().unwrap().correction.map().is_none());
            assert!(e.document.state.project.input.flat_field().is_none());
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Input stage")
            );
            let actual = digital_proxy_pixels(
                e,
                e.document.visit.canvas.ready.as_ref().unwrap(),
                e.document.visit.canvas.developed_proxy.as_ref().unwrap(),
                e.correction()
                    .prepared()
                    .map(|correction| correction.gpu.clone()),
            );
            assert_eq!(actual.len(), expected_pixels.len());
            for (a, b) in actual.iter().zip(&expected_pixels) {
                for channel in 0..3 {
                    assert!((a[channel] - b[channel]).abs() < 3e-5, "{a:?} vs {b:?}");
                }
            }
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        let cx = app.access();
        app.run_until(Duration::from_secs(15), |e| {
            let _ = e.correction();
            e.document.correction.observe(&cx);
            !e.interaction_blocked()
                && !e.document.visit.source.pending()
                && !e.correction().pending()
        });
        app.read(|e| {
            assert_eq!(e.document.project.input, negative, "{}", e.status);
            assert!(e.correction().prepared().is_some() && !e.document.source);
            assert_eq!(
                e.document.state.project.input.flat_field().cloned(),
                correction
            );
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Redo, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked()
                && !e.document.visit.source.pending()
                && !e.correction().pending()
        });
        app.enter(|e, cx| {
            assert_eq!(
                e.document.project.input,
                InputSettings::Digital {},
                "{}",
                e.status
            );
            assert!(e.correction().prepared().is_none());
            e.request_input(InputSettings::default(), cx);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked()
                && !e.document.visit.source.pending()
                && !e.correction().pending()
        });
        app.read(|e| {
            assert!(
                e.document.project.input.is_negative()
                    && e.document.source
                    && e.correction().prepared().is_none(),
                "{}",
                e.status
            );
            assert!(e.document.state.project.input.flat_field().is_none());
        });
    });
    scheduler.close();

    fn digital_proxy_pixels(
        e: &Editor,
        ready: &crate::editor::Ready,
        proxy: &crate::rendering::preview::GpuProxy,
        field: Option<Arc<crate::photographic::stages::flat_field::GpuFlatField>>,
    ) -> Vec<[f32; 4]> {
        use crate::rendering::preview::{PhotographRequest, ViewKernels};

        let services = e.source_services.as_ref().unwrap();
        let (device, queue) = (&services.device, &services.queue);
        let composition =
            crate::geometry::Composition::new(ready.area, Default::default(), Default::default())
                .unwrap();
        let mut frame = crate::frame_raster::FrameRaster::full(composition).unwrap();
        frame.output = proxy.size();

        let mut project = crate::project::Project {
            input: InputSettings::Digital {},
            ..Default::default()
        };
        project.rendering.grain.enabled = false;
        project.rendering.halation.enabled = false;
        let source = ready.record.clone().source;
        let metadata = crate::development_metadata::Metadata {
            entries: vec![crate::development_metadata::Entry {
                initial_photo: None,
                source: source.id,
                origin: ready.developed.path().to_owned(),
                development: ready.record.development.clone(),
            }],
        };
        let development = crate::development_metadata::Capture::for_source(
            &source,
            ready.developed.path(),
            ready.record.development.mode,
            &metadata,
        );
        let mut recipe = project
            .image_recipe_with_reference(
                &source,
                development.binding().unwrap(),
                ready.reference.clone().or(Some(
                    crate::exposure_reference::ReferenceExposure::Unavailable(
                        crate::exposure_reference::UnavailableReference::NoUsablePreview,
                    ),
                )),
                Some(development.orientation(&source).unwrap()),
            )
            .unwrap();
        recipe.neutral.correction = field.as_ref().map(|value| value.field().clone());
        let work = proxy
            .request_frame(
                pollster::block_on(ViewKernels::new(device)).unwrap(),
                frame,
                PhotographRequest::Recipe(Arc::new(recipe)),
                e.document.target(),
            )
            .unwrap();
        let view = pollster::block_on(work.produce(queue))
            .unwrap()
            .unwrap()
            .display()
            .unwrap();
        crate::preview_readback::frame_pixels(device, queue, &view)
    }
}

#[test]
fn failed_open_preserves_the_accepted_document_history_and_pixels() {
    let scheduler = source_loading::SourceLoader::new();
    let directory = tempfile::tempdir().unwrap();
    let destination = directory.path().join("candidate.antitone");
    let mut candidate = Document::default();
    candidate.import(&[path("patches.dng")]).unwrap();
    candidate
        .save(&destination, crate::project::Save::New)
        .unwrap();
    with_application(editor(scheduler.clone()), |app| {
        app.enter(|e, access| {
            e.open_project(destination.clone(), access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.files.opening() && !e.document.visit.source.pending()
        });
        let (snapshot, visit, native, store) = app.update(|e| {
            let before = e.history_snapshot();
            e.document
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 0.25;
            e.record_edit(before, "Exposure", None);
            (
                e.document.state.project.clone(),
                e.visit_lifetime(),
                e.document
                    .visit
                    .canvas
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed
                    .clone(),
                e.document.cache.clone(),
            )
        });
        app.enter(|e, access| {
            e.open_project(directory.path().join("missing.antitone"), access);
        });
        app.run_until(Duration::from_secs(15), |e| e.dialogs.is_open());
        app.update(|e| e.dialogs.answer_for_test("OK"));
        app.read(|e| {
            assert!(e.document_command_available());
            assert_eq!(e.document.state.project, snapshot);
            assert!(visit.upgrade().is_some());
            assert!(Arc::ptr_eq(
                &e.document.visit.canvas.ready.as_ref().unwrap().developed,
                &native
            ));
            assert!(Arc::ptr_eq(&store, &e.document.cache));
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Exposure")
            );
        });
    });
    scheduler.close();
}

#[test]
fn queued_import_is_retired_by_document_replacement() {
    let scheduler = source_loading::SourceLoader::new();
    let e = editor(scheduler.clone());
    let hold = crate::background::testing::pause();
    with_application(e, |app| {
        app.enter(|e, access| {
            e.add_raws(vec![path("patches.dng")], access);
        });
        app.pump();
        assert!(app.read(|e| e.document.importing.is_some() && e.editing()));
        app.enter(|e, _| {
            e.new_project();
        });
        app.pump();

        app.read(|e| {
            assert!(e.activities.view().is_none());
            assert!(!e.interaction_blocked());
        });
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert!(e.document.state.project.sources.is_empty());
            assert!(e.document.visit.canvas.ready.is_none());
            assert_eq!(e.status, "Project ready");
        });
    });
    scheduler.close();
}

#[test]
fn replacing_an_accepted_import_retires_its_pending_photo_delivery() {
    use crate::editor::source::provider_fixture::ProviderFixture;

    let scheduler = source_loading::SourceLoader::new();
    let mut e = editor(scheduler);
    let services = e.source_services.as_mut().unwrap();
    let (provider, held) =
        ProviderFixture::holding_after_acquisition(services.provider(None), |_, priority| {
            priority == source_loading::Priority::Foreground
        });
    services.sources = provider;
    with_application(e, |app| {
        app.enter(|e, access| e.add_raws(vec![path("patches.dng")], access));
        let request = held.wait_in(app, Duration::from_secs(10));
        assert!(request.key.path().ends_with("patches.dng"));
        held.allow_future();
        app.read(|e| {
            assert_eq!(e.document.project.sources.len(), 1);
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Import photos")
            );
            assert!(e.document.visit.canvas.ready.is_none() && !e.interaction_blocked());
        });
        app.enter(|e, _| e.new_project());
        app.run_until(Duration::from_secs(15), |_| request.is_retired());
        assert!(
            !request.resume(),
            "old photo delivery cannot update the new document"
        );
        app.pump();
        app.read(|e| {
            assert!(!e.interaction_blocked());
            assert!(
                e.document.state.project.sources.is_empty()
                    && e.document.visit.canvas.ready.is_none()
            );
        });
    });
}
