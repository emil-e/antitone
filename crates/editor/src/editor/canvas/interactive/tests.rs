use super::*;
use crate::geometry::{Composition, FramePoint};
use crate::photographic::parameters::ProcessingParameters;
use crate::processing::{InputSettings, NegativeInput};

pub(super) fn inspection(ev: f64) -> PhotographRequest {
    PhotographRequest::inspection(ProcessingParameters::source_inspection(ev).unwrap()).unwrap()
}

pub(super) fn recipe(
    pixels: &source::Context,
    composition: Composition,
    input: impl Into<InputSettings>,
    roll: RollSettings,
) -> crate::image_recipe::ImageRecipe {
    let input = input.into();
    let path = pixels.source.path();
    let mode = crate::project::DevelopmentWhiteBalance::for_input(&input);
    let development = crate::source::Development::from_developed(&pixels.source, mode).unwrap();
    let record = crate::project::Source {
        id: SourceId(0),
        path: path.into(),
        capture_time: None,
        starting_ev: None,

        white_balance: Some(crate::project::RecordedWhiteBalance {
            mode: mode,
            gains: development.white_balance,
        }),
        orientation: Default::default(),
        crop: None,
        repairs: Default::default(),
        adjustment_layers: None,
    };
    let metadata = crate::development_metadata::Metadata {
        entries: vec![crate::development_metadata::Entry {
            initial_photo: None,
            source: record.id,
            origin: path.to_owned(),
            development,
        }],
    };
    let development =
        crate::development_metadata::Capture::for_source(&record, path, mode, &metadata);
    crate::image_recipe::ImageRecipe {
        neutral: crate::image_recipe::SourceRecipe {
            source: SourceId(0),
            source_development: development,
            input: input.interpretation(),
            reference: pixels.reference.clone(),
            correction: None,
        },
        denoise: input.noise_reduction(),
        roll,
        grade: crate::adjustment_layers::AdjustmentLayerSnapshot::new(Vec::new()).unwrap(),
        composition,
        grain: Default::default(),
        halation: Default::default(),
        luts: Default::default(),
        repairs: Vec::new(),
    }
}

pub(super) fn demand(
    frame: FrameRaster,
    pixels: source::Context,
    capture: PhotographRequest,
) -> Demand {
    Demand {
        frame,
        pixels,
        capture,
        target: OutputTarget::Srgb,
        rendering: OnceLock::new(),
    }
}

#[test]
fn demand_revision_tracks_view_intent_and_idle_requires_presentation() {
    let frame = FrameRaster::full(
        Composition::new(
            [0, 0, 32, 24].into(),
            Default::default(),
            Default::default(),
        )
        .unwrap(),
    )
    .unwrap();
    let capture = inspection(0.);

    let mut working = WorkingView::default();
    assert_eq!(working.revision(), None);

    assert!(working.observe(frame, capture.clone(), OutputTarget::Srgb));
    let initial_revision = working.revision();
    assert!(!working.observe(frame, capture.clone(), OutputTarget::Srgb));
    assert_eq!(working.revision(), initial_revision);

    assert!(working.observe(frame, capture.clone(), OutputTarget::DisplayP3));
    assert!(working.revision() > initial_revision);
    let mut revisit = working.for_visit();
    assert!(revisit.observe(frame, capture, OutputTarget::Srgb));

    working.changed_at = Some(std::time::Instant::now() - Duration::from_secs(1));
    assert!(
        !working.idle(),
        "elapsed time without accepted physical presentation is not idle readiness"
    );

    working.clear();
    assert_eq!(working.revision(), None);
}

#[test]
fn completed_frames_keep_their_own_processing_until_scope_retirement() {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let renderer = crate::render_fixture::RenderFixture::new(&device, &queue)
            .await
            .unwrap();
        let kernels = ViewKernels::new(&device).await.unwrap();

        let scan = DevelopedSource::open(
            &std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                .join("tests/fixtures/raw/patches.dng"),
            Some([1.; 4]),
        )
        .unwrap();
        let input = source::Context {
            reference: None,
            source: scan.clone(),
            correction: Default::default(),
        };
        let composition =
            Composition::new(scan.area(), Default::default(), Default::default()).unwrap();
        let dimensions = composition.size();
        let frame = FrameRaster::new(
            composition,
            FramePoint([0., 0.]),
            FramePoint(dimensions.map(|n| f64::from(n) / 2.)),
            [32, 24],
        )
        .unwrap();
        let cal = Calibration {
            dmin: DVec3::new(0.19, 0.14, 0.12),
            dmax: DVec3::new(0.008, 0.004, 0.002),
        };
        let original = recipe(&input, composition, cal, Default::default());
        let capture = PhotographRequest::Recipe(Arc::new(original.clone()));
        let first = demand(frame, input.clone(), capture.clone());
        let mut changed_basis = original.clone();
        changed_basis.neutral.input = InputSettings::from(NegativeInput {
            gamma: 0.7,
            ..cal.into()
        })
        .interpretation();
        let mut changed_support = original;
        changed_support.grain.enabled = true;
        let replacements = [
            ("basis", Some(changed_basis)),
            ("support", Some(changed_support)),
            ("clear", None),
            ("drop", None),
        ];

        for (retirement, replacement) in replacements {
            let mut working = WorkingView::new(device.clone(), queue.clone());
            let mailbox = working.mailbox.clone();
            working.request(first.clone());
            let complete = acquire_images(
                &mailbox,
                renderer.evaluation(),
                &PreviewRenderer::new(
                    renderer.evaluation().clone(),
                    queue.clone(),
                    renderer.looks().clone(),
                ),
                &renderer.drt,
                &kernels,
                &queue,
            )
            .await
            .unwrap();
            working.acquired(complete);
            let acquired = Arc::downgrade(mailbox.0.lock().unwrap().completed.as_ref().unwrap());
            assert!(working.support_ready());
            let initial_detail = working.source().unwrap().clone();
            assert!(working.underlay().is_some());
            working.render(&egui::Context::default()).unwrap();
            let underlay = Arc::downgrade(working.underlay_rendered.as_ref().unwrap());

            let mut moved = first.clone();
            moved.frame.min.0[0] += 10.;
            moved.frame.max.0[0] += 10.;
            working.request(moved);
            assert!(acquired.upgrade().is_some());
            assert!(underlay.upgrade().is_some());

            if let Some(replacement) = replacement {
                let replacement = PhotographRequest::Recipe(Arc::new(replacement));
                working.request(demand(frame, input.clone(), replacement.clone()));
                if working.support_ready() {
                    let current = working.source().unwrap();
                    assert!(
                        !current.same_product(&initial_detail),
                        "old products cannot satisfy a new capture"
                    );
                    assert!(current.display().unwrap().matches_photograph(&replacement));
                } else {
                    assert!(working.completed_capture().is_none());
                }
                assert!(
                    underlay.upgrade().unwrap().matches_photograph(&capture),
                    "retained frames keep the settings belonging to their source"
                );
                working.clear();
            } else if retirement == "clear" {
                working.clear();
            } else {
                drop(working);
            }

            assert!(mailbox.0.lock().unwrap().completed.is_none());
            assert!(
                acquired.upgrade().is_none(),
                "{retirement}: the mailbox cannot retain retired support"
            );
            assert!(
                underlay.upgrade().is_none(),
                "{retirement}: retired support cannot hold a rendered underlay"
            );
        }
    });
}

fn spec(offset: f64) -> FrameRaster {
    let composition = Composition::new(
        Rect {
            x: 12,
            y: 14,
            width: 4096,
            height: 3072,
        },
        Default::default(),
        Default::default(),
    )
    .unwrap();
    FrameRaster::new(
        composition,
        FramePoint([offset, 0.]),
        FramePoint([2048. + offset, 1536.]),
        [1920, 1080],
    )
    .unwrap()
}

#[test]
fn demand_coalesces_navigation_and_rejects_stale_products() {
    let mut working = WorkingView::default();
    // These requests exercise mailbox coalescing, not acquisition of the synthetic view geometry.
    let input = source::Context {
        reference: None,
        source: crate::editor::tests::developed_fixture(),
        correction: Default::default(),
    };
    let at = |offset| demand(spec(offset), input.clone(), inspection(0.));
    let first = at(0.);
    working.request(first.clone());
    for n in 1..40 {
        working.request(at(f64::from(n)));
    }
    let last = at(39.);
    assert!(
        working
            .mailbox
            .0
            .lock()
            .unwrap()
            .demand
            .as_ref()
            .map(|demand| demand.frame)
            == Some(last.frame)
    );

    working.acquired(Completion {
        owner: Arc::downgrade(&working.mailbox),
        demand: Arc::new(first),
        result: Err(Error::Gpu("obsolete failure".into())),
    });
    working.request(last.clone());
    assert!(working.error.is_none());
    assert!(working.failed.is_none());
    working.acquired(Completion {
        owner: Arc::downgrade(&working.mailbox),
        demand: Arc::new(last.clone()),
        result: Err(Error::Gpu("current failure".into())),
    });
    for _ in 0..5 {
        working.request(last.clone());
    }
    assert_eq!(
        working.error.as_ref(),
        Some(&Error::Gpu("current failure".into()))
    );
    assert!(
        working.acquisition().is_none(),
        "unchanged failure does not spin retries"
    );

    working.clear();
    assert!(working.mailbox.0.lock().unwrap().demand.is_none());
    assert!(working.error.is_none());
}

#[test]
fn the_same_captured_demand_does_not_give_a_departed_owner_continuation_rights() {
    let pixels = source::Context {
        reference: None,
        source: crate::editor::tests::developed_fixture(),
        correction: Default::default(),
    };
    let captured = demand(spec(0.), pixels, inspection(0.));
    let mut former = WorkingView::default();
    former.request(captured.clone());
    let departed = Arc::downgrade(&former.mailbox);
    let mut current = former.for_visit();
    current.request(captured.clone());
    drop(former);
    current.acquired(Completion {
        owner: departed,
        demand: Arc::new(captured.clone()),
        result: Err(Error::Gpu("departed failure".into())),
    });
    assert!(current.error.is_none());
    assert!(current.failed.is_none());
    current.acquired(Completion {
        owner: Arc::downgrade(&current.mailbox),
        demand: Arc::new(captured),
        result: Err(Error::Gpu("live failure".into())),
    });
    assert_eq!(
        current.error.as_ref(),
        Some(&Error::Gpu("live failure".into()))
    );
}

#[test]
fn a_departed_downstream_capture_cannot_latch_failure_for_the_same_native_request() {
    let source = crate::editor::tests::developed_fixture();
    let area = source.area();
    let composition = Composition::new(area, Default::default(), Default::default()).unwrap();
    let frame = FrameRaster::full(composition).unwrap();
    let pixels = source::Context {
        source,
        reference: None,
        correction: Default::default(),
    };
    let original = recipe(
        &pixels,
        composition,
        InputSettings::Digital {},
        Default::default(),
    );
    let first = demand(
        frame,
        pixels,
        PhotographRequest::Recipe(Arc::new(original.clone())),
    );
    let mut working = WorkingView::default();
    working.request(first.clone());
    let departed = Completion {
        owner: Arc::downgrade(&working.mailbox),
        demand: working.mailbox.0.lock().unwrap().demand.clone().unwrap(),
        result: Err(Error::Gpu("old downstream failure".into())),
    };
    let mut latest = first;
    latest.capture = PhotographRequest::Recipe(Arc::new(crate::image_recipe::ImageRecipe {
        roll: RollSettings {
            exposure: 1.,
            ..original.roll
        },
        ..original
    }));
    working.request(latest.clone());
    working.acquired(departed);
    assert!(working.error.is_none());
    assert!(working.failed.is_none());
    let current = Completion {
        owner: Arc::downgrade(&working.mailbox),
        demand: working.mailbox.0.lock().unwrap().demand.clone().unwrap(),
        result: Err(Error::Gpu("current downstream failure".into())),
    };
    working.acquired(current);
    assert_eq!(
        working.error.as_ref(),
        Some(&Error::Gpu("current downstream failure".into()))
    );
    working.request(latest);
    assert!(
        working.acquisition().is_none(),
        "unchanged failed capture must not spin"
    );
}

#[test]
fn repeated_view_capture_does_not_wake_a_blocked_acquisition_or_repaint_loop() {
    let input = source::Context {
        reference: None,
        source: crate::editor::tests::developed_fixture(),
        correction: Default::default(),
    };
    let mut working = WorkingView::default();
    let demand = demand(spec(0.), input, inspection(0.));
    working.request(demand.clone());
    let changed = working.mailbox.1.listen();
    working.request(demand.clone());
    let mut changed = Box::pin(changed);
    pollster::block_on(std::future::poll_fn(|cx| {
        assert!(
            std::future::Future::poll(changed.as_mut(), cx).is_pending(),
            "unchanged paint demand must not create another host wake"
        );
        std::task::Poll::Ready(())
    }));
    let mut next = demand;
    next.frame = spec(10.);
    working.request(next);
    pollster::block_on(changed);
}

#[test]
fn changed_demand_retires_failure_but_repaints_do_not_restart_it() {
    let pixels = source::Context {
        reference: None,
        source: crate::editor::tests::developed_fixture(),
        correction: Default::default(),
    };
    let mut working = WorkingView::default();
    working.request(demand(spec(0.), pixels.clone(), inspection(0.)));
    let wanted = working.wanted.clone().unwrap();
    let error = Error::GpuOutOfMemory("injected allocation failure".into());
    assert!(wanted.rendering.set(Err(error.clone())).is_ok());
    working.acquisition_failed(error.clone());
    assert!(working.acquisition().is_none());

    working.request((*wanted).clone());
    assert_eq!(working.error, Some(error.clone()));
    assert!(Arc::ptr_eq(working.wanted.as_ref().unwrap(), &wanted));
    assert!(
        working.acquisition().is_none(),
        "unchanged demand must stay failed"
    );

    working.request(demand(spec(8.), pixels, inspection(0.)));
    assert!(working.error.is_none());
    assert!(working.acquisition().is_some());
    let changed = working.wanted.as_ref().unwrap();
    assert!(!wanted.same_calculation(changed));
    assert!(
        changed.rendering.get().is_none(),
        "the new request must not inherit a cached error"
    );

    working.acquired(Completion {
        owner: Arc::downgrade(&working.mailbox),
        demand: wanted,
        result: Err(error),
    });
    assert!(
        working.error.is_none(),
        "a superseded failure cannot fail the new request"
    );
    assert!(working.acquisition().is_some());

    working.acquisition_failed(Error::Gpu("injected calculation failure".into()));
    let mut revisit = working.for_visit();
    assert!(revisit.error.is_none());
    revisit.request((*working.wanted.as_ref().unwrap().as_ref()).clone());
    assert!(
        revisit.acquisition().is_some(),
        "a new visit must not inherit a failure"
    );
}
