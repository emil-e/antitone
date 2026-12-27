use super::*;
use crate::editor::{Document, Editor, auto_crop, crop_editor::tests::request_auto_crop};
use crate::{
    application::test_support::{TestApplication, with_application},
    editor::{
        analysis, history,
        source::provider_fixture::{HeldSources, ProviderFixture},
        source_loading,
        tests::authored_fixture,
    },
    source::SourceProvider,
};
use std::sync::Mutex;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

mod concurrency;
mod consumers;
mod standalone;

const LIMIT: Duration = Duration::from_secs(30);

// Supply numerical output, not an editor completion: callers still await the real preparation task.
fn programmed(editor: &mut Editor) -> oneshot::Sender<Result<Option<Metadata>, String>> {
    let (send, receive) = oneshot::channel();
    editor.document.photos.spatial.set_reply(receive);
    send
}

#[derive(Clone)]
struct ObservedSources {
    loader: source_loading::SourceLoader,
    backend: Arc<dyn SourceProvider>,
}

impl ObservedSources {
    fn close(&self) {
        self.loader.close();
    }
}

fn fixture(sources: ObservedSources) -> Editor {
    fixture_with_provider(sources.backend)
}

fn fixture_with_provider(provider: Arc<dyn SourceProvider>) -> Editor {
    let mut editor = authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    editor.set_source_backend(Some(provider), None);
    editor.document.cache.set_budget(0);
    editor
}

type SourceStarts = Arc<Mutex<std::collections::BTreeMap<std::path::PathBuf, usize>>>;

fn observed_by_source() -> (ObservedSources, Arc<AtomicUsize>, SourceStarts) {
    let count = Arc::new(AtomicUsize::new(0));
    let starts = count.clone();
    let sources = SourceStarts::default();
    let observed = sources.clone();
    let loader = source_loading::SourceLoader::new();
    let backend = ProviderFixture::observing(loader.provider(None), move |key, _| {
        starts.fetch_add(1, Ordering::SeqCst);
        *observed
            .lock()
            .unwrap()
            .entry(key.path().to_owned())
            .or_default() += 1;
    });
    (ObservedSources { loader, backend }, count, sources)
}

fn confirm_with_cached_camera_evidence(
    app: &mut TestApplication<'_, Editor>,
    starts: &AtomicUsize,
) {
    let retained = app.read(|e| e.document.photos.sampling_inputs.retained_bytes());
    assert!(retained > 0);
    let detected = app.update(|editor| {
        // These tests need a successful fit, not a second assertion about inferred rebate.
        let mut document = editor.document.capture();
        document.spatial_metadata = Arc::default();
        let authored = analysis::testing::AuthoredRebate::Roll.metadata(&document);
        std::mem::replace(
            &mut *editor.document.photos.spatial.store(),
            crate::spatial_metadata::Store::restored(authored),
        )
    });
    let metadata = app.read(|e| e.document.photos.spatial.ready());
    let acquired = starts.load(Ordering::SeqCst);
    app.enter(|editor, cx| {
        editor.set_test_pick_region(Some(crate::coverage::Coverage::rectangle(
            [96, 96, 320, 320].into(),
        )));
        editor.confirm_analysis_review(cx);
    });
    app.run_until(LIMIT, |editor| {
        !editor.interaction_blocked() && editor.document.analysis_operation().is_none()
    });
    app.read(|editor| {
        assert!(
            editor.status.get().starts_with("Analyzed 2"),
            "{}",
            editor.status
        );
        assert!(editor.document.analysis_review().is_none());
        assert!(Arc::ptr_eq(
            &editor.document.photos.spatial.ready(),
            &metadata
        ));
        assert_eq!(
            editor.document.photos.sampling_inputs.retained_bytes(),
            retained
        );
        assert_eq!(
            starts.load(Ordering::SeqCst),
            acquired,
            "confirmation must use cached camera evidence, not reacquire originals"
        );
    });
    app.update(|editor| {
        *editor.document.photos.spatial.store() = detected;
    });
}

#[test]
fn manual_selection_reuses_cached_camera_evidence_but_is_not_retained() {
    let (scheduler, starts) = observed();
    let mut editor = fixture(scheduler.clone());
    editor.set_test_photo_settings(|photo| photo.exposure = 0.75);
    let accepted = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        app.enter(|e, cx| e.request_manual_analysis(cx));
        app.run_until(LIMIT, |e| e.document.analysis_review().is_some());
        assert!(app.read(|e| e.document.photos.sampling_inputs.retained_bytes() > 0));
        let acquired = starts.load(Ordering::SeqCst);
        assert!(
            acquired > 0,
            "preparation must actually acquire missing sources"
        );
        let suggested = app.read(|e| {
            e.document.analysis_review().unwrap().approved.entries[0]
                .areas
                .clone()
        });
        app.update(|e| {
            e.set_test_pick_region(Some(crate::coverage::Coverage::rectangle(
                [112, 112, 288, 288].into(),
            )));
        });
        app.read(|e| {
            let areas = &e.document.analysis_review().unwrap().approved.entries[0].areas;
            assert!(areas.picture_edited);
            assert_ne!(areas.picture, suggested.picture);
        });
        scheduler.close();
        confirm_with_cached_camera_evidence(app, &starts);
        assert_eq!(starts.load(Ordering::SeqCst), acquired);
        let analyzed = app.read(|e| e.document.accepted().project.clone());
        assert_ne!(analyzed, accepted);
        app.enter(|e, cx| e.request_manual_analysis(cx));
        app.run_until(LIMIT, |e| e.document.analysis_review().is_some());
        app.read(|e| {
            let areas = &e.document.analysis_review().unwrap().approved.entries[0].areas;
            assert_eq!(
                areas, &suggested,
                "a new review must not inherit manual windows"
            );
            assert_eq!(e.document.accepted().project, analyzed);
        });
        assert_eq!(starts.load(Ordering::SeqCst), acquired);
        app.enter(|e, cx| e.finish_pick(cx));
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        app.run_until(LIMIT, |e| !e.interaction_blocked());
        app.read(|e| assert_eq!(e.document.accepted().project, accepted));
    });
}

#[test]
fn missing_cached_camera_evidence_and_an_unavailable_worker_preserve_the_entire_prior_grade() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    editor.set_test_photo_settings(|photo| photo.exposure = 0.75);
    let accepted = editor.document.accepted().project.clone();
    let undo = editor.history_label(history::Direction::Undo);
    with_application(editor, |app| {
        app.enter(|e, cx| e.request_manual_analysis(cx));
        app.run_until(LIMIT, |e| e.document.analysis_review().is_some());
        assert!(app.read(|e| e.document.photos.sampling_inputs.retained_bytes() > 0));
        app.update(|e| e.document.photos.sampling_inputs.evict_all());
        scheduler.close();
        app.enter(|e, cx| {
            e.set_test_pick_region(Some(crate::coverage::Coverage::rectangle(
                [96, 96, 320, 320].into(),
            )));
            e.confirm_analysis_review(cx);
        });
        app.run_until(LIMIT, |e| !e.interaction_blocked());
        app.read(|e| {
            assert!(
                e.status.get().contains("RAW development worker stopped"),
                "{}",
                e.status
            );
            assert_eq!(e.document.accepted().project, accepted);
            assert_eq!(e.history_label(history::Direction::Undo), undo);
        });
    });
}

fn observed() -> (ObservedSources, Arc<AtomicUsize>) {
    let (scheduler, count, _) = observed_by_source();
    (scheduler, count)
}

fn assert_once_per_source(counts: &SourceStarts, document: &Document) {
    let counts = counts.lock().unwrap();
    assert!(
        !counts.is_empty(),
        "positive control must exercise native acquisition"
    );
    for (path, count) in counts.iter() {
        assert!(
            document
                .project
                .source_ids()
                .any(|id| document.source_path(id).is_ok_and(|p| p == *path)),
            "unexpected source {}",
            path.display()
        );
        assert!(
            *count <= 1,
            "source requested more than once during area detection: {} ({count})",
            path.display()
        );
    }
}

#[test]
fn retained_camera_rasters_prepare_geometry_without_reacquiring_sources() {
    let (scheduler, starts) = observed();
    let editor = fixture(scheduler.clone());
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            );
        });
        app.run_until(LIMIT, |editor| !editor.document.photos.spatial.preparing());
        let rasters: Vec<_> = app.read(|editor| {
            assert!(editor.document.auto_crop.reviewing(), "{}", editor.status);
            assert_eq!(editor.document.photos.spatial.ready().sources().len(), 2);
            let document = editor.document.accepted();
            document
                .project
                .source_ids()
                .map(|id| {
                    let key = document.source_key(id).unwrap();
                    (
                        id,
                        editor
                            .document
                            .photos
                            .sampling_inputs
                            .get(id, &key)
                            .unwrap(),
                    )
                })
                .collect()
        });
        assert!(starts.load(Ordering::SeqCst) > 0);
        // Any new source acquisition would fail. Geometry must derive from these same rasters.
        scheduler.close();
        let detection = crate::background::testing::pause();
        app.enter(|editor, cx| {
            editor.finish_auto_crop(false);
            *editor.document.photos.spatial.store() = crate::spatial_metadata::Store::default();
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            );
        });
        app.pump();
        app.read(|editor| {
            assert!(!editor.document.auto_crop.reviewing());
            let progress = editor.activities.view().unwrap();
            assert_eq!(progress.title, "Detecting film and picture regions…");
            assert!(progress.measured.is_none());
            assert!(progress.cancel_label().is_some());
        });
        drop(detection);
        app.run_until(LIMIT, |editor| !editor.document.photos.spatial.preparing());
        app.read(|editor| {
            assert!(editor.document.auto_crop.reviewing(), "{}", editor.status);
            assert_eq!(editor.document.photos.spatial.ready().sources().len(), 2);
            let document = editor.document.accepted();
            for (id, raster) in &rasters {
                let key = document.source_key(*id).unwrap();
                let reused = editor
                    .document
                    .photos
                    .sampling_inputs
                    .get(*id, &key)
                    .unwrap();
                assert!(Arc::ptr_eq(raster, &reused));
            }
        });
    });
    scheduler.close();
}

#[test]
fn reopening_discards_session_support_and_regenerates_framing_on_demand() {
    let (scheduler, starts) = observed();
    let editor = fixture(scheduler.clone());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("runtime-regions.antitone");
    let outcomes = |editor: &Editor| {
        assert!(editor.document.auto_crop.reviewing(), "{}", editor.status);
        editor
            .document
            .accepted()
            .project
            .source_ids()
            .map(|id| (editor.auto_crop_preview(id), editor.auto_crop_problem(id)))
            .collect::<Vec<_>>()
    };
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            );
        });
        app.run_until(LIMIT, |editor| !editor.document.photos.spatial.preparing());
        let ready = app.read(|editor| editor.document.photos.spatial.ready());
        assert_eq!(ready.sources().len(), 2);
        assert!(starts.load(Ordering::SeqCst) > 0);
        let original = app.read(outcomes);
        let accepted = app.enter(|editor, cx| {
            editor.finish_auto_crop(false);
            let accepted = editor.document.accepted().project.clone();
            editor.save_project(path.clone(), crate::project::Save::New, None, cx);
            accepted
        });
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        app.read(|editor| {
            assert!(!editor.dialogs.is_open(), "{}", editor.status);
            assert_eq!(*editor.document.photos.spatial.ready(), *ready);
            assert_eq!(editor.document.accepted().project, accepted);
        });
        let persisted =
            app.read(|editor| crate::editor::tests::project_for_save(&editor.document.capture()));
        app.enter(|editor, cx| {
            editor.guard_transition(crate::editor::files::Transition::Open(path.clone()), cx);
        });
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        app.read(|editor| {
            assert!(!editor.dialogs.is_open(), "{}", editor.status);
            assert!(editor.document.photos.spatial.ready().roll.is_none());
            assert_eq!(editor.document.accepted().project, persisted);
        });
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            );
            assert!(editor.document.photos.spatial.preparing());
            assert!(!editor.document.auto_crop.reviewing());
        });
        app.run_until(LIMIT, |editor| !editor.document.photos.spatial.preparing());
        app.read(|editor| {
            assert_eq!(outcomes(editor), original);
            let regenerated = editor.document.photos.spatial.ready();
            assert_eq!(regenerated.sources().len(), 2);
            assert!(
                regenerated
                    .sources()
                    .iter()
                    .all(|s| s.sampling_areas().ready())
            );
            assert_eq!(editor.document.accepted().project, persisted);
            assert!(!editor.document.dirty());
        });
    });
    scheduler.close();
}

#[test]
fn authored_auto_crop_first_reuses_regions_for_analyze_without_accepting_either_consumers_edits() {
    let (scheduler, starts, by_source) = observed_by_source();
    let editor = fixture(scheduler.clone());
    let accepted = editor.document.accepted().project.clone();
    let dirty = editor.document.dirty();
    let undo = editor.history_label(history::Direction::Undo);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            )
        });
        assert!(app.read(|editor| editor.document.photos.spatial.preparing()));
        app.run_until(LIMIT, |editor| !editor.document.photos.spatial.preparing());
        let regions = app.read(|editor| {
            assert!(!editor.interaction_blocked(), "{}", editor.status);
            assert!(!editor.analysis_preparing());
            assert!(!editor.analysis_fitting());
            assert!(editor.document.analysis_review().is_none());
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(editor.document.dirty(), dirty);
            assert_eq!(editor.history_label(history::Direction::Undo), undo);
            let regions = editor.document.photos.spatial.ready();
            assert_eq!(regions.sources().len(), 2);
            assert!(editor.document.auto_crop.reviewing(), "{}", editor.status);
            assert!(
                regions.sources().iter().all(|s| s.sampling_areas().ready()),
                "Auto-crop must finish sampling detection too, not defer it until Analyze"
            );
            regions
        });
        app.read(|editor| assert_once_per_source(&by_source, &editor.document.capture()));
        let acquired = starts.load(Ordering::SeqCst);
        assert!(
            acquired > 0,
            "the first request must exercise native acquisition, not just a supplied metadata fixture"
        );
        app.enter(|editor, cx| {
            editor.finish_auto_crop(false);

            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            );
        });
        app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
        app.update(|editor| {
            editor.adjust_auto_crop_margin(1.);
            assert_eq!(*editor.document.photos.spatial.ready(), *regions);
            assert_eq!(editor.document.accepted().project, accepted);
            assert!(editor.document.auto_crop.reviewing(), "{}", editor.status);
        });
        assert_eq!(
            starts.load(Ordering::SeqCst),
            acquired,
            "changing a consumer margin must not reacquire RAWs or redetect"
        );
        app.enter(|editor, cx| {
            editor.finish_auto_crop(false);
            editor.request_manual_analysis(cx);
        });
        app.run_until(LIMIT, |editor| {
            !editor.document.photos.spatial.preparing() && !editor.analysis_preparing()
        });
        assert_eq!(
            starts.load(Ordering::SeqCst),
            acquired,
            "Analyze must not acquire pixels to detect areas after Auto-crop"
        );
        app.read(|editor| {
            assert!(
                editor.document.analysis_review().is_some(),
                "{}",
                editor.status
            );
            assert_eq!(*editor.document.photos.spatial.ready(), *regions);
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(editor.history_label(history::Direction::Undo), undo);
        });
        confirm_with_cached_camera_evidence(app, &starts);
        assert!(Arc::ptr_eq(
            &app.read(|editor| editor.document.photos.spatial.ready()),
            &regions
        ));
    });
    scheduler.close();
}

#[test]
fn analysis_reuses_one_mixed_raster_roll_in_the_new_review_order() {
    let editor = authored_fixture(&["roll-0.dng", "patches.dng"]);
    let document = editor.document.accepted();
    let mut order: Vec<_> = document.project.source_ids().collect();
    let expected = document.spatial_inputs();
    assert_eq!(expected.len(), 2);
    assert_ne!(
        expected[0].development.layout.active_area,
        expected[1].development.layout.active_area
    );

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_manual_analysis(cx));
        app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
        let regions = app.read(|editor| editor.document.photos.spatial.ready());
        assert_eq!(regions.roll.as_ref().unwrap().sources.len(), expected.len());
        app.enter(|editor, cx| editor.finish_pick(cx));
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());

        order.reverse();
        app.enter(|editor, cx| {
            editor
                .document
                .fixture()
                .project
                .reorder_photos(&order)
                .unwrap();
            editor.request_manual_analysis(cx);
        });
        app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
        app.read(|editor| {
            assert!(Arc::ptr_eq(
                &regions,
                &editor.document.photos.spatial.ready()
            ));
            let review = editor.document.analysis_review().unwrap();
            assert_eq!(review.approved.entries.len(), expected.len());
            for (row, input) in review.approved.entries.iter().zip(expected.iter().rev()) {
                assert_eq!(row.source, input.source);
                assert_eq!(
                    row.active,
                    analysis::rect(input.development.layout.active_area)
                );
            }
        });
    });
}

#[test]
fn authored_analyze_first_keeps_regions_after_review_cancel_and_auto_crop_reuses_them() {
    let (scheduler, starts, by_source) = observed_by_source();
    let editor = fixture(scheduler.clone());
    let accepted = editor.document.accepted().project.clone();
    let undo = editor.history_label(history::Direction::Undo);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_manual_analysis(cx));
        app.run_until(LIMIT, |editor| {
            !editor.document.photos.spatial.preparing() && !editor.analysis_preparing()
        });
        let regions = app.read(|editor| {
            assert!(
                editor.document.analysis_review().is_some(),
                "{}",
                editor.status
            );
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(editor.history_label(history::Direction::Undo), undo);
            assert_eq!(editor.document.photos.spatial.ready().sources().len(), 2);
            editor.document.photos.spatial.ready()
        });
        app.read(|editor| assert_once_per_source(&by_source, &editor.document.capture()));
        let acquired = starts.load(Ordering::SeqCst);
        assert!(
            regions.sources().iter().all(|s| s.sampling_areas().ready()),
            "finished shared results must include usable sampling suggestions for the authored positive control"
        );
        app.enter(|editor, cx| editor.finish_pick(cx));
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        assert!(app.read(|editor| editor.document.analysis_review().is_none()));
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            )
        });
        app.run_until(LIMIT, |editor| !editor.document.photos.spatial.preparing());
        app.read(|editor| {
            assert_eq!(*editor.document.photos.spatial.ready(), *regions);
            assert_eq!(editor.document.accepted().project, accepted);
            assert!(editor.document.auto_crop.reviewing(), "{}", editor.status);
            assert_eq!(editor.history_label(history::Direction::Undo), undo);
        });
        assert_eq!(starts.load(Ordering::SeqCst), acquired);
        app.enter(|editor, cx| {
            editor.finish_auto_crop(false);
            editor.request_manual_analysis(cx);
        });
        app.run_until(LIMIT, |editor| editor.document.analysis_review().is_some());
        confirm_with_cached_camera_evidence(app, &starts);
        assert!(Arc::ptr_eq(
            &app.read(|editor| editor.document.photos.spatial.ready()),
            &regions
        ));
    });
    scheduler.close();
}

#[test]
fn restored_regions_open_review_without_pixels_and_fitting_reacquires_them() {
    let (scheduler, starts) = observed();
    let editor = fixture(scheduler.clone());
    with_application(editor, |app| {
        app.enter(|e, cx| {
            auto_crop::start_review(e, e.document.accepted().project.source_ids().collect(), cx)
        });
        app.run_until(LIMIT, |e| !e.document.photos.spatial.preparing());
        app.update(|e| {
            assert!(e.document.photos.sampling_inputs.retained_bytes() > 0);
            assert!(
                e.document.photos.spatial.ready().sources()[0]
                    .sampling_areas()
                    .ready()
            );
            e.finish_auto_crop(false);
            e.document.photos.sampling_inputs.evict_all();
            // Supply known rebate eligibility so this tests successful fitting, not
            // whether the automatic detector recognizes the fixture's rebate.
            analysis::testing::AuthoredRebate::Roll.install(e);
        });
        let regions = app.read(|e| e.document.photos.spatial.ready());
        let before = starts.load(Ordering::SeqCst);
        app.enter(|e, cx| e.request_manual_analysis(cx));
        app.run_until(LIMIT, |e| e.document.analysis_review().is_some());
        app.read(|e| {
            assert!(!e.interaction_blocked());
            assert!(!e.document.photos.spatial.preparing());
            assert_eq!(e.document.photos.sampling_inputs.retained_bytes(), 0);
        });
        assert_eq!(
            starts.load(Ordering::SeqCst),
            before,
            "review does not warm camera grids"
        );

        app.enter(|e, cx| {
            e.document.edit_analysis_review(|review| {
                for entry in &mut review.approved.entries {
                    entry
                        .areas
                        .edit_opening(crate::coverage::Coverage::rectangle(analysis::rect([
                            8, 8, 496, 496,
                        ])));
                    entry
                        .areas
                        .edit_picture(crate::coverage::Coverage::rectangle(analysis::rect([
                            96, 96, 320, 320,
                        ])));
                }
            });
            e.confirm_analysis_review(cx);
        });
        app.run_until(LIMIT, |e| {
            !e.interaction_blocked() && e.document.analysis_operation().is_none()
        });
        app.read(|e| {
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Analyze roll"),
                "{}",
                e.status
            );
            assert!(
                Arc::ptr_eq(&e.document.photos.spatial.ready(), &regions),
                "collecting pixels must not rerun or replace finished detection"
            );
            let document = e.document.accepted();
            for id in document.project.source_ids() {
                let key = document.source_key(id).unwrap();
                assert!(
                    e.document.photos.sampling_inputs.get(id, &key).is_some(),
                    "fitting did not acquire the grid for {id:?}"
                );
            }
        });
        assert!(
            starts.load(Ordering::SeqCst) > before,
            "missing camera rasters must actually be recollected with zero optional RAW retention"
        );
    });
    scheduler.close();
}

#[test]
fn shared_preparation_cancelled_before_poll_does_not_acquire_or_change_accepted_state() {
    let (scheduler, starts) = observed();
    let editor = fixture(scheduler.clone());
    let accepted = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_analysis(cx));
        app.update(Editor::cancel_analysis);
        app.pump();
        app.read(|editor| {
            assert!(!editor.document.photos.spatial.preparing());
            assert!(!editor.analysis_preparing());
            assert!(editor.document.analysis_review().is_none());
            assert!(!editor.interaction_blocked());
            assert_eq!(editor.document.accepted().project, accepted);
            assert!(editor.activities.view().is_none());
        });
        assert_eq!(starts.load(Ordering::SeqCst), 0);
    });
    scheduler.close();
}

fn paused() -> (Arc<ProviderFixture>, HeldSources) {
    let first = std::sync::atomic::AtomicBool::new(true);
    ProviderFixture::holding_after_acquisition(
        source_loading::SourceLoader::new().provider(None),
        move |_, _| first.swap(false, Ordering::Relaxed),
    )
}

#[test]
fn an_arbitrary_awaiter_can_use_regions_or_depart_without_retiring_document_preparation() {
    for depart in [false, true] {
        let (provider, control) = paused();
        let editor = fixture_with_provider(provider);
        let accepted = editor.document.accepted().project.clone();
        with_application(editor, |app| {
            let regions =
                app.enter(|editor, cx| editor.regions().prepare(&editor.context(cx)).unwrap());
            let received = std::rc::Rc::new(std::cell::RefCell::new(None));
            let output = received.clone();
            let mut caller = Some(
                app.access()
                    .spawn(move |_| async move {
                        let metadata = regions.await.unwrap();
                        let ids: Vec<_> = metadata
                            .sources()
                            .iter()
                            .map(|row| row.input.source)
                            .collect();
                        *output.borrow_mut() = Some(ids);
                    })
                    .unwrap(),
            );
            let held = control.wait_in(app, LIMIT);
            if depart {
                caller = None;
                app.pump();
                assert!(app.read(|editor| editor.document.photos.spatial.preparing()));
            }
            assert!(held.resume());
            app.run_until(LIMIT, |editor| {
                !editor.document.photos.spatial.preparing()
                    && (depart || received.borrow().is_some())
            });
            app.read(|editor| {
                let mut expected: Vec<_> =
                    editor.document.accepted().project.source_ids().collect();
                expected.sort_by_key(|id| id.0);
                let mut ready: Vec<_> = editor
                    .document
                    .photos
                    .spatial
                    .ready()
                    .sources()
                    .iter()
                    .map(|row| row.input.source)
                    .collect();
                ready.sort_by_key(|id| id.0);
                assert_eq!(ready, expected);
                if !depart {
                    let mut observed = received
                        .borrow_mut()
                        .take()
                        .expect("the awaited result never arrived");
                    observed.sort_by_key(|id| id.0);
                    assert_eq!(observed, expected);
                } else {
                    assert!(received.borrow().is_none());
                }
                assert_eq!(editor.document.accepted().project, accepted);
                assert!(!editor.document.auto_crop.reviewing());
                assert!(editor.document.analysis_review().is_none());
            });
            drop(caller);
        });
    }
}

#[test]
fn retiring_a_photo_visit_does_not_retire_document_region_preparation() {
    let (provider, control) = paused();
    let editor = fixture_with_provider(provider);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            )
        });
        let held = control.wait_in(app, LIMIT);
        let request = app.read(|editor| editor.document.photos.spatial.activity().unwrap());
        app.update(|editor| {
            editor.replace_photo_scope(editor.document.selected_id());
            assert_eq!(editor.document.photos.spatial.activity().unwrap(), request);
        });
        assert!(held.resume());
        app.run_until(LIMIT, |editor| !editor.document.photos.spatial.preparing());
        app.read(|editor| {
            assert_eq!(editor.document.photos.spatial.ready().sources().len(), 2);
            assert!(editor.document.analysis_review().is_none());
        });
    });
}

#[test]
fn document_retirement_cancels_publication_without_blocking_unrelated_cpu_work() {
    let (provider, control) = paused();
    let editor = fixture_with_provider(provider);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            )
        });
        let held = control.wait_in(app, LIMIT);
        let (cancelled, snapshot) = app.read(|editor| {
            (
                editor.document.photos.spatial.cancellation().unwrap(),
                Arc::downgrade(&editor.document.cache),
            )
        });
        app.update(|editor| editor.document = Document::default().into());
        app.pump();
        assert!(cancelled.is_cancelled());
        assert!(snapshot.upgrade().is_none());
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
        assert!(held.is_retired());
        assert!(!held.resume());
        drop(probe);
        app.read(|editor| {
            assert!(editor.document.photos.spatial.ready().roll.is_none());
            assert!(!editor.document.auto_crop.reviewing());
        });
    });
}

#[test]
fn application_retirement_cancels_shared_continuation_before_source_delivery() {
    let (provider, control) = paused();
    let editor = fixture_with_provider(provider);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            )
        });
        let held = control.wait_in(app, LIMIT);
        let cancelled = app.read(|editor| editor.document.photos.spatial.cancellation().unwrap());
        app.close_execution();
        assert!(cancelled.is_cancelled());
        app.read(|editor| {
            assert!(editor.document.photos.spatial.ready().roll.is_none());
            assert!(!editor.document.auto_crop.reviewing());
        });
        assert!(held.is_retired());
        assert!(!held.resume());
    });
}

#[test]
fn shared_region_waiters_join_one_producer_and_modal_prevents_tool_replacement() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let metadata = consumers::declared(&editor);
    let reply = programmed(&mut editor);
    let before = editor.document.accepted().project.clone();
    let before_history = editor.history_label(history::Direction::Undo);
    with_application(editor, |app| {
        let preparation = app.enter(|editor, cx| {
            editor.request_manual_analysis(cx);
            editor.document.photos.spatial.activity().unwrap()
        });
        app.pump();
        let completed = std::rc::Rc::new(std::cell::Cell::new(false));
        let received = completed.clone();
        let _waiter = app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            );
            assert!(editor.document.analysis_operation().is_some());
            assert!(!editor.document.auto_crop.active());
            assert_eq!(
                editor.document.photos.spatial.activity().unwrap(),
                preparation
            );
            let regions = editor.regions().prepare(&editor.context(cx)).unwrap();
            cx.spawn(move |_| async move {
                received.set(regions.await.is_some());
            })
            .unwrap()
        });
        reply.send(Ok(Some(metadata))).unwrap();
        app.run_until(LIMIT, |editor| {
            editor.document.analysis_review().is_some() && completed.get()
        });
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.accepted().project.source_ids().collect(),
                cx,
            )
        });
        app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .source_ids()
                    .all(|photo| editor.auto_crop_preview(photo).is_some())
            );
            assert!(editor.document.auto_crop.reviewing());
            assert!(editor.document.analysis_review().is_none());
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                before_history
            );
        });
    });
    scheduler.close();
}

#[test]
fn retiring_a_photo_discards_its_crop_consumer_but_keeps_shared_regions_for_the_document() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let metadata = consumers::declared(&editor);
    let reply = programmed(&mut editor);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.begin_crop();
            request_auto_crop(editor.document.selected_id().unwrap(), editor, cx);
        });
        app.pump();
        app.update(|editor| {
            let ready = editor.document.view().loaded().unwrap();
            editor.replace_photo_scope(editor.document.selected_id());
            assert!(editor.document.photos.spatial.preparing());
            editor.document.view().set_loaded(Some(ready));
            editor.begin_crop();
            assert!(
                !editor.cropping(),
                "the region producer still owns its modal"
            );
        });
        reply.send(Ok(Some(metadata))).unwrap();
        app.run_until(LIMIT, |editor| !editor.document.photos.spatial.preparing());
        let replacement_draft = app.update(|editor| {
            editor.begin_crop();
            let state = editor.document.crop_state().unwrap();
            let draft = &mut state.borrow_mut().draft;
            draft.size = [17, 19];
            *draft
        });

        app.update(|editor| {
            assert!(editor.document.photos.spatial.ready().roll.is_some());
            assert_eq!(
                editor.document.crop_edit().unwrap().draft,
                replacement_draft
            );
        });
        app.enter(|editor, cx| {
            request_auto_crop(editor.document.selected_id().unwrap(), editor, cx)
        });
        app.run_until(LIMIT, |editor| !editor.document.crop_auto_crop_pending());
        app.read(|editor| {
            assert_ne!(
                editor.document.crop_edit().unwrap().draft,
                replacement_draft,
                "the retained regions must provide a usable proposal"
            );
        });
    });
    scheduler.close();
}

#[test]
fn failed_or_rejected_photo_region_preparation_can_retry_in_the_same_crop_visit() {
    for rejected_publication in [false, true] {
        let (scheduler, _) = observed();
        let mut editor = fixture(scheduler.clone());
        let metadata = consumers::declared(&editor);
        let first = programmed(&mut editor);
        with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.begin_crop();
                request_auto_crop(editor.document.selected_id().unwrap(), editor, cx);
            });
            let before = app.read(|editor| editor.document.crop_edit().unwrap().draft);
            if rejected_publication {
                app.update(|editor| editor.document.photos.spatial.store().cancel());
                first.send(Ok(Some(metadata.clone()))).unwrap();
            } else {
                first
                    .send(Err("authored region preparation failure".into()))
                    .unwrap();
            }
            app.run_until(LIMIT, |editor| {
                !editor.document.photos.spatial.preparing()
                    && !editor.document.crop_auto_crop_pending()
            });
            let retry = app.enter(|editor, cx| {
                assert_eq!(editor.document.crop_edit().unwrap().draft, before);
                let retry = programmed(editor);
                request_auto_crop(editor.document.selected_id().unwrap(), editor, cx);
                assert!(
                    editor.document.photos.spatial.preparing(),
                    "failure stranded retry admission"
                );
                retry
            });
            retry.send(Ok(Some(metadata.clone()))).unwrap();
            app.run_until(LIMIT, |editor| !editor.document.crop_auto_crop_pending());
            app.read(|editor| assert_ne!(editor.document.crop_edit().unwrap().draft, before));
        });
        scheduler.close();
    }
}
