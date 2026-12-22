use super::*;
use crate::application::test_support::{TestApplication, with_application};

fn filmstrip_frame(
    app: &TestApplication<'_, Editor>,
    context: &egui::Context,
    budgets: memory::CacheBudgets,
) -> egui::FullOutput {
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 600.),
            )),
            ..Default::default()
        },
        |ui| {
            app.enter(|editor, cx| {
                editor.filmstrip_with_budgets(ui, budgets, cx);
            });
        },
    );
    // These component frames inspect callbacks without submitting egui texture updates.
    output.textures_delta.clear();
    output
}

#[test]
fn failed_map_preserves_source_thumbnail_paint_but_still_fails_precision_acquisition() {
    let mut editor = crate::editor::tests::authored_fixture(&["roll-0.dng"]);
    editor.set_dmin(None);
    let id = editor.document.accepted().project.sources[0].id;
    let source = editor
        .document
        .accepted()
        .project
        .source(id)
        .unwrap()
        .clone();
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [1 << 24, 0, 1, 1],
            [2, 2],
            vec![glam::DVec3::ONE; 4],
        )
        .unwrap(),
    );
    *editor
        .document
        .fixture()
        .project
        .input
        .flat_field_mut()
        .unwrap() = Some(crate::flat_field::FlatFieldSettings::new(
        "reference.dng",
        map,
    ));
    let correction = editor.correction();
    let failure = pollster::block_on(correction.clone().acquire())
        .err()
        .unwrap();
    assert!(failure.contains("coordinate"), "{failure}");
    editor.document.thumbnails = editor.thumbnails_without_disk();
    let budgets = memory::CacheBudgets::new(
        cache_limits::CacheLimits {
            cpu_bytes: 8 << 20,
            gpu_bytes: 8 << 20,
        },
        memory::Pressure::Normal,
    );
    editor.memory_pressure = budgets.pressure;
    editor.set_cache_limits(cache_limits::CacheLimits {
        cpu_bytes: budgets.sources as u64,
        gpu_bytes: budgets.images as u64,
    });
    let path = editor.document.accepted().source_path(id).unwrap();
    let key = editor.thumbnail_key(&source);
    assert!(matches!(key.version, Version::Camera));
    let job = service_job(&editor.document.thumbnails, key, path, true);
    let document = editor.document.accepted();
    complete_service_request(&mut editor.document.thumbnails, &document, job);
    let context = egui::Context::default();
    with_application(editor, |app| {
        filmstrip_frame(app, &context, budgets);
        app.read(|e| e.document.thumbnails.finish_visible_draws());
        let frame = filmstrip_frame(app, &context, budgets);
        assert!(
            frame
                .shapes
                .iter()
                .any(|shape| matches!(shape.shape, egui::Shape::Callback(_))),
            "failed correction must leave an actual source-inspection paint available"
        );
        let captured = app.read(|editor| {
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .flat_field()
                    .is_some()
            );
            assert_eq!(editor.correction().error(), Some(failure.as_str()));
            editor.capture_source_context().unwrap()
        });
        assert_eq!(
            pollster::block_on(captured).err().unwrap(),
            failure,
            "precision acquisition retains the accepted map rather than the inspection fallback"
        );
    });
}

#[test]
fn camera_thumbnail_paint_requests_its_map_without_waiting_or_using_an_absent_correction() {
    let mut editor = crate::editor::tests::authored_fixture(&["roll-0.dng"]);
    editor.set_dmin(None);
    let id = editor.document.accepted().project.sources[0].id;
    let source = editor
        .document
        .accepted()
        .project
        .source(id)
        .unwrap()
        .clone();
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            editor.document.accepted().fixture_area(source.id),
            [2, 2],
            vec![glam::DVec3::splat(1.2); 4],
        )
        .unwrap(),
    );
    *editor
        .document
        .fixture()
        .project
        .input
        .flat_field_mut()
        .unwrap() = Some(crate::flat_field::FlatFieldSettings::new(
        "reference.dng",
        map,
    ));
    editor.document.thumbnails = editor.thumbnails_without_disk();
    let budgets = memory::CacheBudgets::new(
        cache_limits::CacheLimits {
            cpu_bytes: 8 << 20,
            gpu_bytes: 8 << 20,
        },
        memory::Pressure::Normal,
    );
    editor.memory_pressure = budgets.pressure;
    editor.set_cache_limits(cache_limits::CacheLimits {
        cpu_bytes: budgets.sources as u64,
        gpu_bytes: budgets.images as u64,
    });
    let correction = editor.correction();
    assert!(correction.pending());
    let path = editor.document.accepted().source_path(id).unwrap();
    let key = editor.thumbnail_key(&source);
    assert!(matches!(key.version, Version::Camera));
    let job = service_job(&editor.document.thumbnails, key.clone(), path, true);
    let document = editor.document.accepted();
    complete_service_request(&mut editor.document.thumbnails, &document, job);
    assert!(
        editor
            .document
            .thumbnails
            .processed
            .cache
            .get(&key)
            .unwrap()
            .as_ref()
            .unwrap()
            .positive()
            .is_none()
    );
    let context = egui::Context::default();
    with_application(editor, |app| {
        let pending = filmstrip_frame(app, &context, budgets);
        assert!(
            !pending
                .shapes
                .iter()
                .any(|shape| matches!(shape.shape, egui::Shape::Callback(_))),
            "camera pixels must not be interpreted without the requested map"
        );
        assert!(
            correction.pending(),
            "painting must not run preparation synchronously"
        );
        app.run_until(Duration::from_secs(30), |_| !correction.pending());
        filmstrip_frame(app, &context, budgets);
        app.read(|e| e.document.thumbnails.finish_visible_draws());
        let ready = filmstrip_frame(app, &context, budgets);
        assert!(
            ready
                .shapes
                .iter()
                .any(|shape| matches!(shape.shape, egui::Shape::Callback(_))),
            "the prepared map permits a real photographic paint callback"
        );
    });
}

#[test]
fn retiring_one_positive_thumbnail_keeps_the_captured_map_for_the_other() {
    let mut editor = crate::editor::tests::authored_fixture(&["roll-0.dng"]);
    editor.set_dmin(Some(glam::DVec3::splat(0.8)));
    let id = editor.document.accepted().project.sources[0].id;
    let source = editor
        .document
        .accepted()
        .project
        .source(id)
        .unwrap()
        .clone();
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            editor.document.accepted().fixture_area(source.id),
            [2, 2],
            vec![glam::DVec3::new(1.1, 0.9, 1.05); 4],
        )
        .unwrap(),
    );
    *editor
        .document
        .fixture()
        .project
        .input
        .flat_field_mut()
        .unwrap() = Some(crate::flat_field::FlatFieldSettings::new(
        "reference.dng",
        map.clone(),
    ));
    let thumbnails = editor.thumbnails_without_disk();
    let correction = editor.correction();
    assert!(correction.pending());
    let path = editor.document.accepted().source_path(id).unwrap();
    let key = editor.thumbnail_key(&source);
    assert_eq!(key.field(), Some(&map));
    assert!(matches!(key.version, Version::Graded(_)));
    let worker = thumbnails.processed.services.clone().unwrap();
    let sources = thumbnails.acquisition.clone();
    let cancelled = crate::cancellation::Cancellation::default();
    let corrected = with_application(Vec::<Result<Outcome, Stopped>>::new(), |app| {
        let pause = crate::background::testing::pause();
        let mut tasks = Vec::new();
        for stop in [
            cancelled.clone(),
            crate::cancellation::Cancellation::default(),
        ] {
            let mut job = service_job(&thumbnails, key.clone(), path.clone(), true);
            job.cancelled = stop;
            let worker = worker.clone();
            let sources = sources.clone();
            tasks.push(
                app.access()
                    .spawn(move |cx| async move {
                        let outcome = worker.process(job, sources).await;
                        cx.update(move |results| results.push(outcome));
                    })
                    .unwrap(),
            );
        }
        app.pump();
        app.read(|results| assert!(results.is_empty()));
        *editor
            .document
            .fixture()
            .project
            .input
            .flat_field_mut()
            .unwrap() = None;
        assert!(editor.correction().map().is_none());
        cancelled.cancel();
        assert!(correction.pending());
        drop(pause);
        app.run_until(Duration::from_secs(30), |results| results.len() == 2);
        let corrected = app.update(|results| {
            let mut outcomes = results
                .drain(..)
                .map(|result| result.unwrap())
                .collect::<Vec<_>>();
            let retired = outcomes.iter().position(|outcome| !outcome.proper).unwrap();
            assert!(outcomes.swap_remove(retired).image.unwrap().is_none());
            let outcome = outcomes.pop().unwrap();
            assert_eq!(outcome.key.field(), Some(&map));
            let product = outcome.image.unwrap().unwrap();
            assert!(product.positive().is_some());
            product
        });
        drop(tasks);
        corrected
    });
    let job = service_job(&thumbnails, editor.thumbnail_key(&source), path, true);
    let uncorrected = run_service_request(&thumbnails, job)
        .unwrap()
        .image
        .unwrap()
        .unwrap();
    let renderer = editor.display.renderer.as_ref().unwrap();
    super::super::recipe_tests::assert_changed_pixels(
        renderer.evaluation().device(),
        renderer.queue(),
        &corrected,
        &uncorrected,
    );
}
