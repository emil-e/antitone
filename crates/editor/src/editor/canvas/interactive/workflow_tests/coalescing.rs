use super::*;

mod layout;

fn capture(base: &Demand, gamma_delta: f64, warmth: f64) -> Demand {
    let calibration = Calibration {
        dmin: DVec3::splat(0.8),
    };
    let settings = crate::processing::NegativeInput {
        gamma: 0.6 + gamma_delta,
        ..calibration.into()
    };
    let roll = FilmBaseline {
        wb: crate::color::Balance { warmth, tint: 0. },
        exposure: 0.,
    };
    let recipe = recipe(&base.pixels, base.frame.composition, settings, roll);
    demand(
        base.frame,
        base.pixels.clone(),
        PhotographRequest::Recipe(Arc::new(recipe)),
    )
}

fn assert_coherent(editor: &mut Editor, wanted: &Demand) -> Arc<DisplayFrame> {
    let working = &mut editor.document.visit.working_view;
    working.render(&egui::Context::default()).unwrap();
    let frame = working.frame.as_ref().unwrap();
    assert!(frame.satisfies(wanted));
    let rendered = working.regional().unwrap();
    assert_display_capture(rendered, wanted);
    assert!(frame.source.matches_display(rendered));
    rendered.clone()
}

fn fresh_pixels(
    services: &source::Services,
    kernels: &Arc<ViewKernels>,
    wanted: &Demand,
) -> Vec<[f32; 4]> {
    // Bypass the coalescer and its retained products, not the production preview graph.
    let context = evaluation::Context::new(
        &services.device,
        evaluation::CachePolicy { generated_bytes: 0 },
    );
    let renderer = PreviewRenderer::new(context, services.queue.clone(), services.looks.clone());
    let targets = services.display.targets().unwrap();
    let work = pollster::block_on(ViewWork::new(
        &renderer,
        kernels.clone(),
        &wanted.pixels.source,
        &wanted.capture,
        wanted.frame,
        targets.get(wanted.target),
        None,
    ))
    .unwrap();
    let fill = work.fill();
    let images = pollster::block_on(fill.produce(&services.queue, || false))
        .unwrap()
        .unwrap();
    let rendered = images.detail.display().unwrap();
    crate::preview_readback::frame_pixels(&services.device, &services.queue, &rendered)
}

fn assert_matching_pixels(actual: &[[f32; 4]], reference: &[[f32; 4]]) {
    assert_eq!(actual.len(), reference.len());
    if let Some((index, (actual, expected))) = actual
        .iter()
        .zip(reference)
        .enumerate()
        .find(|(_, (actual, expected))| actual != expected)
    {
        panic!(
            "capture disagrees with fresh rendering at sample {index}: {actual:?} vs {expected:?}"
        );
    }
}

#[test]
fn superseding_controls_retire_a_waiting_graph_before_image_production() {
    let (editor, first) = fixture();
    let mut latest = first.clone();
    latest.capture = inspection(1.);
    let (entered, observed) = futures_channel::oneshot::channel();
    let (release, wait) = futures_channel::oneshot::channel();
    drop(first.rendering(|| async move {
        entered.send(()).unwrap();
        wait.await.unwrap();
        Err(Error::Gpu("retired graph".into()))
    }));

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(first, cx));
        let started = app
            .access()
            .spawn(move |_| async move { observed.await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| started.is_finished());
        app.enter(|editor, cx| editor.request_working(latest.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        assert!(
            release.send(()).is_err(),
            "the old wait must have been dropped"
        );
        app.update(|editor| {
            assert!(editor.document.visit.working_view.error.is_none());
            assert_coherent(editor, &latest);
        });
    });
}

#[test]
fn suspended_support_refresh_resumes_without_another_paint_and_keeps_previous_pixels_on_failure() {
    let (editor, first) = fixture();
    let mut changed = first.clone();
    changed.capture = inspection(1.);
    let (entered, mut observed) = futures_channel::oneshot::channel();
    let (release, wait) = futures_channel::oneshot::channel();
    let error = Error::Gpu("graph input unavailable".into());
    let failure = error.clone();
    drop(changed.rendering(|| async move {
        entered.send(()).unwrap();
        wait.await.unwrap();
        Err(failure)
    }));

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(first.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        let before = app.update(|editor| assert_coherent(editor, &first));
        app.enter(|editor, cx| editor.request_working(changed, cx));
        assert_eq!(
            observed.try_recv().unwrap(),
            Some(()),
            "refresh polls in the requesting paint"
        );
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(15), |e| {
            let working = &e.document.visit.working_view;
            working.task.is_none() && working.error.as_ref() == Some(&error)
        });
        app.read(|editor| {
            let working = &editor.document.visit.working_view;
            assert!(Arc::ptr_eq(working.regional().unwrap(), &before));
            assert!(working.preview_preparation().is_none());
        });
    });
}

#[test]
fn resident_inputs_preserve_coherent_gamma_and_wb_snapshots() {
    let (editor, base) = fixture();
    let services = editor.source_services.as_ref().unwrap().clone();
    services.evaluation.set_retention_limit(8 << 20);
    let kernels = pollster::block_on(ViewKernels::new(&services.device)).unwrap();
    with_application(editor, |app| {
        let mut previous = Vec::new();
        for (gamma, wb) in [(0., 0.), (0.02, 0.15), (-0.01, -0.07), (-0.03, -0.2)] {
            let wanted = capture(&base, gamma, wb);
            app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
            app.run_until(Duration::from_secs(15), |e| {
                e.document.visit.working_view.support_ready()
            });
            let rendered = app.update(|editor| assert_coherent(editor, &wanted));
            let pixels =
                crate::preview_readback::frame_pixels(&services.device, &services.queue, &rendered);
            assert!(pixels.iter().flatten().all(|v| v.is_finite()));
            let reference = fresh_pixels(&services, &kernels, &wanted);
            assert_matching_pixels(&pixels, &reference);
            if !previous.is_empty() {
                assert_ne!(
                    pixels, previous,
                    "a new gamma and WB capture must change the result"
                );
            }
            previous = pixels;
            complete_frame(
                &app.read(|e| {
                    e.document
                        .visit
                        .working_view
                        .frame
                        .as_ref()
                        .unwrap()
                        .clone()
                }),
                &services,
            );
        }
    });
}

#[test]
fn running_capture_coalesces_superseded_controls_and_finishes_with_the_latest_coherent_snapshot() {
    let (editor, base) = fixture();
    let (first_gamma, first_warmth) = (0.02, 0.15);
    let (last_gamma, last_warmth) = (-0.03, -0.2);
    let first = capture(&base, first_gamma, first_warmth);
    let last = capture(&base, last_gamma, last_warmth);
    assert!(first.same_source(&last));
    assert!(!first.same_calculation(&last));
    let services = editor.source_services.as_ref().unwrap().clone();
    let (entered, release) = park_production(&editor);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(first.clone(), cx));
        let observed = app
            .access()
            .spawn(move |_| async move { entered.await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| observed.is_finished());
        for index in 0..24 {
            let wanted = capture(
                &base,
                -0.01 - f64::from(index) * 0.0005,
                -0.05 - f64::from(index) * 0.001,
            );
            app.enter(|editor, cx| editor.request_working(wanted, cx));
            app.pump();
        }
        app.enter(|editor, cx| editor.request_working(last.clone(), cx));
        app.pump();
        app.read(|editor| {
            let working = &editor.document.visit.working_view;
            assert!(working.task.is_some() && working.frame.is_none());
            assert!(
                working.mailbox.0.lock().unwrap().completed.is_none(),
                "superseding controls must not publish through a concurrent calculation"
            );
        });
        release.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            app.pump();
            app.update(|editor| {
                if let Some(frame) = &editor.document.visit.working_view.frame {
                    let active = frame.request.clone();
                    assert!(
                        active.same_calculation(&first) || active.same_calculation(&last),
                        "superseded controls cannot become completed captures"
                    );
                    assert_coherent(editor, &active);
                }
            });
            if app.read(|e| e.document.visit.working_view.support_ready()) {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let rendered = app.update(|editor| assert_coherent(editor, &last));
        let pixels =
            crate::preview_readback::frame_pixels(&services.device, &services.queue, &rendered);
        let kernels = pollster::block_on(ViewKernels::new(&services.device)).unwrap();
        let reference = fresh_pixels(&services, &kernels, &last);
        assert_matching_pixels(&pixels, &reference);
        assert!(pixels.iter().flatten().all(|value| value.is_finite()));
        assert!(
            pixels
                .iter()
                .any(|pixel| pixel[..3].iter().any(|&v| v > 0.))
        );

        for (gamma, warmth, stale) in [
            (first_gamma, first_warmth, "both controls"),
            (first_gamma, last_warmth, "gamma only"),
            (last_gamma, first_warmth, "WB only"),
        ] {
            let stale_pixels = fresh_pixels(&services, &kernels, &capture(&base, gamma, warmth));
            assert_eq!(stale_pixels.len(), reference.len());
            let differs = reference.iter().zip(&stale_pixels).any(|(latest, old)| {
                (0..3).any(|channel| (latest[channel] - old[channel]).abs() > 0.001)
            });
            assert!(differs, "fixture must distinguish stale {stale}");
        }
    });
}
