use super::workflow_tests::{LIMIT, fixture, fixture_with_provider, preparing};
use super::*;
use crate::{
    application::test_support::{TestApplication, with_application},
    editor::{
        Document,
        history::Direction,
        source::provider_fixture::{HeldSources, ProviderFixture},
        source_loading,
    },
};
use std::sync::mpsc;

fn review(app: &mut TestApplication<'_, Editor>) {
    app.enter(|e, cx| e.request_manual_analysis(cx));
    app.run_until(LIMIT, |e| !preparing(e));
    app.read(|e| assert!(e.document.analysis_review().is_some(), "{}", e.status));
}

fn confirm(app: &TestApplication<'_, Editor>) {
    app.enter(|e, access| {
        testing::AuthoredRebate::Roll.install(e);
        e.set_test_pick_region(Some(Coverage::rectangle([96, 96, 320, 320].into())));
        e.confirm_analysis_review(access);
        assert!(e.analysis_fitting(), "{}", e.status);
    });
}

fn gated() -> (Arc<ProviderFixture>, Arc<AtomicBool>, HeldSources) {
    let enabled = Arc::new(AtomicBool::new(false));
    let gate = enabled.clone();
    let (provider, control) = ProviderFixture::holding_after_acquisition(
        source_loading::SourceLoader::new().provider(None),
        move |_, _| gate.swap(false, Ordering::Relaxed),
    );
    (provider, enabled, control)
}

#[test]
fn reviewed_fit_keeps_the_browsed_photo_and_undo_restores_the_grade() {
    reviewed_fit_with_browsing(false);
}

#[test]
fn reviewed_fit_accepts_while_the_browsed_photo_is_pending_then_preserves_its_publication() {
    reviewed_fit_with_browsing(true);
}

fn reviewed_fit_with_browsing(hold_source: bool) {
    let (provider, enabled, control) = gated();
    let mut editor = fixture_with_provider(provider);
    let first = editor.document.view().id().unwrap();
    let other = editor.document.accepted().project.sources[1].id;
    let next_path = editor.document.accepted().source_path(other).unwrap();
    editor.select_roll_photo(
        1,
        egui::Modifiers::COMMAND,
        &crate::application::UiContext::render_only(),
    );
    editor
        .document
        .photos
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Rendering);
    editor.scopes.visible = true;
    editor.preferences.scopes_visible = true;
    editor.document.view().viewport_mut().zoom = Some(0.5);
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        review(app);
        enabled.store(hold_source, Ordering::Relaxed);
        app.enter(|e, access| {
            e.select_roll_photo(1, egui::Modifiers::NONE, access);
        });
        let held = hold_source.then(|| {
            let held = control.wait_in(app, LIMIT);
            assert_eq!(held.key.path(), next_path);
            assert_eq!(held.priority, source_loading::Priority::Foreground);
            held
        });
        app.run_until(LIMIT, |e| !e.interaction_blocked());
        app.read(|e| {
            assert_eq!(e.document.view().id(), Some(other));
            assert_eq!(e.document.accepted().project, before);
        });
        app.update(|e| e.select_active_photo_only());
        let view = app.read(|e| e.visit_lifetime());
        confirm(app);
        if let Some(held) = held {
            app.run_until(LIMIT, |e| !e.analysis_fitting() && !e.interaction_blocked());
            app.read(|e| {
                assert_eq!(
                    e.history_label(Direction::Undo),
                    Some("Analyze roll"),
                    "{}",
                    e.status
                );
                assert!(e.document.view().loading());
                assert!(e.document.view().loaded().is_none());
                assert!(view.is_live());
            });
            assert!(held.resume());
        }
        app.run_until(LIMIT, |e| {
            !e.analysis_fitting() && !e.interaction_blocked() && !e.document.view().loading()
        });
        app.read(|e| {
            assert_eq!(e.document.view().id(), Some(other));
            let ready = e
                .document
                .view()
                .loaded()
                .unwrap_or_else(|| panic!("{}", e.status));
            assert_eq!(ready.key, e.document.accepted().source_key(other).unwrap());
            assert!(view.is_live());
            assert!(e.document.analysis_review().is_none());
            assert_eq!(
                e.document.photos.inspector_tab.get(),
                crate::editor::ui::InspectorTab::Conversion
            );
            assert!(e.scopes.visible);
            assert!(
                !e.document.roll_selection.contains(first)
                    && e.document.roll_selection.contains(other)
            );
            assert_ne!(e.document.accepted().project.dmin(), before.dmin());
            assert_eq!(
                e.history_label(Direction::Undo),
                Some("Analyze roll"),
                "{}",
                e.status
            );
        });
        app.enter(|e, access| {
            e.restore_history(Direction::Undo, access);
        });
        app.run_until(LIMIT, |e| !e.interaction_blocked());
        app.read(|e| assert_eq!(e.document.accepted().project, before));
    });
}

#[test]
fn cancelling_review_keeps_the_browsed_photo_and_its_layer_selection() {
    use crate::{
        adjustment_layers::AdjustmentLayer, editor::adjustment_layers::Target, grade::GradeSettings,
    };
    let scheduler = source_loading::SourceLoader::new();
    let mut editor = fixture(scheduler.clone());
    let first = editor.document.view().id().unwrap();
    let other = editor.document.accepted().project.sources[1].id;
    let old_layer = editor
        .document
        .fixture()
        .project
        .source_mut(first)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap()
        .add(
            "Other".into(),
            AdjustmentLayer::global(GradeSettings::default()),
        )
        .unwrap();
    editor.select_adjustment_layer(Target::Layer(old_layer));
    with_application(editor, |app| {
        review(app);
        app.enter(|editor, cx| editor.select_roll_photo(1, egui::Modifiers::NONE, cx));
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        let selected = app.read(|editor| editor.adjustment_layer_target());
        app.enter(|editor, cx| {
            editor
                .document
                .photos
                .inspector_tab
                .set(crate::editor::ui::InspectorTab::Photo);
            editor.document.view().viewport_mut().zoom = Some(0.75);
            editor.finish_pick(cx);
        });
        app.read(|editor| {
            assert_eq!(editor.document.view().id(), Some(other));
            assert_eq!(editor.document.active_index(), Some(1));
            assert_eq!(editor.adjustment_layer_target(), selected);
            assert_ne!(selected, Target::Layer(old_layer));
            assert_eq!(editor.document.view().viewport().zoom, Some(0.75));
            assert_eq!(
                editor.document.photos.inspector_tab.get(),
                crate::editor::ui::InspectorTab::Photo
            );
            assert!(editor.document.analysis_review().is_none() && editor.test_pick().is_none());
        });
    });
    scheduler.close();
}

#[test]
fn fresh_negative_analysis_measures_film_base_and_undo_restores_the_uncalibrated_roll() {
    let scheduler = source_loading::SourceLoader::new();
    let mut editor = fixture(scheduler.clone());
    {
        let crate::processing::InputSettings::Film {
            interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
            ..
        } = &mut editor.document.fixture().project.input
        else {
            panic!("authored scan roll must use Negative");
        };
        *dmin = None;
    }

    let before = editor.document.accepted().project.clone();
    assert!(!before.input.ready());
    assert!(before.input.calibration().is_none());
    with_application(editor, |app| {
        app.enter(|e, cx| {
            testing::AuthoredRebate::Roll.install(e);
            e.request_analysis(cx);
        });
        app.run_until(LIMIT, |e| {
            e.document.analysis_operation().is_none() && !e.interaction_blocked()
        });
        app.read(|e| {
            assert!(e.status.get().starts_with("Analyzed 2"), "{}", e.status);
            let calibration = e
                .document
                .accepted()
                .project
                .input
                .calibration()
                .unwrap()
                .validate()
                .unwrap();
            assert!(
                (calibration.dmin - glam::DVec3::splat(3000. / 4031.))
                    .abs()
                    .max_element()
                    <= 2. / 65535.
            );
            assert!(e.document.accepted().project.input.ready());
        });
        app.enter(|e, access| e.restore_history(Direction::Undo, access));
        app.run_until(LIMIT, |e| !e.interaction_blocked());
        app.read(|e| assert_eq!(e.document.accepted().project, before));
    });
    scheduler.close();
}

#[test]
fn black_and_white_fit_commits_calibration_and_exposure_without_overwriting_inactive_colour() {
    use crate::{
        color::Balance,
        processing::{Illumination, Material},
    };

    let scheduler = source_loading::SourceLoader::new();
    let mut editor = fixture(scheduler.clone());
    let saved = Balance {
        warmth: 0.27,
        tint: -0.15,
    };
    {
        let mut document = editor.document.fixture();
        let input = &mut document.project.input;
        input.film_baseline_mut().unwrap().wb = saved;
        input.scan_mut().unwrap().illumination = Illumination::NarrowbandRgb {};
        input.set_material(Material::BlackAndWhite {});
        input.film_baseline_mut().unwrap().exposure = -6.;
    }
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        app.enter(|e, cx| {
            testing::AuthoredRebate::Roll.install(e);
            e.request_analysis(cx);
        });
        app.run_until(LIMIT, |e| {
            e.document.analysis_operation().is_none() && !e.interaction_blocked()
        });
        let accepted = app.read(|e| {
            assert_eq!(
                e.history_label(Direction::Undo),
                Some("Analyze roll"),
                "{}",
                e.status
            );
            e.document.accepted().project.clone()
        });
        assert!(accepted.input.is_black_and_white());
        assert_ne!(accepted.input.calibration(), before.input.calibration());
        assert_ne!(accepted.input.film_baseline().exposure, -6.);
        assert_eq!(accepted.input.film_baseline().wb, Balance::default());
        let mut colour = accepted.input.clone();
        colour.set_material(Material::default());
        assert_eq!(colour.film_baseline().wb, saved);
        assert_eq!(colour.illumination(), Some(Illumination::NarrowbandRgb {}));
        app.enter(|e, cx| e.restore_history(Direction::Undo, cx));
        app.run_until(LIMIT, |e| !e.interaction_blocked());
        app.read(|e| assert_eq!(e.document.accepted().project, before));
        app.enter(|e, cx| e.restore_history(Direction::Redo, cx));
        app.run_until(LIMIT, |e| !e.interaction_blocked());
        app.read(|e| assert_eq!(e.document.accepted().project, accepted));
    });
    scheduler.close();
}

#[test]
fn fit_source_cancellation_preserves_accepted_data_without_blocking_unrelated_cpu_work() {
    let (provider, enabled, control) = gated();
    let editor = fixture_with_provider(provider);
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        review(app);
        // Exercise the native-acquisition fallback explicitly; normal confirmation uses retained grids.
        app.update(|e| e.document.photos.sampling_inputs.evict_all());
        enabled.store(true, Ordering::Relaxed);
        confirm(app);
        let held = control.wait_in(app, LIMIT);
        app.update(Editor::cancel_analysis);
        app.run_until(LIMIT, |e| !e.analysis_fitting() && !e.interaction_blocked());
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(e.document.analysis_review().is_none());
            assert!(e.activities.view().is_none());
            assert!(e.history_label(Direction::Undo).is_none());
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
fn fallback_acquisition_document_and_application_retirement_reject_late_delivery() {
    for close_application in [false, true] {
        let (provider, enabled, control) = gated();
        let editor = fixture_with_provider(provider);
        with_application(editor, |app| {
            review(app);
            app.update(|e| e.document.photos.sampling_inputs.evict_all());
            enabled.store(true, Ordering::Relaxed);
            confirm(app);
            let held = control.wait_in(app, LIMIT);
            let cancelled =
                app.read(|e| e.document.analysis_operation().unwrap().cancelled.clone());
            if close_application {
                app.close_execution();
            } else {
                app.update(|e| e.document = Document::default().into());
                app.pump();
                app.read(|e| assert!(e.document.analysis_review().is_none()));
            }
            assert!(cancelled.is_cancelled());
            assert!(held.is_retired());
            assert!(!held.resume());
        });
    }
}

#[test]
fn cancelling_before_a_cached_fit_is_delivered_keeps_feedback_and_preserves_accepted_data() {
    let scheduler = source_loading::SourceLoader::new();
    let editor = fixture(scheduler.clone());
    let before = editor.document.accepted().project.clone();
    with_application(editor, |app| {
        review(app);
        scheduler.close();
        let (entered, starts) = oneshot::channel();
        let (release, resume) = mpsc::channel();
        let staged = app
            .access()
            .spawn(|_| async move { starts.await.unwrap() })
            .unwrap();
        app.update(|e| {
            let crate::editor::GpuHandles { evaluation, queue } = e.gpu.clone().unwrap();
            let resources = super::fit::Resources {
                correction: e.correction(),
                hold_correction: None,
                sources: e.source_provider().unwrap(),
                sampling_inputs: e.document.photos.sampling_inputs.access(),
            };
            *e.document._analysis.workers.fit.borrow_mut() =
                Some(Box::new(move |request, cancelled| {
                    Box::pin(async move {
                        let fit = super::fit::Fit::acquire(
                            evaluation,
                            queue,
                            request.clone(),
                            resources,
                            &cancelled,
                        )
                        .await
                        .map_err(|error| error.to_string())?
                        .expect("cached fit can acquire after the loader closes");
                        let estimate = fit
                            .run_with_cache(Default::default(), cancelled, |_, _| {})
                            .await
                            .map_err(|error| error.to_string())?
                            .expect("fit completed from cached inputs");
                        let outcome = Outcome::from_estimate(&request, &estimate, || false)
                            .map_err(|error| error.to_string())?
                            .map(Box::new)
                            .expect("fit produced a grade");
                        background::run(move |_| {
                            entered.send(()).unwrap();
                            resume.recv_timeout(LIMIT).unwrap();
                            Some(outcome)
                        })
                        .await
                        .map_err(|_| "held fit worker panicked".into())
                    })
                }));
        });

        confirm(app);
        app.run_until(LIMIT, |_| staged.is_finished());
        assert_eq!(staged.get(), Some(&()));
        app.update(Editor::cancel_analysis);
        assert!(app.read(|e| {
            e.interaction_blocked()
                && e.document
                    .analysis_operation()
                    .unwrap()
                    .cancelled
                    .is_cancelled()
        }));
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
        release.send(()).unwrap();
        app.run_until(LIMIT, |e| {
            !e.interaction_blocked() && e.document.analysis_operation().is_none()
        });
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(e.history_label(Direction::Undo).is_none());
            assert!(e.document.photos.sampling_inputs.retained_bytes() > 0);
            assert!(e.status.get().contains("cancelled"));
        });
        drop(probe);
    });
}

#[test]
fn new_document_supersedes_a_queued_fit_without_consuming_its_areas_or_history() {
    let scheduler = source_loading::SourceLoader::new();
    let editor = fixture(scheduler.clone());
    with_application(editor, |app| {
        review(app);
        let admission = crate::background::testing::pause();
        confirm(app);
        app.pump();
        app.enter(|e, _| {
            e.new_project();
        });
        app.pump();
        app.read(|e| {
            assert!(!e.analysis_fitting() && e.document.analysis_review().is_none());

            assert!(e.document.accepted().project.sources.is_empty());
        });
        drop(admission);
        app.run_until(LIMIT, |e| !e.interaction_blocked());
        app.read(|e| {
            assert!(e.document.accepted().project.sources.is_empty());
            assert!(e.history_label(Direction::Undo).is_none());
        });
    });
    scheduler.close();
}
