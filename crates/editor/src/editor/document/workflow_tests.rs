use super::*;
use std::sync::Arc;
#[cfg(target_os = "macos")]
mod rebase_exposure;
use crate::{
    application::test_support::with_application,
    editor::{capture_loading, document::Document, tests::fixture},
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

fn editor(scheduler: capture_loading::CaptureLoader) -> Editor {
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

    editor.set_capture_backend(Some(scheduler.provider(None)), None);
    editor.display.renderer =
        Some(crate::editor::display::DisplayFixture::for_device(&device).renderer(&queue));
    editor.document.view().preview_mut().working =
        crate::editor::working_view::WorkingView::new(editor.display.renderer.clone().unwrap());
    editor
}

#[test]
fn ordinary_photo_loading_retains_the_native_lease_in_the_fresh_document_cache() {
    let scheduler = capture_loading::CaptureLoader::new();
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
            !e.document.files.opening() && !e.document.view().loading()
        });
        app.read(|e| {
            assert!(previous.upgrade().is_none());
            assert!(!previous.ptr_eq(&Arc::downgrade(&e.document.cache)));
            let ready = e.document.view().loaded().expect("opened source ready");
            let key = ready.key().inputs().first();
            let cached = e.document.cache.get(key).unwrap();
            assert!(Arc::ptr_eq(&cached, ready.inputs().first()));
        });
        drop(snapshot);
    });
    scheduler.close();
}

#[test]
fn import_history_correction_and_new_run_without_backend_or_painting() {
    let scheduler = capture_loading::CaptureLoader::new();
    with_application(editor(scheduler.clone()), |app| {
        app.enter(|e, access| {
            e.add_raws(vec![path("patches.dng")], access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        let (accepted, selected, visit) = app.read(|e| {
            assert!(e.document.view().loaded().is_some(), "{}", e.status);
            assert_eq!(e.document.accepted().project.photos.len(), 1);
            assert!(e.document.dirty());
            (
                e.document.accepted().project.clone(),
                e.document.view().id(),
                e.visit_lifetime(),
            )
        });
        app.enter(|e, access| {
            e.start_correction(e.document.capture(), access);
        });
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert_eq!(e.document.accepted().project, accepted);
            assert_eq!(e.document.view().id(), selected);
            assert!(visit.is_live());
        });
        app.enter(|e, access| {
            e.restore_history(crate::editor::history::Direction::Undo, access);
        });
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert!(
                e.document.accepted().project.photos.is_empty(),
                "status={} undo={:?}",
                e.status,
                e.history_label(crate::editor::history::Direction::Undo)
            );
            assert!(e.document.view().loaded().is_none());
        });
        app.enter(|e, access| {
            e.restore_history(crate::editor::history::Direction::Redo, access);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading() && !e.correction().pending()
        });
        app.read(|e| {
            assert_eq!(e.document.accepted().project, accepted);
            assert!(e.document.view().loaded().is_some());
        });
        let cache = app.read(|e| Arc::downgrade(&e.document.cache));
        app.enter(|e, _| {
            e.new_project();
        });
        app.run_until(Duration::from_secs(15), |e| !e.interaction_blocked());
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project,
                crate::project::Project::default()
            );
            assert!(!e.document.dirty());
            assert!(e.document.view().loaded().is_none());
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
fn input_stage_switch_and_history_apply_each_photographs_transform_to_one_capture() {
    use crate::processing::InputSettings;
    let directory = tempfile::tempdir().unwrap();
    let original = std::fs::read(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
    )
    .unwrap();
    let red = directory.path().join("red-neutral.dng");
    std::fs::write(&red, super::super::tests::dng_with_red_as_shot(&original)).unwrap();
    let alternate = crate::scan::LoadedCapture::open(&red).unwrap();
    assert_ne!(
        alternate.info().transforms.as_shot.unwrap(),
        alternate.info().transforms.unity
    );
    let scheduler = capture_loading::CaptureLoader::new();
    with_application(editor(scheduler.clone()), |app| {
        app.enter(|e, cx| e.add_raws(vec![path("patches.dng"), red], cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        let baseline = app.read(|e| e.document.accepted().project.photos.clone());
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
                !e.interaction_blocked()
                    && e.document.input_change.is_none()
                    && !e.document.view().loading()
            });
            let (snapshot, provider) = app.read(|e| {
                assert_eq!(e.document.accepted().project.input, target, "{}", e.status);
                assert_eq!(
                    e.document.accepted().project.photos,
                    baseline,
                    "switching does not rewrite saved photos"
                );
                (e.document.capture(), e.capture_provider().unwrap())
            });
            for id in snapshot.project.photo_ids() {
                let source = pollster::block_on(
                    crate::editor::source::acquire(&snapshot, id, provider.clone()).unwrap(),
                )
                .unwrap();
                assert_eq!(source.key(), &snapshot.source_key(id).unwrap());
                assert_eq!(
                    *source.key().capture_info().unwrap(),
                    source.inputs().first().info()
                );
                let transforms = source.transforms();
                let recipe = snapshot.image_recipe(id).unwrap();
                let expected = if target.is_negative() {
                    transforms.unity
                } else {
                    let reference = snapshot.exposure_slot(id).get().unwrap();
                    transforms.as_shot.unwrap() * reference.ev().exp2()
                };
                assert_eq!(
                    recipe.neutral.processing_transform().unwrap().1.matrix(),
                    expected
                );
            }
            app.read(|e| {
                assert_eq!(e.document.accepted().project.photos, baseline);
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

    let scheduler = capture_loading::CaptureLoader::new();

    with_application(editor(scheduler.clone()), |app| {
        app.enter(|e, cx| e.add_raws(vec![path("patches.dng")], cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        app.enter(|e, cx| {
            assert!(e.document.view().loaded().is_some(), "{}", e.status);
            e.set_dmin(Some(glam::DVec3::splat(0.6)));
            e.document.view().set_source(false);

            let mut candidate = e.document.capture();
            let photo = candidate
                .project
                .photo(e.document.view().id().unwrap())
                .unwrap();
            let map = Arc::new(
                FlatField::from_nodes(
                    candidate.fixture_area(photo.id),
                    [2, 2],
                    vec![glam::DVec3::splat(2.); 4],
                )
                .unwrap(),
            );
            let field = FlatFieldSettings::new(photo.source.file_name().unwrap(), map);
            *candidate.project.input.flat_field_mut().unwrap() = Some(field);
            e.start_correction(candidate, cx);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading() && !e.correction().pending()
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.document.view().preview().preparing_proxy()
        });
        let (negative, correction, expected_pixels) = app.read(|e| {
            assert!(e.correction().prepared().is_some(), "{}", e.status);
            let preview = e.display.renderer.as_ref().unwrap();
            let cold =
                crate::editor::display::DisplayFixture::for_device(preview.evaluation().device());
            let uncorrected = crate::editor::prepare_photo(
                &e.document.accepted(),
                e.document.view().id().unwrap(),
                &crate::capture::CaptureLoader::new(),
                None,
            );
            let proxy = crate::editor::tests::fixture_proxy(
                &cold.renderer(preview.queue()),
                Arc::new(crate::editor::tests::camera_proxy(&uncorrected)),
                uncorrected.key(),
            );
            (
                e.document.accepted().project.input.clone(),
                e.document.accepted().project.input.flat_field().cloned(),
                proxy_pixels(e, &uncorrected, &proxy, InputSettings::Digital {}),
            )
        });
        // Only a scan can carry correction. Compare identical film recipes
        // before checking that switching to Digital drops the live map.
        app.read(|e| {
            let ready = e.document.view().loaded().unwrap();
            e.document.view().supply_camera_proxy();
            let preview = e.document.view().preview();
            let proxy = preview.developed_proxy().unwrap();
            let corrected = proxy_pixels(e, &ready, proxy, negative.clone());
            let mut bypass = negative.clone();
            *bypass.flat_field_mut().unwrap() = None;
            let uncorrected = proxy_pixels(e, &ready, proxy, bypass);
            assert!(
                corrected
                    .iter()
                    .zip(&uncorrected)
                    .any(|(a, b)| (a[0] - b[0]).abs() > 0.01)
            );
        });
        app.enter(|e, cx| {
            e.request_input(InputSettings::Digital {}, cx);
            assert_eq!(e.document.accepted().project.input, negative);
            assert!(e.dialogs.is_open());
            e.dialogs.answer_for_test("Switch stage");
        });
        app.pump();
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project.input,
                InputSettings::Digital {}
            );
            assert!(e.correction().prepared().is_none());
            assert!(e.document.accepted().project.input.flat_field().is_none());
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked()
                && !e.document.view().loading()
                && !e.correction().pending()
                && !e.document.view().preview().preparing_proxy()
        });
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project.input,
                InputSettings::Digital {},
                "{}",
                e.status
            );
            assert!(e.correction().prepared().is_none() && !e.document.view().showing_source());
            assert!(e.source_context().unwrap().correction.map().is_none());
            assert!(e.document.accepted().project.input.flat_field().is_none());
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Input stage")
            );
            e.document.view().supply_camera_proxy();
            let actual = proxy_pixels(
                e,
                &e.document.view().loaded().unwrap(),
                e.document.view().preview().developed_proxy().unwrap(),
                e.document.accepted().project.input.clone(),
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
            !e.interaction_blocked()
                && !e.document.view().loading()
                && !e.display_correction(&cx.executor()).pending()
        });
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project.input,
                negative,
                "{}",
                e.status
            );
            assert!(e.correction().prepared().is_some() && !e.document.view().showing_source());
            assert_eq!(
                e.document.accepted().project.input.flat_field().cloned(),
                correction
            );
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Redo, cx));
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading() && !e.correction().pending()
        });
        app.enter(|e, cx| {
            assert_eq!(
                e.document.accepted().project.input,
                InputSettings::Digital {},
                "{}",
                e.status
            );
            assert!(e.correction().prepared().is_none());
            e.request_input(InputSettings::default(), cx);
        });
        app.run_until(Duration::from_secs(15), |e| {
            !e.interaction_blocked() && !e.document.view().loading() && !e.correction().pending()
        });
        app.read(|e| {
            assert!(
                e.document.accepted().project.input.is_negative()
                    && e.document.view().showing_source()
                    && e.correction().prepared().is_none(),
                "{}",
                e.status
            );
            assert!(e.document.accepted().project.input.flat_field().is_none());
        });
    });
    scheduler.close();

    fn proxy_pixels(
        e: &Editor,
        ready: &crate::source_recipe::LoadedSource,
        proxy: &crate::rendering::preview::GpuCaptureProxy,
        input: InputSettings,
    ) -> Vec<[f32; 4]> {
        use crate::rendering::preview::PhotographRequest;

        let preview = e.display.renderer.as_ref().unwrap();
        let (device, queue) = (preview.evaluation().device(), preview.queue());
        let composition =
            crate::geometry::Composition::new(ready.area(), Default::default(), Default::default())
                .unwrap();
        let mut frame = crate::frame_raster::FrameRaster::full(composition).unwrap();
        frame.output = proxy.size();

        let mut project = crate::project::Project {
            input,
            ..Default::default()
        };
        project.rendering.grain.enabled = false;
        project.rendering.halation.enabled = false;
        let document = e.document.accepted();
        let source = document
            .project
            .photo(e.document.view().id().unwrap())
            .unwrap();
        let facts = document.photo_facts(source);
        let reference = facts.reference.get().cloned().unwrap_or(
            crate::exposure_reference::ReferenceExposure::Unavailable(
                crate::exposure_reference::UnavailableReference::NoUsablePreview,
            ),
        );
        let recipe = project
            .image_recipe_from_source(
                source,
                crate::source_recipe::SourceRecipe::from_key(ready.key()),
                Some(reference),
                facts.initial_orientation(),
            )
            .unwrap();
        let view = pollster::block_on(preview.request_frame(
            proxy,
            frame,
            PhotographRequest::Recipe(Arc::new(recipe)),
            e.document.target(),
        ))
        .unwrap();
        crate::preview_readback::frame_pixels(device, queue, &view)
    }
}

#[test]
fn failed_open_preserves_the_accepted_document_history_and_pixels() {
    let scheduler = capture_loading::CaptureLoader::new();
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
            !e.document.files.opening() && !e.document.view().loading()
        });
        let (snapshot, visit, native, store) = app.update(|e| {
            let before = e.history_snapshot();
            e.document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 0.25;
            e.record_edit(before, "Exposure", None);
            (
                e.document.accepted().project.clone(),
                e.visit_lifetime(),
                e.document.view().loaded().unwrap(),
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
            assert_eq!(e.document.accepted().project, snapshot);
            assert!(visit.is_live());
            assert!(Arc::ptr_eq(&e.document.view().loaded().unwrap(), &native));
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
    let scheduler = capture_loading::CaptureLoader::new();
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
            assert!(e.document.accepted().project.photos.is_empty());
            assert!(e.document.view().loaded().is_none());
            assert_eq!(e.status.get(), "Project ready");
        });
    });
    scheduler.close();
}

#[test]
fn replacing_an_accepted_import_retires_its_pending_photo_delivery() {
    use crate::editor::source::provider_fixture::ProviderFixture;

    let scheduler = capture_loading::CaptureLoader::new();
    let mut e = editor(scheduler);
    let (provider, held) = ProviderFixture::holding_after_acquisition(
        e.capture_backend.clone().unwrap(),
        |_, priority| priority == capture_loading::Priority::Foreground,
    );
    e.set_capture_backend(Some(provider), None);
    with_application(e, |app| {
        app.enter(|e, access| e.add_raws(vec![path("patches.dng")], access));
        let request = held.wait_in(app, Duration::from_secs(10));
        assert!(request.key.path().ends_with("patches.dng"));
        held.allow_future();
        app.read(|e| {
            assert_eq!(e.document.accepted().project.photos.len(), 1);
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Import photos")
            );
            assert!(e.document.view().loaded().is_none() && !e.interaction_blocked());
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
                e.document.accepted().project.photos.is_empty()
                    && e.document.view().loaded().is_none()
            );
        });
    });
}
