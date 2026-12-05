use super::*;
use crate::{
    application::test_support::with_application,
    editor::{
        correction::{Resources as CorrectionResources, testing::Hold},
        source::provider_fixture::ProviderFixture,
    },
    source::{Priority, SourceLoader},
};
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

fn pending_map(request: &mut Request, device: &wgpu::Device) -> CorrectionResources {
    let source = request.document.project.source(request.selected).unwrap();
    let settings = crate::flat_field::FlatFieldSettings::new(
        "reference.dng",
        Arc::new(
            crate::flat_field::FlatField::from_nodes(
                request.document.fixture_area(source.id),
                [2, 2],
                vec![glam::DVec3::new(1.1, 0.9, 1.05); 4],
            )
            .unwrap(),
        ),
    );
    *request.document.project.input.flat_field_mut().unwrap() = Some(settings.clone());
    let correction = CorrectionResources::prepare(Some(settings), Some(device.clone()));
    assert!(correction.pending());
    correction
}

#[test]
fn fits_prepare_their_shared_map_before_sources_and_cancel_one_consumer_only() {
    let (mut request, _directory, device, queue) = request();
    approved(&mut request);
    let correction = pending_map(&mut request, &device);
    let scheduler = SourceLoader::new();
    let captured = correction.clone();
    let (provider, control) = ProviderFixture::holding(scheduler.provider(None), move |_, _| {
        assert!(
            captured.prepared().is_some(),
            "source admitted before captured map was ready"
        );
        true
    });
    let renderer = crate::editor::display::DisplayFixture::for_device(&device)
        .get(&device, &queue)
        .unwrap();
    let cancelled = Cancellation::default();
    with_application(Vec::<Result<Option<Fit>, Error>>::new(), |app| {
        let mut tasks = Vec::new();
        for stop in [cancelled.clone(), Cancellation::default()] {
            let evaluation = renderer.evaluation().clone();
            let queue_and_gate = queue.clone();
            let request = request.clone();
            let resources = super::super::Resources {
                correction: correction.clone(),
                hold_correction: None,
                sources: provider.clone(),
                sampling_inputs: Default::default(),
                initialization: Arc::default(),
            };
            tasks.push(
                app.access()
                    .spawn(move |cx| async move {
                        let result =
                            Fit::acquire(evaluation, queue_and_gate, request, resources, &stop)
                                .await;
                        cx.update(move |results| results.push(result));
                    })
                    .unwrap(),
            );
        }
        let first = control.wait_in(app, Duration::from_secs(30));
        let second = control.wait_in(app, Duration::from_secs(30));
        assert_eq!(first.key, second.key);
        assert_eq!(first.priority, Priority::Foreground);
        assert_eq!(second.priority, Priority::Foreground);
        app.read(|results| assert!(results.is_empty()));

        cancelled.cancel();
        app.run_until(Duration::from_secs(30), |results| results.len() == 1);
        app.read(|results| assert!(results[0].as_ref().unwrap().is_none()));
        assert_ne!(first.is_retired(), second.is_retired());
        control.allow_future();
        assert_ne!(first.resume(), second.resume());
        app.run_until(Duration::from_secs(30), |results| results.len() == 2);
        let prepared = pollster::block_on(correction.acquire()).unwrap().unwrap();
        app.update(|results| {
            let mut fit = results.pop().unwrap().unwrap().unwrap();
            assert!(Arc::ptr_eq(
                &fit.correction.as_ref().unwrap().gpu,
                &prepared.gpu
            ));
            fit.geometry().unwrap();
            assert_eq!(fit.cameras.len(), 2);
        });
        drop(tasks);
    });
    scheduler.close();
}

#[test]
fn cancelling_fit_at_correction_await_leaves_the_other_fit_waiting() {
    let (mut request, _directory, device, queue) = request();
    approved(&mut request);
    let correction = pending_map(&mut request, &device);
    let hold = Hold::default();
    let scheduler = SourceLoader::new();
    let loads = Arc::new(AtomicUsize::new(0));
    let observed = loads.clone();
    let provider = ProviderFixture::observing(scheduler.provider(None), move |_, _| {
        observed.fetch_add(1, Ordering::Relaxed);
    });
    let display = crate::editor::display::DisplayFixture::for_device(&device)
        .get(&device, &queue)
        .unwrap();

    with_application((), |app| {
        let stop = Cancellation::default();
        let start = |cancelled: Cancellation| {
            let evaluation = display.evaluation().clone();
            let queue = queue.clone();
            let request = request.clone();
            let resources = super::super::Resources {
                correction: correction.clone(),
                hold_correction: Some(hold.clone()),
                sources: provider.clone(),
                sampling_inputs: Default::default(),
                initialization: Arc::default(),
            };
            app.access()
                .spawn(move |_| async move {
                    Fit::acquire(evaluation, queue, request, resources, &cancelled).await
                })
                .unwrap()
        };
        let stopped = start(stop.clone());
        let kept = start(Cancellation::default());

        app.run_until(Duration::from_secs(10), |_| hold.entered() == 2);
        assert!(correction.pending());
        assert!(!stopped.is_finished() && !kept.is_finished());
        assert_eq!(loads.load(Ordering::Relaxed), 0);
        stop.cancel();
        app.run_until(Duration::from_secs(5), |_| stopped.is_finished());
        assert!(pollster::block_on(stopped).unwrap().is_none());
        assert!(correction.pending() && !kept.is_finished());
        assert_eq!(loads.load(Ordering::Relaxed), 0);

        hold.release();
        app.run_until(Duration::from_secs(15), |_| kept.is_finished());
        let mut fit = pollster::block_on(kept).unwrap().unwrap();
        assert!(Arc::ptr_eq(
            fit.correction.as_ref().unwrap(),
            correction.prepared().unwrap()
        ));
        assert_eq!(loads.load(Ordering::Relaxed), 2);
        fit.geometry().unwrap();
        assert_eq!(fit.cameras.len(), 2);
    });
    scheduler.close();
}
