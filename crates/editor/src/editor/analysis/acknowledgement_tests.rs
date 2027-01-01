use super::workflow_tests::{LIMIT, fixture};
use super::*;
use crate::{
    application::test_support::{TestApplication, with_application},
    capture as capture_loading,
};
use std::{cell::Cell, rc::Rc, sync::mpsc};

// Substitute only the numerical work. Initiation, decision ownership and completion
// still run through the feature continuation.
fn start_cpu(
    app: &TestApplication<'_, Editor>,
    fitting: bool,
    entered: mpsc::Sender<()>,
    resume: mpsc::Receiver<()>,
    returned: mpsc::Sender<()>,
    continued: Rc<Cell<bool>>,
) {
    fn work<I, T>(
        entered: mpsc::Sender<()>,
        resume: mpsc::Receiver<()>,
        returned: mpsc::Sender<()>,
        continued: Rc<Cell<bool>>,
    ) -> testing::Work<I, T> {
        Box::new(move |_, stopped| {
            Box::pin(async move {
                let result = background::compute(&stopped, move || {
                    entered.send(()).unwrap();
                    resume.recv_timeout(LIMIT).unwrap();
                    returned.send(()).unwrap();
                    Ok(())
                })
                .await;
                continued.set(true);
                result.map(|_| None).map_err(|error| error.to_string())
            })
        })
    }
    app.enter(|editor, access| {
        let request = editor.analysis_request().unwrap();
        if fitting {
            *editor.document._analysis.workers.fit.borrow_mut() =
                Some(work(entered, resume, returned, continued));
            editor.start_reviewed_fit(testing::reviewed(request, |_| Areas::default()), access);
        } else {
            *editor.document._analysis.workers.preparation.borrow_mut() =
                Some(work(entered, resume, returned, continued));
            editor.prepare_analysis_review(request, access);
        }
    });
}

#[test]
fn cancel_during_camera_evidence_delivery_keeps_feedback_until_worker_acknowledgement() {
    let loader = capture_loading::CaptureLoader::new();
    let editor = fixture(loader.clone());
    let provider = loader.provider(None);
    let (entered, starts) = oneshot::channel();
    let (release, resume) = mpsc::channel();
    let (returned, returns) = mpsc::channel();
    let continued = Rc::new(Cell::new(false));
    with_application(editor, |app| {
        let staged = app
            .access()
            .spawn(|_| async move { starts.await.unwrap() })
            .unwrap();
        let completed = continued.clone();
        app.enter(|editor, cx| {
            let request = editor.analysis_request().unwrap();
            *editor.document._analysis.workers.fit.borrow_mut() =
                Some(Box::new(move |request, stopped| {
                    Box::pin(async move {
                        let id = request.document.project.photos[0].id;
                        let samples = Sampler::default()
                            .acquire(&request.document, id, provider, &stopped)
                            .await
                            .map_err(|error| error.to_string())?
                            .expect("authored RAW supplies a sample grid");
                        let captured = background::compute(&stopped, move || {
                            entered.send(Arc::downgrade(&samples.grid)).unwrap();
                            resume.recv_timeout(LIMIT).unwrap();
                            returned.send(()).unwrap();
                            Ok(samples)
                        })
                        .await
                        .map_err(|error| error.to_string())?;
                        completed.set(true);
                        assert!(captured.is_none());
                        Ok(None)
                    })
                }));
            editor.start_reviewed_fit(testing::reviewed(request, |_| Areas::default()), cx);
        });
        app.run_until(LIMIT, |_| staged.is_finished());
        let camera = staged.get().expect("sampling lease observed");
        assert!(camera.upgrade().is_some());
        app.update(Editor::cancel_analysis);
        app.pump();
        app.read(|editor| {
            assert!(editor.analysis_fitting());
            assert!(editor.interaction_blocked() && !editor.document_command_available());
            assert!(editor.activities.view().unwrap().cancel_label().is_none());
        });
        assert!(!continued.get());
        assert!(matches!(returns.try_recv(), Err(mpsc::TryRecvError::Empty)));
        release.send(()).unwrap();
        app.run_until(LIMIT, |editor| !editor.interaction_blocked());
        returns.recv_timeout(LIMIT).unwrap();
        assert!(continued.get());
        assert!(camera.upgrade().is_none());
        app.read(|editor| {
            assert!(editor.activities.view().is_none());
            assert!(
                editor.status.get().contains("cancelled"),
                "{}",
                editor.status
            );
        });
    });
    loader.close();
}

#[test]
fn user_cancel_waits_for_running_cpu_acknowledgement_in_preparation_and_fitting() {
    for fitting in [false, true] {
        let scheduler = capture_loading::CaptureLoader::new();
        let editor = fixture(scheduler.clone());
        let (entered, starts) = mpsc::channel();
        let (release, resume) = mpsc::channel();
        let (returned, returns) = mpsc::channel();
        let continued = Rc::new(Cell::new(false));
        with_application(editor, |app| {
            start_cpu(app, fitting, entered, resume, returned, continued.clone());
            app.pump();
            starts.recv_timeout(LIMIT).unwrap();
            app.read(|e| assert!(e.activities.view().unwrap().cancel_label().is_some()));
            app.update(Editor::cancel_analysis);
            app.pump();
            app.read(|e| {
                assert!(e.interaction_blocked() && !e.document_command_available());
                let activity = e.activities.view().unwrap();
                assert!(activity.cancel_label().is_none() && activity.measured.is_none());
                assert!(e.analysis_preparing() || e.analysis_fitting());
            });
            assert!(!continued.get());
            assert!(matches!(returns.try_recv(), Err(mpsc::TryRecvError::Empty)));
            release.send(()).unwrap();
            app.run_until(LIMIT, |e| !e.interaction_blocked());
            app.read(|e| {
                assert!(e.activities.view().is_none());
                assert!(!e.analysis_preparing() && !e.analysis_fitting());
                assert!(e.status.get().contains("cancelled"), "{}", e.status);
            });
            returns.recv_timeout(LIMIT).unwrap();
            assert!(continued.get());
        });
        scheduler.close();
    }
}

#[test]
fn application_retirement_drops_cpu_continuation_while_the_worker_finishes() {
    let scheduler = capture_loading::CaptureLoader::new();
    let editor = fixture(scheduler.clone());
    let (entered, starts) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let (returned, returns) = mpsc::channel();
    let continued = Rc::new(Cell::new(false));
    with_application(editor, |app| {
        start_cpu(app, false, entered, resume, returned, continued.clone());
        app.pump();
        starts.recv_timeout(LIMIT).unwrap();
        let stopped = app.read(|e| e.document.analysis_operation().unwrap().cancelled.clone());
        app.close_execution();
        assert!(stopped.is_cancelled() && !continued.get());
        release.send(()).unwrap();
        returns.recv_timeout(LIMIT).unwrap();
    });
    futures_lite::future::block_on(crate::background::run(|_| {})).unwrap();
    assert!(!continued.get());
    scheduler.close();
}

#[test]
fn cancellation_before_first_poll_acknowledges_without_starting_a_cpu_stage() {
    let scheduler = capture_loading::CaptureLoader::new();
    let editor = fixture(scheduler.clone());
    let (entered, starts) = mpsc::channel();
    let (_release, resume) = mpsc::channel();
    let (returned, _returns) = mpsc::channel();
    with_application(editor, |app| {
        start_cpu(
            app,
            false,
            entered,
            resume,
            returned,
            Rc::new(Cell::new(false)),
        );
        app.update(Editor::cancel_analysis);
        app.run_until(LIMIT, |e| !e.interaction_blocked());
        assert!(matches!(
            starts.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        app.read(|e| assert!(!e.analysis_preparing() && e.activities.view().is_none()));
    });
    scheduler.close();
}
