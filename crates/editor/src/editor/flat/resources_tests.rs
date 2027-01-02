use super::*;
use crate::{
    application::test_support::with_application,
    cancellation::Cancellation,
    editor::{
        correction::testing::Hold,
        export::{Draft, Kind, Scope},
        source::provider_fixture::ProviderFixture,
    },
};
use std::time::Duration;

fn fixture() -> Editor {
    let mut editor = crate::editor::tests::authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    let document = editor.document.accepted();
    let photo = &document.project.photos[0];
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            document.fixture_area(photo.id),
            [2, 2],
            vec![DVec3::new(1.1, 0.9, 1.05); 4],
        )
        .unwrap(),
    );
    let settings = FlatFieldSettings::new(photo.source.file_name().unwrap(), map);
    *editor
        .document
        .fixture()
        .project
        .input
        .flat_field_mut()
        .unwrap() = Some(settings);
    for id in document.project.photo_ids() {
        let mut fixture = editor.document.fixture();
        let source = fixture.project.photo_mut(id).unwrap();
        source.crop = Some(crate::crop::Crop {
            center: [200., 200.],
            size: [16, 16],
            angle: 0.,
        });
    }
    editor
}

fn draft(folder: &std::path::Path) -> Draft {
    let mut draft = Draft::new(OutputTarget::DisplayP3, folder.to_owned());
    draft.scope = Scope::All;
    draft.kind = Kind::Exr;
    draft
}

#[test]
fn export_and_source_acquisition_await_the_captured_correction_without_live_ui() {
    let editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let resources = editor.correction();
    assert!(resources.pending());
    let request = editor.capture_export(&draft(directory.path())).unwrap();
    let source = editor.capture_source_context().unwrap();
    let services = editor.output_services().unwrap();
    let settings = editor
        .document
        .accepted()
        .project
        .input
        .flat_field()
        .unwrap()
        .clone();
    // Readers retain their captured resource dependency, not the live editor or a UI waiter.
    drop(editor);
    pollster::block_on(async {
        let export = services.export_batch(request, Cancellation::default(), |_, _| {});
        let (summary, context) = futures_lite::future::zip(export, source).await;
        assert_eq!((summary.exported(), summary.failed()), (2, 0));
        let context = context.unwrap();
        let correction = resources.acquire().await.unwrap().unwrap();
        assert!(Arc::ptr_eq(
            context.correction.prepared().unwrap(),
            &correction
        ));
        assert_eq!(context.correction.map(), Some(&settings.map));
    });
    for name in ["roll-0.exr", "roll-1.exr"] {
        let image =
            exr::prelude::read_first_flat_layer_from_file(directory.path().join(name)).unwrap();
        assert_eq!([image.layer_data.size.0, image.layer_data.size.1], [16, 16]);
    }
}

#[test]
fn cancelling_cold_export_retires_acquisition_and_preserves_a_readers_correction() {
    let editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let resources = editor.correction();
    assert!(resources.pending());
    let source = editor.capture_source_context().unwrap();
    editor.document.cache.set_budget(0);
    // The reader still leases the first photo. Request only the cold second photo.
    let second = editor.document.accepted().project.photos[1].id;
    let mut request = editor.capture_export(&draft(directory.path())).unwrap();
    request.photos.retain(|photo| photo.id == second);
    assert!(request.photos[0].input.lease().is_none());
    let mut services = editor.output_services().unwrap();
    let (provider, held) = ProviderFixture::holding(services.captures.clone(), |_, _| true);
    services.captures = provider;
    with_application(editor, |app| {
        let cancelled = Cancellation::default();
        let worker_cancel = cancelled.clone();
        let export = app
            .access()
            .spawn(move |_| async move {
                services
                    .export_batch(request, worker_cancel, |_, _| {})
                    .await
            })
            .unwrap();
        let acquisition = held.wait_in(app, Duration::from_secs(10));
        assert!(!export.is_finished());
        cancelled.cancel();
        app.run_until(Duration::from_secs(5), |_| export.is_finished());
        let summary = export.get().expect("cancelled export settled");
        assert!(summary.stopped);
        assert!(summary.outcomes.is_empty());
        assert!(acquisition.is_retired());
        assert!(
            resources.pending(),
            "cancelled export never reached preparation"
        );

        let context = pollster::block_on(source).unwrap();
        let correction = pollster::block_on(resources.acquire()).unwrap().unwrap();
        assert!(Arc::ptr_eq(
            context.correction.prepared().unwrap(),
            &correction
        ));
    });
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
}

#[test]
fn cancelling_before_authoring_does_not_cancel_another_corrected_export() {
    let editor = fixture();
    let resources = editor.correction();
    let hold = Hold::default();
    let stopped_folder = tempfile::tempdir().unwrap();
    let kept_folder = tempfile::tempdir().unwrap();
    let capture = |folder: &std::path::Path| {
        let mut settings = draft(folder);
        settings.scope = Scope::Selected;
        let mut request = editor.capture_export(&settings).unwrap();
        let [photo] = request.photos.as_mut_slice() else {
            panic!("expected one selected export");
        };
        photo.hold_authoring = Some(hold.clone());
        request
    };
    let stopped_request = capture(stopped_folder.path());
    let kept_request = capture(kept_folder.path());
    let mut services = editor.output_services().unwrap();
    let map = resources.map().unwrap().clone();
    services.before_write = Some(Arc::new(move |photo| {
        assert!(Arc::ptr_eq(
            photo.recipe.neutral.source.correction().unwrap(),
            &map
        ));
        Ok(())
    }));
    drop(editor);

    with_application((), |app| {
        let stop = Cancellation::default();
        let cancelled = stop.clone();
        let other_services = services.clone();
        let stopped = app
            .access()
            .spawn(move |_| async move {
                services
                    .export_batch(stopped_request, cancelled, |_, _| {})
                    .await
            })
            .unwrap();
        let kept = app
            .access()
            .spawn(move |_| async move {
                other_services
                    .export_batch(kept_request, Cancellation::default(), |_, _| {})
                    .await
            })
            .unwrap();

        app.run_until(Duration::from_secs(10), |_| hold.entered() == 2);
        assert!(resources.pending());
        assert!(!stopped.is_finished() && !kept.is_finished());
        stop.cancel();
        app.run_until(Duration::from_secs(5), |_| stopped.is_finished());
        let summary = stopped.get().expect("cancelled export settled");
        assert!(summary.stopped && summary.outcomes.is_empty());
        assert!(resources.pending() && !kept.is_finished());

        hold.release();
        app.run_until(Duration::from_secs(10), |_| kept.is_finished());
        let summary = kept.get().expect("surviving export settled");
        assert!(!summary.stopped);
        assert_eq!((summary.exported(), summary.failed()), (1, 0));
        assert!(
            resources.pending(),
            "export does not need the editor's correction waiter"
        );
    });

    assert_eq!(std::fs::read_dir(stopped_folder.path()).unwrap().count(), 0);
    let output = std::fs::read_dir(kept_folder.path())
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let image = exr::prelude::read_first_flat_layer_from_file(output).unwrap();
    assert_eq!([image.layer_data.size.0, image.layer_data.size.1], [16, 16]);
}

#[test]
fn undo_restores_values_while_an_independent_reader_keeps_departed_preparation() {
    use crate::editor::history::Direction;

    let editor = fixture();
    let before = editor.document.accepted().project.clone();
    let resources = editor.correction();
    let source = editor.capture_source_context().unwrap();
    assert!(resources.pending());
    let mut changed = editor.document.capture();
    let settings = changed
        .project
        .input
        .flat_field_mut()
        .unwrap()
        .as_mut()
        .unwrap();
    settings.map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            settings.map.area(),
            [2, 2],
            vec![DVec3::splat(1.2); 4],
        )
        .unwrap(),
    );
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.start_correction(changed, cx));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.interaction_blocked()
        });
        app.read(|editor| {
            assert_ne!(editor.document.accepted().project, before);
            assert!(editor.correction().prepared().is_some());
        });
        assert!(resources.pending());
        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.history_label(Direction::Redo), Some("Correction"));
            assert!(!editor.interaction_blocked());
        });
        assert!(
            resources.pending(),
            "history does not need the departed reader's map"
        );
        let context = pollster::block_on(source).unwrap();
        let prepared = pollster::block_on(resources.acquire()).unwrap().unwrap();
        assert!(Arc::ptr_eq(
            context.correction.prepared().unwrap(),
            &prepared
        ));
        assert_eq!(
            context.correction.map(),
            before.input.flat_field().map(|settings| &settings.map)
        );
        app.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn import_completes_independently_of_lazy_correction_preparation() {
    let editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let added = directory.path().join("added.dng");
    std::fs::copy(
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/roll-0.dng"),
        &added,
    )
    .unwrap();
    let resources = editor.correction();
    assert!(resources.pending());
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.add_raws(vec![added], cx));
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.importing.is_none()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project.photos.len(), 3);
            assert!(editor.correction().pending());
            assert!(resources.pending());
        });
        app.enter(|editor, cx| editor.display_correction(&cx.executor()));
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.correction().pending()
        });
        let prepared = pollster::block_on(resources.acquire()).unwrap().unwrap();
        app.read(|editor| {
            assert!(Arc::ptr_eq(
                editor.correction().prepared().unwrap(),
                &prepared,
            ))
        });
    });
}
