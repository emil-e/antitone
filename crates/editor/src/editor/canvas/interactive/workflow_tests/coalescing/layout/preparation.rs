use super::*;
use crate::application::test_support::TestApplication;
use std::{
    future::Future,
    sync::atomic::{AtomicUsize, Ordering},
    task::{Context, Wake, Waker},
};

#[derive(Default)]
struct Wakes(AtomicUsize);
impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn await_production(
    app: &mut TestApplication<'_, Editor>,
    entered: futures_channel::oneshot::Receiver<()>,
) {
    let waiting = app
        .access()
        .spawn(move |_| async move { entered.await.unwrap() })
        .unwrap();
    app.run_until(Duration::from_secs(15), |_| waiting.is_finished());
}

fn check_wake(app: &TestApplication<'_, Editor>, action: impl FnOnce()) {
    let mailbox = app.read(|e| e.document.visit.working_view.mailbox.clone());
    let mut waiting = Box::pin(mailbox.1.listen());
    let wakes = Arc::new(Wakes::default());
    let waker = Waker::from(wakes.clone());
    let mut task = Context::from_waker(&waker);
    assert!(waiting.as_mut().poll(&mut task).is_pending());
    action();
    assert!(wakes.0.load(Ordering::Relaxed) > 0);
    assert!(waiting.as_mut().poll(&mut task).is_ready());
}

#[test]
fn viewport_replacement_retires_old_publication_while_work_is_pending() {
    preparation_survives_view_change(false);
}

#[test]
fn retiring_a_view_wakes_waiters_and_a_new_view_can_publish() {
    preparation_survives_view_change(true);
}

#[test]
fn source_and_visit_replacement_retire_old_publication_without_pinning_the_source() {
    for replace_visit in [false, true] {
        let (editor, base) = fixture();
        let old_source = Arc::downgrade(&base.pixels.source);
        let authored = crate::dng_fixture::Fixture {
            side: 128,
            ramp: true,
            ..Default::default()
        }
        .write();
        let scan = DevelopedSource::open(authored.path(), None).unwrap();
        let composition =
            Composition::new(scan.area(), Default::default(), Default::default()).unwrap();
        let frame = FrameRaster::new(
            composition,
            FramePoint([0., 0.]),
            FramePoint(composition.size().map(f64::from)),
            [64, 48],
        )
        .unwrap();
        let next = demand(
            frame,
            source::Context {
                reference: None,
                source: scan,
                correction: Default::default(),
            },
            inspection(0.),
        );
        assert!(!base.same_source(&next));
        let services = editor.source_services.as_ref().unwrap().clone();
        services.evaluation.set_retention_limit(0);
        let (entered, release) = park_production(&editor);
        with_application(editor, |app| {
            app.enter(|editor, cx| editor.request_working(base, cx));
            await_production(app, entered);
            assert!(old_source.upgrade().is_some());
            check_wake(app, || {
                app.enter(|editor, cx| {
                    if replace_visit {
                        editor.replace_photo_scope(editor.document.visit.current_source);
                    }
                    editor.request_working(next.clone(), cx);
                })
            });
            let _ = release.send(());
            app.run_until(Duration::from_secs(15), |e| {
                old_source.upgrade().is_none() && e.document.visit.working_view.support_ready()
            });
            app.update(|editor| {
                assert_coherent(editor, &next);
            });
            assert_eq!(services.evaluation.retained_bytes(), 0);
        });
    }
}

#[test]
fn eviction_retires_optional_ownership_without_withdrawing_pending_publication() {
    let (editor, wanted) = fixture();
    let services = editor.source_services.as_ref().unwrap().clone();
    services.evaluation.set_retention_limit(8 << 20);
    let (entered, release) = park_production(&editor);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
        await_production(app, entered);
        services.evaluation.set_retention_limit(0);
        app.read(|editor| {
            let working = &editor.document.visit.working_view;
            assert!(!working.support_ready() && working.task.is_some());
        });
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        assert_eq!(services.evaluation.retained_bytes(), 0);
        app.update(|editor| {
            assert_coherent(editor, &wanted);
        });
    });
}

fn preparation_survives_view_change(retire_view: bool) {
    let (editor, base) = fixture();
    let first = pane(&base, [16., 16.], [112., 88.]);
    let latest = pane(&base, [24., 20.], [120., 92.]);
    let services = editor.source_services.as_ref().unwrap().clone();
    let budget = 8 << 20;
    services.evaluation.set_retention_limit(budget);
    let (entered, release) = park_production(&editor);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(first, cx));
        await_production(app, entered);
        if retire_view {
            check_wake(app, || {
                app.update(|e| e.document.visit.working_view.clear())
            });
            app.read(|editor| {
                let working = &editor.document.visit.working_view;
                assert!(working.task.is_none() && working.preview_preparation().is_none());
            });
        }
        app.enter(|editor, cx| editor.request_working(latest.clone(), cx));
        let _ = release.send(());
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        app.update(|editor| assert_eq!(assert_coherent(editor, &latest).frame(), latest.frame));
        assert!(services.evaluation.retained_bytes() <= budget);
    });
}
