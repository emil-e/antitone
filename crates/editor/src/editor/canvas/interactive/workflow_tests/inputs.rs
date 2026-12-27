use super::*;
use crate::editor::canvas::tests::{pending_correction, set_fixture_correction};

fn show(editor: &mut Editor, wanted: &Demand) -> Arc<DisplayFrame> {
    let photo_view = editor.document.view();
    let working = &mut photo_view.preview_mut().working;
    assert!(working.prepared().unwrap().satisfies(wanted));
    working.render(&egui::Context::default()).unwrap();
    let view = working.regional().unwrap();
    assert_display_capture(view, wanted);
    view.clone()
}

fn pixels(preview: &PreviewRenderer, view: &Arc<DisplayFrame>) -> Vec<[f32; 4]> {
    crate::preview_readback::frame_pixels(preview.evaluation().device(), preview.queue(), view)
}

fn changed_pixels(a: &[[f32; 4]], b: &[[f32; 4]]) -> bool {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .any(|(x, y)| (0..3).any(|c| (x[c] - y[c]).abs() > 0.001))
}

#[test]
fn an_uncorrected_view_never_starts_the_documents_pending_correction() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    let pixels = editor.source_context().unwrap().source;
    let correction = pending_correction(&mut editor, &pixels);
    let composition =
        Composition::new(pixels.area(), Default::default(), Default::default()).unwrap();
    let mut frame = FrameRaster::full(composition).unwrap();
    frame.output = [64, 48];
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            let demand = Demand::new(
                pixels,
                frame,
                frame.output,
                inspection(0.),
                editor.display.target(editor.document.target()),
            );
            editor
                .document
                .view()
                .preview_mut()
                .working
                .show(Some(demand), &egui::Context::default(), &cx.executor())
                .unwrap();
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        assert!(correction.pending(), "the capture requests no correction");
    });
}

#[test]
fn working_request_awaits_its_captured_correction_without_an_inspector_observer() {
    let (mut editor, clean) = fixture();
    let mut wanted = clean.clone();
    let correction = pending_correction(&mut editor, &wanted.pixels);
    wanted.capture = wanted
        .capture
        .with_inspection_correction(correction.map().cloned());
    let preview = editor.display.renderer.clone().unwrap();
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
        app.update(|editor| set_fixture_correction(editor, None));
        assert!(correction.pending());
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        let prepared = correction
            .prepared()
            .expect("working request drives its own correction");
        let corrected = app.update(|editor| {
            {
                let photo_view = editor.document.view();
                let working = &photo_view.preview().working;
                let bound = working
                    .prepared()
                    .unwrap()
                    .request
                    .capture
                    .correction_map()
                    .unwrap();
                assert!(Arc::ptr_eq(bound, prepared.field()));
            }
            show(editor, &wanted)
        });
        let corrected_pixels = pixels(&preview, &corrected);

        app.enter(|editor, cx| editor.request_working(clean.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        let uncorrected = app.update(|editor| show(editor, &clean));
        assert!(
            changed_pixels(&corrected_pixels, &pixels(&preview, &uncorrected)),
            "clearing the project map cannot change the prior request's captured gains"
        );
    });
}

#[test]
fn replacing_a_working_request_does_not_dispatch_its_unpolled_correction() {
    let (mut editor, clean) = fixture();
    let mut old = clean.clone();
    let correction = pending_correction(&mut editor, &old.pixels);
    old.capture = old
        .capture
        .with_inspection_correction(correction.map().cloned());
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(old, cx));
        app.enter(|editor, cx| {
            set_fixture_correction(editor, None);
            editor.request_working(clean.clone(), cx);
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        let completed = app.read(|editor| {
            let photo_view = editor.document.view();
            let working = &photo_view.preview().working;
            assert!(working.error().is_none());
            let frame = working.prepared().unwrap();
            assert!(frame.satisfies(&clean));
            assert!(frame.request.capture.correction_map().is_none());
            frame.clone()
        });
        assert!(
            correction.pending(),
            "replacement must not need the retired preparation"
        );
        let retired = app
            .access()
            .spawn(move |_| async move { correction.acquire().await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| retired.is_finished());
        app.pump();
        app.read(|editor| {
            let photo_view = editor.document.view();
            let working = &photo_view.preview().working;
            assert!(working.error().is_none());
            assert!(Arc::ptr_eq(working.prepared().unwrap(), &completed));
        });
    });
}

#[test]
fn gamma_edits_refresh_pixels_and_zero_retention_preserves_completed_frames() {
    let (editor, base) = fixture();
    let calibration = Calibration {
        dmin: DVec3::splat(0.75),
    };
    let wanted = |gamma| {
        let recipe = recipe(
            &base.pixels,
            base.frame.composition,
            crate::processing::NegativeInput {
                characteristic: crate::processing::Characteristic {
                    gamma,
                    ..Default::default()
                },
                ..calibration.into()
            },
            Default::default(),
        );
        demand(
            base.frame,
            base.pixels.clone(),
            PhotographRequest::Recipe(Arc::new(recipe)),
        )
    };
    let preview = editor.display.renderer.clone().unwrap();
    let limit = 8 << 20;
    preview.evaluation().set_retention_limit(limit);
    with_application(editor, |app| {
        let mut previous = None;
        let mut held = None;
        for (gamma, budget) in [(0.6, limit), (0.76, limit), (0.92, 0), (1.08, limit)] {
            preview.evaluation().set_retention_limit(budget);
            if budget == 0 {
                app.read(|editor| {
                    assert!(editor.document.view().preview().working.support_ready())
                });
                let (view, saved) = held.as_ref().unwrap();
                assert_eq!(
                    &pixels(&preview, view),
                    saved,
                    "eviction cannot invalidate a held paint"
                );
            }
            let wanted = wanted(gamma);
            app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
            app.run_until(Duration::from_secs(15), |e| {
                e.document.view().preview().working.support_ready()
            });
            let view = app.update(|editor| show(editor, &wanted));
            let samples = pixels(&preview, &view);
            if let Some(prior) = previous.as_deref() {
                assert!(changed_pixels(prior, &samples));
            }
            let retained = preview.evaluation().retained_bytes();
            assert!(retained <= budget);
            if budget != 0 {
                assert!(retained > 0);
            }
            previous = Some(samples.clone());
            held = Some((view, samples));
        }
    });
}

#[test]
fn inspection_and_positive_views_keep_distinct_results_for_one_native_source() {
    let (editor, inspection) = fixture();
    let bright = recipe(
        &inspection.pixels,
        inspection.frame.composition,
        InputSettings::Digital {},
        FilmBaseline {
            exposure: 1.5,
            ..Default::default()
        },
    );
    let positive = demand(
        inspection.frame,
        inspection.pixels.clone(),
        PhotographRequest::Recipe(Arc::new(bright)),
    );
    let preview = editor.display.renderer.clone().unwrap();
    preview.evaluation().set_retention_limit(8 << 20);
    with_application(editor, |app| {
        let mut captured = Vec::new();
        for wanted in [&inspection, &positive, &inspection] {
            app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
            app.run_until(Duration::from_secs(15), |e| {
                e.document.view().preview().working.support_ready()
            });
            let view = app.update(|editor| show(editor, wanted));
            assert_eq!(view.is_inspection(), wanted.capture.is_inspection());
            assert_eq!(view.frame(), inspection.frame);
            captured.push(pixels(&preview, &view));
        }
        assert!(changed_pixels(&captured[0], &captured[1]));
        assert_eq!(captured[0], captured[2]);
    });
}

#[test]
fn retained_calculations_outlive_the_visit_but_not_the_cache_budget() {
    let (editor, wanted) = fixture();
    let preview = editor.display.renderer.clone().unwrap();
    preview.evaluation().set_retention_limit(8 << 20);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().working.support_ready()
        });
        let view = app.update(|editor| show(editor, &wanted));
        let expected = pixels(&preview, &view);
        assert!(preview.evaluation().retained_bytes() > 0);
        app.update(|editor| editor.replace_photo_scope(editor.document.selected_id()));
        app.read(|editor| assert!(editor.document.view().preview().working.source().is_none()));
        assert!(
            preview.evaluation().retained_bytes() > 0,
            "the cache does not belong to a visit"
        );
        preview.evaluation().set_retention_limit(0);
        assert_eq!(preview.evaluation().retained_bytes(), 0);
        assert_eq!(
            pixels(&preview, &view),
            expected,
            "the independent paint remains usable"
        );
    });
}
