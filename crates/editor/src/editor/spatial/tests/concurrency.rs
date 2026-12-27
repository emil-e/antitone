use super::*;
use crate::editor::source::provider_fixture::HeldSource;
use crate::source::Priority;

fn held_preparation(photos: usize, load_limit: usize) -> (Editor, HeldSources, tempfile::TempDir) {
    let files = tempfile::tempdir().unwrap();
    let fixture_root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw");
    let paths: Vec<_> = (0..photos)
        .map(|index| {
            let path = files.path().join(format!("source-{index}.dng"));
            std::fs::copy(fixture_root.join(format!("roll-{}.dng", index % 2)), &path).unwrap();
            path
        })
        .collect();
    let editor = authored_fixture(&[]);
    let mut editor = crate::editor::tests::complete_document_operation(editor, LIMIT, |e, cx| {
        e.add_raws(paths, cx)
    });
    assert!(
        editor.document.view().loaded().is_some(),
        "{}",
        editor.status
    );
    editor.document.cache.set_budget(0);
    editor.replace_photo_scope(editor.document.selected_id());
    let requests = AtomicUsize::new(0);
    let backend = ProviderFixture::observing(
        source_loading::SourceLoader::new().provider(None),
        move |key, _| {
            assert!(
                requests.fetch_add(1, Ordering::SeqCst) < load_limit,
                "unexpected acquisition: {:?}",
                key.path()
            );
        },
    );
    let (provider, control) = ProviderFixture::holding_after_acquisition(backend, |_, _| true);
    editor.set_source_backend(Some(provider), None);
    (editor, control, files)
}

fn await_two_sources(
    app: &mut TestApplication<'_, Editor>,
    holds: &HeldSources,
) -> [HeldSource; 2] {
    let a = holds.wait_in(app, LIMIT);
    let b = holds.wait_in(app, LIMIT);
    let mut requests = [a, b];
    requests.sort_by(|a, b| a.key.path().cmp(b.key.path()));
    for (request, name) in requests.iter().zip(["source-0.dng", "source-1.dng"]) {
        assert!(
            request.key.path().ends_with(name),
            "unexpected path: {:?}",
            request.key.path()
        );
        assert_eq!(request.priority, Priority::Foreground);
    }
    assert!(
        holds.take().is_none(),
        "preparation may only overlap two sources"
    );
    requests
}

fn assert_no_regions(
    app: &mut TestApplication<'_, Editor>,
    waiter: impl Future<Output = Option<Arc<Metadata>>>,
) {
    let mut waiter = std::pin::pin!(waiter);
    let deadline = Instant::now() + LIMIT;
    loop {
        app.pump();
        if let Some(regions) =
            futures_lite::future::block_on(futures_lite::future::poll_once(&mut waiter))
        {
            assert!(regions.is_none());
            return;
        }
        assert!(Instant::now() < deadline, "region waiter was not retired");
        std::thread::yield_now();
    }
}

#[test]
fn cancelling_two_acquired_sources_withholds_regions_and_camera_evidence() {
    let (editor, holds, _files) = held_preparation(4, 2);
    let accepted = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        // Request the real document producer without requiring a selected-source lease.
        let waiter = app.enter(|e, cx| e.regions().prepare(&e.context(cx)).unwrap());
        let [first, sibling] = await_two_sources(app, &holds);
        app.update(|editor| assert!(editor.document.photos.spatial.cancel()));
        assert_no_regions(app, waiter);
        let (entered, done) = mpsc::channel();
        let unrelated = app
            .access()
            .spawn(move |_| async move {
                crate::background::run(move |_| entered.send(()).unwrap())
                    .await
                    .unwrap();
            })
            .unwrap();
        app.run_until(LIMIT, |_| done.try_recv().is_ok());
        assert!(first.is_retired() && sibling.is_retired());
        assert!(!first.resume() && !sibling.resume());
        assert!(holds.take().is_none());
        app.pump();
        app.read(|e| {
            assert_eq!(e.document.accepted().project, accepted);
            assert!(e.document.photos.spatial.ready().roll.is_none());
            assert_eq!(e.document.photos.sampling_inputs.retained_bytes(), 0);
            assert!(!e.document.photos.spatial.preparing());
        });
        drop(unrelated);
    });
}

#[test]
fn failed_region_preparation_keeps_a_grid_already_captured_by_the_document() {
    let (editor, holds, _files) = held_preparation(2, 3);
    let first_id = editor.document.accepted().project.sources[0].id;
    with_application(editor, |app| {
        let waiter = app.enter(|e, cx| e.regions().prepare(&e.context(cx)).unwrap());
        let [first, sibling] = await_two_sources(app, &holds);
        let key = first.key.clone();
        assert!(first.resume());
        app.run_until(LIMIT, |e| {
            e.document
                .photos
                .sampling_inputs
                .get(first_id, &key)
                .is_some()
        });
        let pixels = app.read(|e| {
            e.document
                .photos
                .sampling_inputs
                .get(first_id, &key)
                .unwrap()
        });
        assert!(sibling.complete(Err(crate::source::Error::Acquisition(
            "authored sibling failure".into(),
        ))));
        app.run_until(LIMIT, |e| !e.document.photos.spatial.preparing());
        assert_no_regions(app, waiter);
        app.read(|e| {
            assert!(e.document.photos.spatial.ready().roll.is_none());
            assert!(
                e.status.get().contains("authored sibling failure"),
                "{}",
                e.status
            );
            assert!(Arc::ptr_eq(
                &pixels,
                &e.document
                    .photos
                    .sampling_inputs
                    .get(first_id, &key)
                    .unwrap()
            ));
        });

        let _retry = app.enter(|e, cx| e.regions().prepare(&e.context(cx)).unwrap());
        let pending = holds.wait_in(app, LIMIT);
        assert!(
            pending.key.path().ends_with("source-1.dng"),
            "retry must reuse the valid grid"
        );
        assert!(pending.resume());
        app.run_until(LIMIT, |e| !e.document.photos.spatial.preparing());
        app.read(|e| {
            assert!(
                e.document.photos.spatial.ready().roll.is_some(),
                "{}",
                e.status
            )
        });
    });
}

#[test]
fn acquisition_failure_retires_the_sibling_without_delivering_its_lease_or_publishing() {
    let (editor, holds, _files) = held_preparation(4, 2);
    let accepted = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        let waiter = app.enter(|e, cx| e.regions().prepare(&e.context(cx)).unwrap());
        let [first, sibling] = await_two_sources(app, &holds);
        assert!(first.complete(Err(crate::source::Error::Acquisition(
            "authored acquisition failure".into()
        ))));
        app.run_until(LIMIT, |e| !e.document.photos.spatial.preparing());
        assert_no_regions(app, waiter);
        app.read(|e| {
            assert!(
                e.status.get().contains("authored acquisition failure"),
                "{}",
                e.status
            );
            assert_eq!(e.document.accepted().project, accepted);
            assert!(e.document.photos.spatial.ready().roll.is_none());
            assert_eq!(e.document.photos.sampling_inputs.retained_bytes(), 0);
        });
        assert!(sibling.is_retired());
        assert!(!sibling.resume());
        assert!(holds.take().is_none());
        app.pump();
    });
}
