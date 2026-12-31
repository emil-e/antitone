use super::Display;
use crate::{
    Error,
    application::{
        Task, UiContext,
        test_support::{TestApplication, with_application},
    },
    cancellation::Cancellation,
    coverage::Coverage,
    editor::{
        Editor, PickerCase,
        measurement::{self, testing},
    },
    raw::Rect,
};
use std::{
    cell::Cell,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

fn pick<'s>(
    cx: &UiContext<'s, Editor>,
    display: Display,
) -> impl Future<Output = Option<Coverage>> + use<'s> {
    let (picker, ui) = cx.read(|editor| {
        (
            editor.document.viewer.visit.picker.clone(),
            editor.context(cx),
        )
    });
    picker.pick(&ui, display)
}

fn region(editor: &Editor) -> Coverage {
    let area = editor.document.view().area().unwrap();
    Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 24,
    })
}

// Only the synchronous worker is supplied by the fixture. UI registration, execution,
// cancellation and typed result delivery use the same async functions as real features.
fn launch<T: Send + 'static>(
    app: &TestApplication<'_, Editor>,
    display: Display,
    work: impl FnOnce(Coverage, Cancellation) -> Result<T, Error> + Send + 'static,
) -> Task<Option<T>> {
    let patch = pick(&app.access(), display);
    app.access()
        .spawn(move |cx| async move {
            let region = patch.await?;
            let (ui, gate) = cx.read(|editor| {
                (
                    editor.context(&cx),
                    editor
                        .document
                        .viewer
                        .visit
                        .measurement_gate
                        .borrow()
                        .clone(),
                )
            });
            measurement::run(&ui, display.label, async move {
                measurement::query(gate, move |cancelled| work(region, cancelled)).await
            })
            .await
        })
        .unwrap()
}

fn submit(app: &TestApplication<'_, Editor>) {
    app.enter(|editor, cx| {
        editor.set_test_pick_region(Some(region(editor)));
        editor.apply_pick(cx);
    });
}

#[test]
fn an_unlisted_caller_awaits_the_whole_interaction_and_receives_its_own_value_type() {
    #[derive(Debug, PartialEq)]
    struct Statistics {
        mean: glam::DVec3,
        area: u32,
    }
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let requested = region(&editor);
    let source = editor.source_context().unwrap().capture;
    let gpu = editor.gpu.clone().unwrap();
    let expected = crate::sampling::camera::reference_coverage(
        &source,
        None,
        requested,
        &gpu.evaluation,
        &gpu.queue,
    )
    .unwrap();
    let before = editor.document.accepted().project.clone();
    let image = editor.source_context().unwrap().capture;
    let called = Arc::new(AtomicBool::new(false));
    with_application(editor, |app| {
        let sampled = called.clone();
        let task = launch(
            app,
            Display::sample("Custom camera statistics"),
            move |region, _| {
                sampled.store(true, Ordering::Relaxed);
                let bounds = region.exact_rectangle(image.area()).unwrap();
                Ok(Statistics {
                    mean: crate::sampling::camera::reference_coverage(
                        &image,
                        None,
                        region,
                        &gpu.evaluation,
                        &gpu.queue,
                    )?,
                    area: bounds.width * bounds.height,
                })
            },
        );
        app.pump();
        assert!(!task.is_finished() && !called.load(Ordering::Relaxed));
        app.read(|editor| {
            assert_eq!(
                editor.test_pick().unwrap().label,
                "Custom camera statistics"
            );
            assert!(!editor.interaction_blocked());
        });
        submit(app);
        app.run_until(LIMIT, |editor| task.is_finished() && !editor.picking());
        assert_eq!(
            task.get(),
            Some(&Some(Statistics {
                mean: expected,
                area: 768
            }))
        );
        assert!(called.load(Ordering::Relaxed));
        app.read(|editor| assert_eq!(editor.document.accepted().project, before));
    });
}

#[test]
fn the_executor_drives_the_owned_caller_without_polling_its_task_handle() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let called = Arc::new(AtomicBool::new(false));
    with_application(editor, |app| {
        let sampled = called.clone();
        let task = launch(
            app,
            Display::sample("Independent measurement"),
            move |_, _| {
                sampled.store(true, Ordering::Relaxed);
                Ok(42)
            },
        );
        app.pump();
        submit(app);
        app.run_until(LIMIT, |editor| task.is_finished() && !editor.picking());
        assert!(called.load(Ordering::Relaxed));
        assert_eq!(task.get(), Some(&Some(42)));
    });
}

#[test]
fn one_caller_can_await_two_pickers_in_sequence_without_an_intervening_yield() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let region_result = region(&editor);
    with_application(editor, |app| {
        let task = app
            .access()
            .spawn(move |cx| async move {
                let first = pick(&cx, Display::sample("First reading")).await?;
                let second = pick(&cx, Display::sample("Second reading")).await?;
                Some((first, second))
            })
            .unwrap();
        app.pump();
        app.read(|editor| assert_eq!(editor.test_pick().unwrap().label, "First reading"));
        submit(app);
        app.run_until(LIMIT, |editor| {
            task.is_finished()
                || editor
                    .test_pick()
                    .is_some_and(|display| display.label == "Second reading")
        });
        assert!(
            !task.is_finished(),
            "the second await must open another picker, not reject a leftover registration"
        );
        app.read(|editor| assert_eq!(editor.test_pick().unwrap().label, "Second reading"));
        submit(app);
        app.run_until(LIMIT, |_| task.is_finished());
        assert_eq!(task.get(), Some(&Some((region_result, region_result))));
        app.read(|editor| assert!(!editor.picking() && editor.activities.view().is_none()));
    });
}

#[test]
fn apply_returns_coverage_and_keeps_the_view_without_starting_an_activity() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    with_application(editor, |app| {
        let before = app.read(|editor| {
            (
                editor.document.view().showing_source(),
                editor.document.view().viewport(),
            )
        });
        let cx = app.access();
        let mut selection = Box::pin(pick(&cx, Display::sample("Region only")));
        assert!(
            futures_lite::future::block_on(futures_lite::future::poll_once(&mut selection))
                .is_none()
        );
        let expected = app.read(region);
        submit(app);
        // The receiver has not resumed yet: Apply itself must dismiss the tool.
        app.read(|editor| {
            assert!(!editor.has_hosted_tool());
            assert!(!editor.interaction_blocked() && editor.activities.view().is_none());
            assert_eq!(
                (
                    editor.document.view().showing_source(),
                    editor.document.view().viewport()
                ),
                before
            );
        });
        assert_eq!(pollster::block_on(selection), Some(expected));
    });
}

#[test]
fn an_unpolled_pick_owns_its_installation_until_dropped() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    with_application(editor, |app| {
        let cx = app.access();
        let reading = pick(&cx, Display::sample("Unpolled"));
        app.read(|editor| assert!(editor.picking()));
        app.update(|_| drop(reading));
        app.pump();
        app.read(|editor| assert!(!editor.has_hosted_tool()));
    });
}

#[test]
fn dropping_a_registered_picker_inside_a_model_borrow_immediately_ends_its_tool() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    with_application(editor, |app| {
        let cx = app.access();
        let mut reading = Box::pin(pick(&cx, Display::sample("Dropped reading")));
        assert!(
            futures_lite::future::block_on(futures_lite::future::poll_once(&mut reading)).is_none()
        );
        app.read(|editor| assert!(editor.picking()));
        app.update(|editor| {
            drop(reading);
            assert!(!editor.picking() && !editor.has_hosted_tool());
        });
        app.read(|editor| assert!(!editor.has_hosted_tool() && !editor.interaction_blocked()));
    });
}

#[test]
fn abandoned_registration_cleanup_cannot_withdraw_a_successor() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    with_application(editor, |app| {
        let cx = app.access();
        let mut reading = Box::pin(pick(&cx, Display::sample("Old reading")));
        assert!(
            futures_lite::future::block_on(futures_lite::future::poll_once(&mut reading)).is_none()
        );
        app.update(|editor| {
            editor.begin_crop();
            drop(reading);
        });
        app.pump();
        app.read(|editor| assert!(editor.cropping() && !editor.picking()));
    });
}

#[test]
fn a_late_first_poll_does_not_replace_a_newer_tool() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    with_application(editor, |app| {
        let task = launch(app, Display::sample("Late reading"), |_, _| Ok(42));
        app.update(Editor::begin_crop);
        app.run_until(LIMIT, |_| task.is_finished());
        assert_eq!(task.get(), Some(&None));
        app.read(|editor| assert!(editor.cropping()));
    });
}

#[test]
fn a_pick_refuses_reserved_input_without_replaying_after_release() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    with_application(editor, |app| {
        let block = app.update(|editor| editor.workspace_input.block());
        let task = launch(app, Display::sample("Blocked reading"), |_, _| Ok(42));
        drop(block);
        app.run_until(LIMIT, |_| task.is_finished());
        assert_eq!(task.get(), Some(&None));
        app.read(|editor| assert!(!editor.picking()));

        let retry = launch(app, Display::sample("Fresh reading"), |_, _| Ok(42));
        app.pump();
        app.read(|editor| assert!(editor.picking()));
        app.enter(|editor, cx| editor.finish_pick(cx));
        app.run_until(LIMIT, |_| retry.is_finished());
        assert_eq!(retry.get(), Some(&None));
    });
}

#[test]
fn crop_replaces_an_unpolled_dmin_picker_without_measuring() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let before = editor.document.accepted();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.start_dmin_pick(cx);
            assert!(editor.picking());
            editor.begin_crop();
        });
        app.run_until(LIMIT, |editor| {
            editor.picker_task(PickerCase::Dmin).unwrap().is_finished()
        });
        app.read(|editor| {
            assert!(editor.cropping() && !editor.picking());
            assert!(!editor.measurement_pending());
            assert_eq!(editor.document.accepted().project, before.project);
        });
    });
}

#[test]
fn cancellation_before_submission_returns_no_value_without_running_measurement() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let called = Arc::new(AtomicBool::new(false));
    with_application(editor, |app| {
        let sampled = called.clone();
        let task = launch(app, Display::sample("Cancelled selection"), move |_, _| {
            sampled.store(true, Ordering::Relaxed);
            Ok(42)
        });
        app.pump();
        app.enter(|editor, cx| editor.finish_pick(cx));
        app.run_until(LIMIT, |_| task.is_finished());
        assert_eq!(task.get(), Some(&None));
        assert!(!called.load(Ordering::Relaxed));
    });
}

#[test]
fn cancellation_after_submission_but_before_dispatch_does_not_admit_measurement() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let called = Arc::new(AtomicBool::new(false));
    with_application(editor, |app| {
        let sampled = called.clone();
        let task = launch(app, Display::sample("Withdrawn submission"), move |_, _| {
            sampled.store(true, Ordering::Relaxed);
            Ok(42)
        });
        app.pump();
        submit(app);
        app.update(|_| drop(task));
        app.run_until(LIMIT, |editor| !editor.picking());
        assert!(!called.load(Ordering::Relaxed));
        app.read(|editor| {
            assert!(!editor.interaction_blocked() && editor.activities.view().is_none())
        });
    });
}

#[test]
fn retirement_withdraws_running_work_without_releasing_its_physical_inputs() {
    for drop_caller in [false, true] {
        let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
        editor.document.cache.set_budget(0);
        let image = editor.source_context().unwrap().capture;
        let source = Arc::downgrade(&image);
        let gpu = editor.gpu.clone().unwrap();
        let before = editor.document.accepted().project.clone();
        let gate = testing::Gate::install(&mut editor);
        let resumed = Rc::new(Cell::new(false));
        with_application(editor, |app| {
            let continued = resumed.clone();
            let task = app
                .access()
                .spawn(move |cx| async move {
                    let region = pick(&cx, Display::sample("Held measurement")).await?;
                    let (ui, gate) = cx.read(|editor| {
                        (
                            editor.context(&cx),
                            editor
                                .document
                                .viewer
                                .visit
                                .measurement_gate
                                .borrow()
                                .clone(),
                        )
                    });
                    let value = measurement::run(&ui, "Held measurement", async move {
                        measurement::query(gate, move |_| {
                            crate::sampling::camera::reference_coverage(
                                &image,
                                None,
                                region,
                                &gpu.evaluation,
                                &gpu.queue,
                            )
                        })
                        .await
                    })
                    .await;
                    continued.set(true);
                    value
                })
                .unwrap();
            app.pump();
            submit(app);
            let call = gate.next(app);
            if drop_caller {
                app.update(|_| drop(task));
            } else {
                app.update(|editor| editor.activities.view().unwrap().request_cancel());
                app.run_until(LIMIT, |_| task.is_finished());
                assert_eq!(task.get(), Some(&None));
            }
            app.run_until(LIMIT, |editor| !editor.measurement_pending());
            assert!(call.cancelled.is_cancelled());
            assert!(source.upgrade().is_some());
            assert_eq!(resumed.get(), !drop_caller);
            app.update(|editor| {
                editor.document.view().set_loaded(None);
                editor.begin_crop();
            });
            let completed = call.completed.clone();
            call.run();
            completed.wait(app);
            // Retired physical work has no UI continuation to wake the application.
            let deadline = std::time::Instant::now() + LIMIT;
            while source.upgrade().is_some() {
                app.pump();
                assert!(
                    std::time::Instant::now() < deadline,
                    "worker kept its input (drop caller: {drop_caller})"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
            app.read(|editor| {
                assert!(editor.cropping());
                assert!(editor.activities.view().is_none());
                assert_eq!(editor.document.accepted().project, before);
            });
        });
    }
}

#[test]
fn errors_and_worker_panics_return_no_value_without_stranding_the_ui() {
    for panic in [false, true] {
        let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
        with_application(editor, |app| {
            let task = launch(app, Display::sample("Failed measurement"), move |_, _| {
                assert!(!panic, "injected worker panic");
                Err::<u32, _>(Error::UnusableSample("test measurement rejected"))
            });
            app.pump();
            submit(app);
            app.run_until(LIMIT, |editor| task.is_finished() && !editor.picking());
            assert_eq!(task.get(), Some(&None));
            app.read(|editor| {
                assert!(!editor.interaction_blocked());
                assert!(editor.activities.view().is_none());
                assert!(
                    editor.status.get().contains(if panic {
                        "panicked"
                    } else {
                        "test measurement rejected"
                    }),
                    "{}",
                    editor.status
                );
            });
        });
    }
}

#[test]
fn photo_retirement_cancels_the_picker_but_not_an_independently_owned_caller() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    with_application(editor, |app| {
        let task = launch(app, Display::sample("Visit reading"), |_, _| Ok(42));
        app.pump();
        app.update(|editor| editor.replace_photo_scope(editor.document.view().id()));
        app.run_until(LIMIT, |_| task.is_finished());
        assert_eq!(task.get(), Some(&None));
        app.read(|editor| assert!(!editor.picking() && !editor.interaction_blocked()));
    });
}

#[test]
fn a_submitted_dmin_pick_finishes_without_displacing_a_new_picker() {
    let editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            assert!(editor.dmin().is_none());
            editor.start_dmin_pick(cx);
            editor.set_test_pick_region(Some(region(editor)));
            editor.apply_pick(cx);
            assert!(!editor.picking());
            editor.start_film_balance(cx);
        });
        app.run_until(LIMIT, |editor| {
            editor.picker_task(PickerCase::Dmin).unwrap().is_finished()
        });
        app.read(|editor| {
            assert!(editor.dmin().is_some(), "{}", editor.status);
            assert_eq!(
                editor.test_pick(),
                Some(crate::editor::white_balance::FILM_BASELINE)
            );
        });
    });
}
