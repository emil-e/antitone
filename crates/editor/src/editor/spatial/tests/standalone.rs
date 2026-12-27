use super::{LIMIT, observed_by_source, paused};
use crate::{
    application::test_support::with_application,
    editor::{
        Activities, ActivityOptions, Document, context::Context, dialogs::Dialogs,
        editing::session::Editing, source_sampling::SamplingInputs, spatial::Service,
        status::Status, workspace_input::WorkspaceInput,
    },
};
use futures_util::FutureExt;
use std::sync::{Arc, atomic::Ordering};

fn roll() -> (Editing, SamplingInputs, Service) {
    let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw");
    let mut document = Document::default();
    document
        .import(&[root.join("roll-0.dng"), root.join("roll-1.dng")])
        .unwrap();
    let samples = SamplingInputs::for_document(&document);
    let editing = Editing::new(document).unwrap();
    let service = Service::new(&editing, samples.access(), None);
    (editing, samples, service)
}

#[test]
fn independent_consumers_share_one_fit_and_recheck_the_roll_after_dialogs() {
    let (editing, samples, service) = roll();
    let accepted = editing.accepted();
    let (sources, starts, counts) = observed_by_source();
    let regions = service.handle();
    service.set_sources(Some(sources.backend.clone()));
    let other = regions.clone();
    with_application((), |app| {
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let mut dialogs = Dialogs::new(input.clone());
        let status = Status::default();
        let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);

        let unrelated = cx.activity(ActivityOptions::new("Export").modal()).unwrap();
        assert!(regions.prepare(&cx).is_none());
        drop(unrelated);

        drop(regions.prepare(&cx).unwrap());
        assert!(input.is_blocked());
        let first = regions.prepare(&cx).unwrap();
        let cancel = crate::cancellation::Cancellation::default();
        let second = other.prepare_with_cancel(&cx, cancel.clone()).unwrap();
        // This request joined the first producer, so its token has no authority over it.
        cancel.cancel();
        app.run_until(LIMIT, |_| !service.preparing());
        assert!(!input.is_blocked());
        let ready = first.now_or_never().unwrap().expect("prepared regions");
        assert!(Arc::ptr_eq(
            &ready,
            &second.now_or_never().unwrap().unwrap()
        ));
        assert!(Arc::ptr_eq(&ready, &service.ready()));
        assert_eq!(ready.sources().len(), 2);
        assert!(samples.retained_bytes() > 0);
        assert_eq!(starts.load(Ordering::SeqCst), 2);
        super::assert_once_per_source(&counts, &accepted);
        assert!(Arc::ptr_eq(&editing.accepted(), &accepted));

        // Even a cache hit can become stale while a dialog holds the consumer.
        let mut waiting = std::pin::pin!(other.prepare(&cx).unwrap());
        assert!(!service.preparing());
        let _answer = cx.dialog(|_, _, _| Some(()));
        assert!(waiting.as_mut().now_or_never().is_none());
        let writer = editing.writer();
        let mut edit = writer.edit("Delete photo").unwrap();
        edit.try_update(|project| project.remove_from_filmstrip(accepted.project.sources[1].id))
            .unwrap();
        writer.commit(edit).unwrap();
        dialogs.paint(&egui::Context::default(), false);
        assert!(!input.is_blocked());
        assert!(waiting.now_or_never().unwrap().is_none());
        assert_eq!(
            status.get(),
            "Regions no longer match the supporting inputs"
        );
    });
    sources.close();
}

#[test]
fn retiring_the_producer_releases_its_sources_and_waiters_even_with_editing_alive() {
    let (editing, _samples, service) = roll();
    let (provider, control) = paused();
    let regions = service.handle();
    service.set_sources(Some(provider));
    with_application((), |app| {
        let activities = Activities::default();
        let dialogs = Dialogs::default();
        let status = Status::default();
        let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);
        let first = regions.prepare(&cx).unwrap();
        let second = regions.prepare(&cx).unwrap();
        let held = control.wait_in(app, LIMIT);
        drop(service);
        assert!(regions.prepare(&cx).is_none());
        assert!(first.now_or_never().unwrap().is_none());
        assert!(second.now_or_never().unwrap().is_none());
        app.pump();
        assert!(held.is_retired());
        assert!(!cx.has_modal());
        assert_eq!(editing.accepted().project.sources.len(), 2);
    });
}
