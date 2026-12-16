use super::*;
use crate::editor::{
    analysis::{
        Outcome,
        preparation_tests::{fixture_document, observed},
        testing::AuthoredRebate,
    },
    display::DisplayFixture,
    source::Services,
};
use std::sync::atomic::Ordering;

fn cacheless_editor() -> (
    Editor,
    crate::editor::analysis::preparation_tests::ObservedSources,
    Arc<std::sync::atomic::AtomicUsize>,
    tempfile::TempDir,
) {
    let (document, directory, device, queue) = fixture_document();
    let (loader, loads) = observed();
    let mut editor = Editor::new(&device, &queue);
    editor.document = document.into();
    editor.document.cache.set_budget(0);
    editor.source_services = Some(Services::fixture_with_provider(
        loader.provider(),
        &device,
        &queue,
        &DisplayFixture::for_device(&device),
    ));
    AuthoredRebate::Roll.install(&mut editor);
    (editor, loader, loads, directory)
}

fn estimate_result(
    editor: &Editor,
) -> impl Future<Output = (roll_fit::Request, ResultEstimate)> + use<> {
    let document = editor.document.capture();
    let cancelled = Cancellation::default();
    let areas = roll_fit::assemble_review(&document, || false, |_, _| {})
        .unwrap()
        .unwrap();
    let request = roll_fit::Request { document, areas };
    let services = editor.source_services.as_ref().unwrap();
    let evaluation = services.evaluation.clone();
    let queue = services.queue.clone();
    let resources = roll_fit::Resources {
        correction: editor.correction(),
        hold_correction: None,
        sources: editor.source_provider().unwrap(),
        sampling_inputs: editor.document.sampling_inputs.access(),
        initialization: editor.document.initialization.clone(),
    };
    let analysis = editor.document.photo_analysis.access();
    async move {
        let fit = analysis
            .estimate(
                request.clone(),
                evaluation,
                queue,
                resources,
                &cancelled,
                None,
            )
            .await;
        (request, fit)
    }
}

fn estimate(
    editor: &Editor,
) -> impl Future<Output = (roll_fit::Request, Arc<roll_fit::Estimate>)> + use<> {
    let estimate = estimate_result(editor);
    async move {
        let (request, fit) = estimate.await;
        (request, fit.unwrap().unwrap())
    }
}

fn forwards(editor: &Editor) -> usize {
    editor
        .document
        .photo_analysis
        .state
        .borrow()
        .photos
        .forwards()
}

#[test]
fn cancellation_acknowledges_the_worker_only_when_it_is_the_last_waiter() {
    use futures_lite::future::poll_once;
    use std::{sync::mpsc, time::Duration};

    for shared in [false, true] {
        pollster::block_on(async {
            let stop = Cancellation::default();
            let worker_stop = stop.clone();
            let (entered, observed) = futures_channel::oneshot::channel();
            let (release, resume) = mpsc::channel();
            let work = async move {
                crate::background::compute(&worker_stop, move || {
                    entered.send(()).unwrap();
                    resume.recv_timeout(Duration::from_secs(30)).unwrap();
                    Ok(())
                })
                .await
                .map_err(|error| error.to_string())?;
                Ok(None)
            }
            .boxed_local()
            .shared();
            let flight = Rc::new(Flight {
                work,
                stop: stop.clone(),
            });
            let first = Cancellation::default();
            let second = Cancellation::default();
            let remaining = shared.then(|| Box::pin(flight.clone().wait(&second)));
            let mut exclusive = Box::pin(flight.wait(&first));
            assert!(poll_once(&mut exclusive).await.is_none());
            observed.await.unwrap();
            first.cancel();
            assert_eq!(poll_once(&mut exclusive).await.is_some(), shared);
            assert_eq!(stop.is_cancelled(), !shared);
            release.send(()).unwrap();
            if let Some(remaining) = remaining {
                assert!(remaining.await.unwrap().is_none());
            } else {
                assert!(exclusive.await.unwrap().is_none());
            }
        });
    }
}

#[test]
fn analyze_and_auto_orient_share_both_heads_in_either_order_and_when_overlapping() {
    // Match the installed inversion to an independent fit of the same authored roll.
    // None of the tested documents starts with retained samples or predictions.
    let installed = {
        let (editor, loader, _, _directory) = cacheless_editor();
        let (_, fit) = pollster::block_on(estimate(&editor));
        loader.close();
        fit.negative()
    };
    for order in 0..3 {
        let (mut editor, loader, loads, _directory) = cacheless_editor();
        editor.document.project.input = installed.into();
        let before = editor.document.project.clone();
        let turns = editor
            .prepare_photo_turns(Cancellation::default(), None)
            .unwrap();
        let analyzed = estimate(&editor);
        let ((request, fit), turns) = match order {
            0 => {
                let turns = pollster::block_on(turns).unwrap();
                assert_eq!(editor.document.project, before);
                (pollster::block_on(analyzed), turns)
            }
            1 => {
                let (request, fit) = pollster::block_on(analyzed);
                assert!(
                    Outcome::from_estimate(&request, &fit, || true)
                        .unwrap()
                        .is_none()
                );
                // A cancelled grade does not retire predictions for other consumers.
                ((request, fit), pollster::block_on(turns).unwrap())
            }
            _ => {
                let (analyzed, turns) =
                    pollster::block_on(futures_lite::future::zip(analyzed, turns));
                (analyzed, turns.unwrap())
            }
        };
        assert_eq!(fit.negative(), installed);
        assert_eq!(forwards(&editor), 2);
        assert_eq!(loads.load(Ordering::Relaxed), 2);
        assert_eq!(turns.poses.len(), 2);
        assert!(editor.photo_turns_current(&turns));
        assert_eq!(editor.document.project, before);

        let outcome = Outcome::from_estimate(&request, &fit, || false)
            .unwrap()
            .unwrap();
        let grade = outcome.project(&before);
        assert_ne!(grade.input.film_baseline().exposure, 0.);
        assert!(grade.sources.iter().all(|source| {
            source.adjustment_layers.as_ref().unwrap().records()[0]
                .adjustment
                .grade
                .exposure
                == 0.
        }));
        let mut accepted = editor.document.capture();
        accepted.project = grade.into();
        // These edits are downstream of fixed-pose inference.
        *accepted.project.input.film_baseline_mut().unwrap() = Default::default();
        accepted.project.sources[0]
            .orientation
            .get_or_insert_default()
            .turn_clockwise();
        accepted.project.sources.reverse();
        editor.document.install(accepted);
        assert!(editor.photo_turns_current(&turns));
        let (_, reused) = pollster::block_on(estimate(&editor));
        assert!(Arc::ptr_eq(&fit, &reused));
        let reused_turns = pollster::block_on(
            editor
                .prepare_photo_turns(Cancellation::default(), None)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(reused_turns.poses, turns.poses);
        assert_eq!(forwards(&editor), 2);
        assert_eq!(loads.load(Ordering::Relaxed), 2);
        if order == 2 {
            use crate::project_fixtures::ProjectFixture;
            editor
                .document
                .project
                .set_dmin(Some((installed.calibration.dmin * 1.05).to_array()));
            assert!(!editor.photo_turns_current(&turns));
            let changed_turns = pollster::block_on(
                editor
                    .prepare_photo_turns(Cancellation::default(), None)
                    .unwrap(),
            )
            .unwrap();
            assert!(editor.photo_turns_current(&changed_turns));
            // Analyze's provisional fit is still valid, but it does not supply these turns.
            let (_, reused_fit) = pollster::block_on(estimate(&editor));
            assert!(Arc::ptr_eq(&fit, &reused_fit));
            pollster::block_on(
                editor
                    .prepare_photo_turns(Cancellation::default(), None)
                    .unwrap(),
            )
            .unwrap();
            assert_eq!(forwards(&editor), 4);

            editor.document.project.set_gamma(0.9);
            assert!(!editor.photo_turns_current(&changed_turns));
            let (_, refitted) = pollster::block_on(estimate(&editor));
            assert!(!Arc::ptr_eq(&fit, &refitted));
            assert_eq!(forwards(&editor), 6);
            assert_eq!(loads.load(Ordering::Relaxed), 2);
        }
        loader.close();
    }
}

#[test]
fn an_installed_inversion_can_orient_a_roll_without_clear_rebate() {
    let (mut editor, loader, loads, _directory) = cacheless_editor();
    let mut metadata = (*editor.document.spatial.ready()).clone();
    for row in &mut metadata.roll.as_mut().unwrap().sources {
        let mut sampling = serde_json::to_value(&row.sampling).unwrap();
        let cells = sampling["film_support"]["cells"].as_str().unwrap();
        sampling["film_support"]["cells"] = serde_json::Value::String(cells.replace('C', "A"));
        row.sampling = serde_json::from_value(sampling).unwrap();
    }
    editor.document.spatial = crate::spatial_metadata::Store::restored(metadata);
    let before = editor.document.project.clone();
    assert!(editor.can_auto_orient());
    let turns = pollster::block_on(
        editor
            .prepare_photo_turns(Cancellation::default(), None)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(turns.poses.len(), 2);
    assert!(editor.photo_turns_current(&turns));
    assert_eq!(forwards(&editor), 2);

    let (_, fit) = pollster::block_on(estimate_result(&editor));
    assert_eq!(
        fit.unwrap().unwrap().base_source,
        crate::roll_analysis::gpu::fit::BaseSource::PictureShadows
    );
    assert_eq!(
        editor.document.project, before,
        "orientation evidence may not install a grade"
    );
    // The fitted shadow reference differs from the installed inversion used for orientation.
    assert_eq!(forwards(&editor), 4);
    let _ = pollster::block_on(estimate(&editor));
    assert_eq!(forwards(&editor), 4);
    assert_eq!(loads.load(Ordering::Relaxed), 2);
    loader.close();
}

#[test]
fn undoing_an_import_releases_its_camera_grids_and_the_old_roll_estimate() {
    use crate::{application::test_support::with_application, editor::history::Direction};

    let (mut editor, loader, _, _directory) = cacheless_editor();
    let sources = &editor.document.project.sources;
    let removed = sources[1].id;
    editor.document.visit.current_source = Some(sources[0].id);
    let mut before = editor.document.project.clone();
    before.remove_from_filmstrip(removed).unwrap();
    editor.record_edit(before, "Add scan", None);

    let (_, fit) = pollster::block_on(estimate(&editor));
    let released_fit = Arc::downgrade(&fit);
    drop(fit);
    let key = editor.document.source_key(removed).unwrap();
    let raster = editor.document.sampling_inputs.get(removed, &key).unwrap();
    let released_raster = Arc::downgrade(&raster);
    drop(raster);
    assert!(released_fit.upgrade().is_some() && released_raster.upgrade().is_some());
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.restore_history(Direction::Undo, cx));
        app.read(|editor| assert!(!editor.document.project.contains_source(removed)));
        assert!(released_fit.upgrade().is_none());
        assert!(released_raster.upgrade().is_none());
    });
    loader.close();
}
