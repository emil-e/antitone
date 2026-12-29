use super::*;

mod layout;

fn capture(base: &Demand, gamma_delta: f64, warmth: f64) -> Demand {
    let calibration = Calibration {
        dmin: DVec3::splat(0.8),
    };
    let mut settings = crate::processing::NegativeInput::from(calibration);
    settings.characteristic.gamma += gamma_delta;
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
    let working = &mut editor.document.view().preview_mut().working;

    let frame = working.prepared().unwrap();
    assert!(frame.satisfies(wanted));
    for image in frame.images() {
        assert_display_capture(image, wanted);
    }
    let rendered = working.present(wanted.frame).unwrap().unwrap();
    assert!(Arc::ptr_eq(working.regional().unwrap(), &rendered));
    rendered
}

fn fresh_pixels(preview: &PreviewRenderer, wanted: &Demand) -> Vec<[f32; 4]> {
    // Bypass the coalescer and its retained products, not the production preview graph.
    let context = crate::evaluation::Context::new(
        preview.evaluation().device(),
        crate::evaluation::CachePolicy { generated_bytes: 0 },
    );
    let renderer = PreviewRenderer::new(
        context,
        preview.queue().clone(),
        Arc::new(crate::photographic::stages::look::Looks::new(
            preview.evaluation().device(),
        )),
    );
    let work = pollster::block_on(renderer.working_view(
        &wanted.pixels,
        &wanted.capture,
        wanted.frame,
        wanted.target,
        wanted.fit_output,
    ))
    .unwrap();
    let images = pollster::block_on(work).unwrap();
    let rendered = images.detail;
    crate::preview_readback::frame_pixels(preview.evaluation().device(), preview.queue(), &rendered)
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
    let (editor, mut first) = fixture();
    let mut latest = first.clone();
    latest.capture = inspection(1.);
    let (entered, observed) = futures_channel::oneshot::channel();
    let (release, wait) = futures_channel::oneshot::channel();
    first.graph_gate = Some(
        async move {
            entered.send(()).unwrap();
            wait.await.unwrap();
            Err(Error::Gpu("retired graph".into()))
        }
        .boxed()
        .shared(),
    );

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(first, cx));
        let started = app
            .access()
            .spawn(move |_| async move { observed.await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| started.is_finished());
        app.enter(|editor, cx| editor.request_working(latest.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        assert!(
            release.send(()).is_err(),
            "the old wait must have been dropped"
        );
        app.update(|editor| {
            assert!(editor.document.view().preview().working.error().is_none());
            assert_coherent(editor, &latest);
        });
    });
}

#[test]
fn the_first_coherent_pair_can_paint_while_the_latest_grade_is_waiting_for_inputs() {
    let (editor, first) = fixture();
    let mut latest = first.clone();
    latest.capture = inspection(1.);
    let (entered, release) = park_production(&editor);
    let (blocked, waiting) = futures_channel::oneshot::channel();
    let (fail, result) = futures_channel::oneshot::channel();
    latest.graph_gate = Some(
        async move {
            blocked.send(()).unwrap();
            Err(result.await.unwrap())
        }
        .boxed()
        .shared(),
    );
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(first.clone(), cx));
        let started = app
            .access()
            .spawn(move |_| async move { entered.await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| started.is_finished());
        let repaint = latest.clone();
        app.enter(|editor, cx| editor.request_working(latest, cx));
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(15), |e| {
            let working = &e.document.view().preview().working;
            working.mailbox.0.lock().unwrap().progress.is_some()
        });
        app.enter(|editor, cx| {
            editor.request_working(repaint.clone(), cx);
            assert_coherent(editor, &first);
        });
        app.read(finish_current);
        let pending = app
            .access()
            .spawn(move |_| async move { waiting.await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| pending.is_finished());
        app.enter(|editor, cx| {
            editor.request_working(repaint, cx);
            {
                let work = &editor.document.view().preview().working;
                assert!(work.preparing() && !work.support_ready());
            }
            assert_coherent(editor, &first);
        });
        fail.send(Error::Gpu("latest grade failed".into())).unwrap();
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.error().is_some()
        });
        app.read(|e| {
            assert_display_capture(
                e.document.view().preview().working.regional().unwrap(),
                &first,
            )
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
    changed.graph_gate = Some(
        async move {
            entered.send(()).unwrap();
            wait.await.unwrap();
            Err(failure)
        }
        .boxed()
        .shared(),
    );

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(first.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        app.read(finish_current);
        let before = app.update(|editor| assert_coherent(editor, &first));
        app.enter(|editor, cx| editor.request_working(changed, cx));
        assert_eq!(
            observed.try_recv().unwrap(),
            Some(()),
            "refresh polls in the requesting paint"
        );
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(15), |e| {
            let working = &e.document.view().preview().working;
            !working.preparing() && working.error() == Some(&error)
        });
        app.read(|editor| {
            let working = &editor.document.view().preview().working;
            assert!(Arc::ptr_eq(working.regional().unwrap(), &before));
            assert!(!working.needs_preparation());
        });
    });
}

#[test]
fn rapid_resident_edits_submit_only_after_the_previous_pair_completes() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    // With a private device no other test can advance the completion callbacks.
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    let editor = Editor::new(&device, &queue);
    editor
        .display
        .renderer
        .as_ref()
        .unwrap()
        .evaluation()
        .set_retention_limit(8 << 20);
    let mut edit = partial_view();
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(edit.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        app.read(finish_current);

        let submitted = Arc::new(AtomicUsize::new(0));
        let count = submitted.clone();
        let _watch = queue.observe_submissions(move || {
            count.fetch_add(1, Ordering::Relaxed);
        });
        edit.capture = inspection(1.);
        app.enter(|editor, cx| editor.request_working(edit.clone(), cx));
        let shown = app.update(|editor| assert_coherent(editor, &edit));
        app.read(|e| {
            let view = &e.document.view().preview().working;
            assert!(view.underlay().unwrap().in_flight());
        });

        let one_edit = submitted.swap(0, Ordering::Relaxed);
        assert!(one_edit > 0);
        for index in 1..=16 {
            edit.capture = inspection(1. + f64::from(index) / 32.);
            app.enter(|editor, cx| editor.request_working(edit.clone(), cx));
            app.pump();
            assert_eq!(submitted.load(Ordering::Relaxed), 0);
            app.read(|editor| {
                let view = &editor.document.view().preview().working;
                assert!(view.preparing() && !view.support_ready());
                assert!(Arc::ptr_eq(view.regional().unwrap(), &shown));
                assert!(view.underlay().unwrap().matches_photograph(shown.capture()));
            });
        }

        app.read(finish_current);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        assert_eq!(submitted.load(Ordering::Relaxed), one_edit);
        let latest = app.update(|editor| assert_coherent(editor, &edit));

        let mut temporary = edit.clone();
        temporary.capture = inspection(2.);
        app.enter(|editor, cx| editor.request_working(temporary, cx));
        app.pump();
        app.enter(|editor, cx| editor.request_working(edit, cx));
        app.read(finish_current);
        app.pump();
        app.read(|editor| {
            let view = &editor.document.view().preview().working;
            assert!(view.support_ready() && !view.preparing());
            assert!(Arc::ptr_eq(view.regional().unwrap(), &latest));
        });
        assert_eq!(submitted.load(Ordering::Relaxed), one_edit);
    });
}

#[test]
fn resident_inputs_preserve_coherent_gamma_and_wb_snapshots() {
    let (editor, base) = fixture();
    let preview = editor.display.renderer.clone().unwrap();
    preview.evaluation().set_retention_limit(8 << 20);
    with_application(editor, |app| {
        let mut previous = Vec::new();
        for (gamma, wb) in [(0., 0.), (0.02, 0.15), (-0.01, -0.07), (-0.03, -0.2)] {
            let wanted = capture(&base, gamma, wb);
            app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
            app.run_until(Duration::from_secs(15), |e| {
                e.document.view().preview().working.support_ready()
            });
            let rendered = app.update(|editor| assert_coherent(editor, &wanted));
            let pixels = crate::preview_readback::frame_pixels(
                preview.evaluation().device(),
                preview.queue(),
                &rendered,
            );
            assert!(pixels.iter().flatten().all(|v| v.is_finite()));
            let reference = fresh_pixels(&preview, &wanted);
            assert_matching_pixels(&pixels, &reference);
            if !previous.is_empty() {
                assert_ne!(
                    pixels, previous,
                    "a new gamma and WB capture must change the result"
                );
            }
            previous = pixels;
            app.read(finish_current);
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
    let preview = editor.display.renderer.clone().unwrap();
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
            let working = &editor.document.view().preview().working;
            assert!(working.preparing() && working.prepared().is_none());
            assert!(
                working.mailbox.0.lock().unwrap().progress.is_none(),
                "superseding controls must not publish through a concurrent calculation"
            );
        });
        release.send(()).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            app.pump();
            preview
                .evaluation()
                .device()
                .poll(wgpu::PollType::Poll)
                .unwrap();
            app.update(|editor| {
                let active = editor
                    .document
                    .view()
                    .preview()
                    .working
                    .prepared()
                    .map(|frame| frame.request.clone());
                if let Some(active) = active {
                    assert!(
                        active.same_calculation(&first) || active.same_calculation(&last),
                        "superseded controls cannot become completed captures"
                    );
                    assert_coherent(editor, &active);
                }
            });
            if app.read(|e| e.document.view().preview().working.support_ready()) {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            std::thread::yield_now();
        }
        let rendered = app.update(|editor| assert_coherent(editor, &last));
        let pixels = crate::preview_readback::frame_pixels(
            preview.evaluation().device(),
            preview.queue(),
            &rendered,
        );
        let reference = fresh_pixels(&preview, &last);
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
            let stale_pixels = fresh_pixels(&preview, &capture(&base, gamma, warmth));
            assert_eq!(stale_pixels.len(), reference.len());
            let differs = reference.iter().zip(&stale_pixels).any(|(latest, old)| {
                (0..3).any(|channel| (latest[channel] - old[channel]).abs() > 0.001)
            });
            assert!(differs, "fixture must distinguish stale {stale}");
        }
    });
}
