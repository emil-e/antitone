use super::{
    tests::{demand, inspection, recipe},
    *,
};
use crate::{
    application::test_support::with_application,
    geometry::{Composition, FramePoint, TextureMapping},
    processing::InputSettings,
    rendering::preview::Presentation,
};

mod coalescing;
mod inputs;

fn fixture() -> (Editor, Demand) {
    let editor = crate::editor::tests::authored_fixture(&[]);
    let scan = DevelopedSource::open(
        &std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw/patches.dng"),
        Some([1.; 4]),
    )
    .unwrap();
    let composition =
        Composition::new(scan.area(), Default::default(), Default::default()).unwrap();
    let frame = FrameRaster::new(
        composition,
        FramePoint([0., 0.]),
        FramePoint(composition.size().map(|n| f64::from(n) / 2.)),
        [64, 48],
    )
    .unwrap();
    let pixels = scan;
    (editor, demand(frame, pixels, inspection(0.)))
}

fn park_production(
    editor: &Editor,
) -> (
    futures_channel::oneshot::Receiver<()>,
    futures_channel::oneshot::Sender<()>,
) {
    let (signal, entered) = futures_channel::oneshot::channel();
    let (release, gate) = futures_channel::oneshot::channel();
    let mailbox = &editor.document.visit.working_view.mailbox;
    assert!(
        mailbox
            .0
            .lock()
            .unwrap()
            .production_gate
            .replace((signal, gate))
            .is_none()
    );
    (entered, release)
}

fn complete_frame(frame: &Frame, preview: &PreviewRenderer) {
    let presentation =
        pollster::block_on(Presentation::new(preview.evaluation().device())).unwrap();
    for image in frame.images() {
        let rendered = image.display().unwrap();
        let draw = rendered
            .bind(&presentation, TextureMapping::IDENTITY)
            .unwrap();
        draw.prepare(preview.evaluation().device(), preview.queue(), &|| {});
    }
    preview
        .evaluation()
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
}

fn positive_demand(base: &Demand, halation_size: f64) -> Demand {
    let mut recipe = recipe(
        &base.pixels,
        base.frame.composition,
        InputSettings::Digital {},
        Default::default(),
    );
    recipe.halation.enabled = true;
    recipe.halation.size = halation_size;
    demand(
        base.frame,
        base.pixels.clone(),
        PhotographRequest::Recipe(Arc::new(recipe)),
    )
}

fn assert_display_capture(view: &DisplayFrame, wanted: &Demand) {
    assert!(view.matches_photograph(&wanted.capture));
    assert!(view.matches_camera(&wanted.pixels));
    assert_eq!(view.target(), wanted.target);
}

#[test]
fn parked_support_growth_rejects_stale_products_and_recovers_with_the_latest_capture() {
    let (editor, mut base) = fixture();
    base.frame.output =
        std::array::from_fn(|i| (base.frame.max.0[i] - base.frame.min.0[i]).ceil() as u32);
    let small = positive_demand(&base, 0.02);
    let queued = positive_demand(&base, 0.2);
    let latest = positive_demand(&base, 0.5);
    assert!(small.same_source(&latest) && small.capture != latest.capture);

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(small.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        let old = app.read(|e| {
            e.document
                .visit
                .working_view
                .frame
                .as_ref()
                .unwrap()
                .clone()
        });

        let hold = crate::background::testing::pause();
        app.enter(|editor, cx| editor.request_working(queued.clone(), cx));
        app.pump();
        app.enter(|editor, cx| editor.request_working(latest.clone(), cx));
        app.pump();
        app.update(|editor| {
            let working = &mut editor.document.visit.working_view;
            assert!(!working.support_ready() && working.task.is_some());
            working.render(&egui::Context::default()).unwrap();
            let held_frame = working.present(latest.frame).unwrap().unwrap();
            assert_display_capture(&held_frame, &small);
            assert!(!held_frame.matches_photograph(&latest.capture));

            working.complete_preparation(Completion {
                owner: Arc::downgrade(&working.mailbox),
                demand: Arc::new(queued.clone()),
                result: Ok(old.clone()),
            });
            assert!(
                working.error.is_none(),
                "obsolete completion cannot fail current demand"
            );

            working.complete_preparation(Completion {
                owner: Arc::downgrade(&working.mailbox),
                demand: Arc::new(latest.clone()),
                result: Ok(old.clone()),
            });
            assert!(!working.support_ready());
            assert!(
                working.error.is_some(),
                "a current ticket cannot certify the wrong pixels"
            );
            assert!(working.source().unwrap().same_product(&old.source));
        });
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        app.update(|editor| {
            let working = &mut editor.document.visit.working_view;
            assert!(working.error.is_none());
            working.render(&egui::Context::default()).unwrap();
            assert_display_capture(working.regional().unwrap(), &latest);
            assert_display_capture(working.underlay_rendered.as_ref().unwrap(), &latest);
        });
    });
}

#[test]
fn growing_support_during_batch_production_keeps_matching_coverage() {
    let (editor, base) = fixture();
    let small = positive_demand(&base, 0.02);
    let latest = positive_demand(&base, 0.5);
    let (entered, release) = park_production(&editor);
    let context = editor.renderer.as_ref().unwrap().evaluation().clone();
    context.set_retention_limit(0);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(small.clone(), cx));
        let observed = app
            .access()
            .spawn(move |_| async move { entered.await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| observed.is_finished());
        app.enter(|editor, cx| {
            let working = &editor.document.visit.working_view;
            assert!(working.task.is_some() && working.source().is_none());
            editor.request_working(latest.clone(), cx);
        });
        app.pump();
        app.update(|editor| {
            let working = &mut editor.document.visit.working_view;
            assert!(!working.support_ready());
            working.render(&egui::Context::default()).unwrap();
            assert!(working.regional().is_none() && working.underlay_rendered.is_none());
        });
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.visit.working_view.support_ready()
        });
        app.update(|editor| {
            let working = &mut editor.document.visit.working_view;
            working.render(&egui::Context::default()).unwrap();
            assert_display_capture(working.regional().unwrap(), &latest);
            assert_display_capture(working.underlay_rendered.as_ref().unwrap(), &latest);
        });
    });
    assert_eq!(context.retained_bytes(), 0);
}

#[test]
fn departed_working_owner_cannot_publish_equal_captured_pixels_or_fail_a_revisit() {
    let (editor, wanted) = fixture();
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        let (departed, frame) = app.read(|e| {
            let working = &e.document.visit.working_view;
            (
                Arc::downgrade(&working.mailbox),
                working.frame.as_ref().unwrap().clone(),
            )
        });
        app.update(|editor| {
            editor.replace_photo_scope(editor.document.visit.current_source);
            let working = &mut editor.document.visit.working_view;
            working.request(wanted.clone());
            assert!(!working.support_ready());
            working.complete_preparation(Completion {
                owner: departed.clone(),
                demand: Arc::new(wanted.clone()),
                result: Ok(frame.clone()),
            });
            assert!(
                working.source().is_none(),
                "a matching calculation must arrive through its live owner"
            );
            working.complete_preparation(Completion {
                owner: departed.clone(),
                demand: Arc::new(wanted.clone()),
                result: Err(Error::Gpu("departed failure".into())),
            });
            assert!(working.error.is_none());
        });
        app.enter(|editor, cx| editor.start_working_preview(cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        app.update(|editor| {
            let working = &mut editor.document.visit.working_view;
            let accepted = working.frame.as_ref().unwrap().clone();
            assert_eq!(accepted.source.frame(), frame.source.frame());
            assert!(accepted.request.same_calculation(&wanted));
            working.complete_preparation(Completion {
                owner: departed,
                demand: Arc::new(wanted),
                result: Err(Error::Gpu("late departed failure".into())),
            });
            assert!(working.error.is_none());
            assert!(Arc::ptr_eq(working.frame.as_ref().unwrap(), &accepted));
        });
    });
}

#[test]
fn a_pending_edit_keeps_the_previous_pair_available_for_immediate_navigation() {
    let (editor, wanted) = fixture();
    let latest = positive_demand(&wanted, 0.5);
    let wanted = positive_demand(&wanted, 0.02);
    editor
        .renderer
        .as_ref()
        .unwrap()
        .evaluation()
        .set_retention_limit(0);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.source().is_some()
        });
        let (entered, release) = app.read(park_production);
        app.enter(|editor, cx| editor.request_working(latest.clone(), cx));
        let observed = app
            .access()
            .spawn(move |_| async move { entered.await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| observed.is_finished());
        app.update(|editor| {
            let view = &mut editor.document.visit.working_view;
            view.render(&egui::Context::default()).unwrap();
            let full = FrameRaster::full(wanted.frame.composition).unwrap();
            let shown = view.present(full).unwrap().unwrap();
            assert_eq!(shown.frame().min, full.min);
            assert_eq!(shown.frame().max, full.max);
            assert_display_capture(&shown, &wanted);
            assert_display_capture(view.underlay_rendered.as_ref().unwrap(), &wanted);
            assert!(shown.is_composite());
            view.hold_navigation_candidate(true);
        });
        release.send(()).unwrap();
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.task.is_none()
        });
        app.update(|e| {
            let view = &mut e.document.visit.working_view;
            assert!(view.frame.as_ref().unwrap().satisfies(&latest));
            assert_eq!(view.underlay().unwrap().frame().output, latest.fit_output);
            view.render(&egui::Context::default()).unwrap();
            let shown = view.present(latest.frame).unwrap().unwrap();
            assert_display_capture(&shown, &latest);
            assert!(Arc::ptr_eq(
                &shown,
                view.underlay_rendered.as_ref().unwrap()
            ));
        });
    });
}

#[test]
fn physical_support_completes_without_backend_or_another_paint() {
    let (editor, wanted) = fixture();
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        app.read(|e| {
            let working = &e.document.visit.working_view;
            let source = working.source().unwrap();
            assert_eq!(source.frame(), wanted.frame);
            assert_display_capture(&source.display().unwrap(), &wanted);
            assert!(working.underlay().is_some());
            assert!(working.task.is_none());
            assert!(
                working.displayed.is_none(),
                "colour capture remains frame-bound"
            );
        });
    });
}

#[test]
fn captured_recipe_pixels_survive_live_edits_and_repeated_presentation() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    editor
        .document
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = 0.5;
    let preview = editor.renderer.clone().unwrap();
    preview.evaluation().set_retention_limit(128 << 20);
    let recipe = Arc::new(
        editor
            .view_recipe(editor.input(), editor.photo_settings())
            .unwrap(),
    );
    let mut frame = FrameRaster::full(recipe.composition).unwrap();
    frame.output = [32, 24];
    let requested = demand(
        frame,
        editor.source_context().unwrap().source,
        PhotographRequest::Recipe(recipe),
    );
    let mut changed = requested.clone();
    let mut edited = (**requested.capture.recipe().unwrap()).clone();
    edited.baseline.exposure = 1.5;
    changed.capture = PhotographRequest::Recipe(Arc::new(edited));

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(requested.clone(), cx));
        app.update(|editor| {
            editor
                .document
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 1.5
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        let shown = app.update(|editor| {
            let working = &mut editor.document.visit.working_view;
            working.render(&egui::Context::default()).unwrap();
            let ready = working.frame.as_ref().unwrap();
            assert!(ready.satisfies(&requested) && !ready.satisfies(&changed));
            let original = working.regional().unwrap();
            assert_display_capture(original, &requested);
            assert!(ready.source.matches_display(original));
            assert!(
                ready.underlay.is_none() && working.underlay_rendered.is_none(),
                "Fit must produce only one image"
            );
            original.clone()
        });
        let pixels = |view| {
            crate::preview_readback::frame_pixels(
                preview.evaluation().device(),
                preview.queue(),
                view,
            )
        };
        let original = pixels(&shown);
        assert!(original.iter().flatten().all(|v| v.is_finite()));
        assert!(
            original
                .iter()
                .any(|pixel| pixel[..3].iter().any(|&v| v > 0.))
        );

        app.enter(|editor, cx| editor.request_working(changed.clone(), cx));
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        let (shown_edit, second_binding) = app.update(|editor| {
            let working = &mut editor.document.visit.working_view;
            working.render(&egui::Context::default()).unwrap();
            let shown_edit = working.regional().unwrap();
            let second_binding = working.source().unwrap().display().unwrap();
            assert_display_capture(shown_edit, &changed);
            assert!(working.source().unwrap().matches_display(shown_edit));
            (shown_edit.clone(), second_binding)
        });
        let edited = pixels(&shown_edit);
        assert!(
            original
                .iter()
                .zip(&edited)
                .any(|(before, after)| { (0..3).any(|c| (before[c] - after[c]).abs() > 0.001) }),
            "the changed exposure must reach the rendered pixels"
        );
        assert_eq!(
            pixels(&second_binding),
            edited,
            "two presentations of one prepared product agree"
        );

        preview.evaluation().set_retention_limit(0);
        app.update(|editor| editor.document.visit.working_view.clear());
        assert_eq!(
            pixels(&shown),
            original,
            "a held paint remains drawable after retirement"
        );
        assert_eq!(pixels(&shown_edit), edited);
    });
}

#[test]
fn authored_donor_change_replaces_the_rendered_repair() {
    let fixture = crate::dng_fixture::Fixture {
        side: 128,
        signal: [900; 3],
        marker: Some((72, 72, 4160)),
        ..Default::default()
    }
    .write();
    let mut editor = crate::editor::tests::accepted_input(
        crate::editor::tests::authored_fixture(&[fixture.path().to_str().unwrap()]),
        InputSettings::Digital {},
    );
    let id = editor.document.visit.current_source.unwrap();
    editor
        .document
        .state
        .project
        .source_mut(id)
        .unwrap()
        .repairs
        .insert(
            crate::dust_repair::RepairMask::new([38, 38], [20, 20], vec![true; 400]).unwrap(),
            crate::dust_repair::RepairOrigin::Manual,
            [0, 32],
        )
        .unwrap();
    let recipe = editor
        .view_recipe(editor.input(), editor.photo_settings())
        .unwrap();
    assert_eq!(recipe.repairs.len(), 1);
    let area = recipe.composition.area();
    let local = |position| FramePoint([position - f64::from(area.x), position - f64::from(area.y)]);
    let frame = FrameRaster::new(recipe.composition, local(32.), local(64.), [32, 32]).unwrap();
    let initial = demand(
        frame,
        editor.source_context().unwrap().source,
        PhotographRequest::Recipe(Arc::new(recipe.clone())),
    );
    let mut edited = recipe;
    // Another flat donor would give the same heal. This move positions
    // the authored hot sensor sample well inside the donor support.
    edited.repairs[0].offset = [24, 24];
    let changed = demand(
        frame,
        initial.pixels.clone(),
        PhotographRequest::Recipe(Arc::new(edited)),
    );
    let preview = editor.renderer.clone().unwrap();
    with_application(editor, |app| {
        let mut frames = Vec::new();
        for wanted in [initial, changed] {
            app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
            app.run_until(Duration::from_secs(15), |e| {
                e.document.visit.working_view.support_ready()
            });
            let rendered = app.update(|editor| {
                let working = &mut editor.document.visit.working_view;
                assert!(working.frame.as_ref().unwrap().satisfies(&wanted));
                working.render(&egui::Context::default()).unwrap();
                let rendered = working.regional().unwrap();
                assert_display_capture(rendered, &wanted);
                rendered.clone()
            });
            frames.push(crate::preview_readback::frame_pixels(
                preview.evaluation().device(),
                preview.queue(),
                &rendered,
            ));
        }
        let [before, after] = frames.as_slice() else {
            unreachable!()
        };
        let max_change = (6..26)
            .flat_map(|y| (6..26).map(move |x| y * 32 + x))
            .flat_map(|index| (0..3).map(move |c| (before[index][c] - after[index][c]).abs()))
            .fold(0., f32::max);
        assert!(
            max_change > 0.001,
            "changing donors must transfer the authored feature: {max_change}"
        );
        assert_eq!(
            before[0], after[0],
            "the donor cannot change pixels outside the mask"
        );
    });
}

#[test]
fn queued_navigation_uses_latest_demand_and_resident_capture_refreshes_the_image() {
    let (editor, mut wanted) = fixture();
    let preview = editor.renderer.clone().unwrap();
    preview.evaluation().set_retention_limit(128 << 20);
    let hold = crate::background::testing::pause();
    with_application(editor, |app| {
        for _ in 0..40 {
            wanted.frame.min.0[0] += 1.;
            wanted.frame.max.0[0] += 1.;
            app.enter(|editor, cx| editor.request_working(wanted.clone(), cx));
            app.pump();
            app.read(|e| {
                let working = &e.document.visit.working_view;
                assert!(!working.support_ready() && working.task.is_some());
            });
        }
        drop(hold);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready()
        });
        let before = app.read(|e| {
            let working = &e.document.visit.working_view;
            assert_eq!(working.source().unwrap().frame(), wanted.frame);
            working.frame.as_ref().unwrap().clone()
        });
        complete_frame(&before, &preview);
        let mut edited = wanted.clone();
        edited.capture = inspection(1.2);
        assert!(before.request.capture != edited.capture);

        app.enter(|editor, cx| editor.request_working(edited.clone(), cx));
        let rendered = app.update(|editor| {
            let working = &mut editor.document.visit.working_view;
            assert!(
                working.task.is_none(),
                "a resident display edit must not acquire originals"
            );
            assert!(working.support_ready());
            working.render(&egui::Context::default()).unwrap();
            let shown = working.present(edited.frame).unwrap().unwrap();
            assert_display_capture(&shown, &edited);
            assert_display_capture(working.underlay_rendered.as_ref().unwrap(), &edited);
            shown
        });
        let pixels = |frame| {
            crate::preview_readback::frame_pixels(
                preview.evaluation().device(),
                preview.queue(),
                frame,
            )
        };
        let previous = before.source.display().unwrap();
        assert!(
            pixels(&previous)
                .iter()
                .zip(pixels(&rendered))
                .any(|(a, b)| { (0..3).any(|c| (a[c] - b[c]).abs() > 0.001) })
        );
        assert!(!rendered.in_flight());
    });
}

#[test]
fn retiring_during_batch_production_releases_the_old_source_and_only_the_revisit_presents() {
    let (editor, wanted) = fixture();
    let leased = Arc::downgrade(&wanted.pixels);
    let (_, mut latest) = fixture();
    latest.frame.min.0[0] += 1.;
    latest.frame.max.0[0] += 1.;
    let (entered, _release) = park_production(&editor);
    editor
        .renderer
        .as_ref()
        .unwrap()
        .evaluation()
        .set_retention_limit(0);

    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(wanted, cx));
        let observed = app
            .access()
            .spawn(move |_| async move { entered.await.unwrap() })
            .unwrap();
        app.run_until(Duration::from_secs(15), |_| observed.is_finished());
        assert!(leased.upgrade().is_some());
        app.enter(|editor, cx| {
            let working = &editor.document.visit.working_view;
            assert!(working.task.is_some() && working.underlay().is_none());
            editor.replace_photo_scope(editor.document.visit.current_source);
            editor.request_working(latest.clone(), cx);
        });
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.support_ready() && leased.upgrade().is_none()
        });
        app.update(|editor| {
            let working = &mut editor.document.visit.working_view;
            working.render(&egui::Context::default()).unwrap();
            let shown = working.regional().unwrap();
            assert_eq!(shown.frame(), latest.frame);
            assert_display_capture(shown, &latest);
        });
    });
}

#[test]
fn visit_retirement_drops_queued_support_and_cannot_restore_the_old_source() {
    let (editor, wanted) = fixture();
    let source = Arc::downgrade(&wanted.pixels);
    let hold = crate::background::testing::pause();
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.request_working(wanted, cx));
        app.pump();
        app.update(|e| e.replace_photo_scope(e.document.visit.current_source));
        app.pump();
        assert!(source.upgrade().is_none());
        drop(hold);
        app.pump();
        app.read(|e| {
            let working = &e.document.visit.working_view;
            assert!(working.source().is_none() && working.underlay().is_none());
            assert!(working.task.is_none());
        });
    });
}

#[test]
fn ordinary_canvas_during_save_keeps_acquisition_and_tracks_current_demand() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.document.source = true;
    let input = editor.source_context().unwrap().source;
    let scan = input.clone();
    let composition =
        Composition::new(scan.area(), Default::default(), Default::default()).unwrap();
    let size = composition.size();
    let frame = FrameRaster::new(
        composition,
        FramePoint([0., 0.]),
        FramePoint(size.map(f64::from)),
        [64, 48],
    )
    .unwrap();
    let inspection_request = demand(frame, input.clone(), inspection(0.));
    let (entered, reached) = std::sync::mpsc::sync_channel(1);
    let (release, resume) = std::sync::mpsc::sync_channel::<()>(0);
    let resume = std::sync::Mutex::new(resume);
    editor.document.state.write_observer = Some(Arc::new(move |phase| {
        if phase == crate::editor::save::WritePhase::BeforeWrite {
            entered.send(()).unwrap();
            let _ = resume.lock().unwrap().recv();
        }
    }));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved.antitone");
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.save_project(path.clone(), crate::project::Save::New, None, cx)
        });
        app.pump();
        reached.recv_timeout(Duration::from_secs(15)).unwrap();
        let working = crate::background::testing::pause();
        app.enter(|editor, cx| editor.request_working(inspection_request, cx));
        app.pump();
        app.read(|editor| {
            assert!(
                editor.document.visit.working_view.task.is_some()
                    && !editor.document.visit.working_view.support_ready()
            )
        });
        let context = egui::Context::default();
        crate::editor::tests::app_frame(app, &context, vec![]);
        let requested = app.read(|editor| {
            assert!(
                editor.document.visit.canvas.last_layout.is_some(),
                "paint the ordinary composed canvas"
            );
            assert!(
                editor
                    .document
                    .visit
                    .working_view
                    .mailbox
                    .0
                    .lock()
                    .unwrap()
                    .demand
                    .is_some(),
                "input modality must not withdraw captured physical demand"
            );
            let requested = editor.document.visit.working_view.wanted.clone().unwrap();
            assert!(requested.pixels.identity() == input.identity());
            assert!(requested.capture.is_inspection());
            requested
        });
        drop(working);
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.visit.working_view.support_ready()
        });
        app.read(|editor| {
            assert!(editor.document.write.pending() && editor.interaction_blocked());
            let source = editor.document.visit.working_view.source().unwrap();
            assert_eq!(source.frame(), requested.frame);
            assert_display_capture(&source.display().unwrap(), &requested);
            assert!(!editor.dialogs.is_open(), "{}", editor.status);
        });
        drop(release);
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.write.pending() && !editor.document.files.pending()
        });
        assert!(path.is_file());
    });
}

#[test]
fn closing_after_save_does_not_dispatch_new_working_demand() {
    let (editor, wanted) = fixture();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved.antitone");
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.save_project(
                path.clone(),
                crate::project::Save::New,
                Some(crate::editor::Transition::Close),
                cx,
            );
            editor.request_working(wanted.clone(), cx);
            assert!(editor.document.visit.working_view.task.is_some());
        });
        app.run_until(Duration::from_secs(15), |e| e.allow_close);
        app.run_until(Duration::from_secs(15), |e| {
            e.document.visit.working_view.task.is_none()
        });
        app.enter(|editor, cx| {
            assert!(!editor.document.write.pending() && !editor.interaction_blocked());
            editor.document.visit.working_view.clear();
            editor.request_working(wanted, cx);
            assert!(
                editor.document.visit.working_view.task.is_none(),
                "an approved close admits no new acquisition"
            );
        });
        assert!(path.is_file());
    });
}

#[test]
fn positive_view_requests_and_presents_rendering_while_save_is_pending() {
    let mut editor = crate::editor::tests::accepted_input(
        crate::editor::tests::authored_fixture(&["patches.dng"]),
        InputSettings::Digital {},
    );
    editor.document.source = false;
    editor.set_test_photo_settings(|photo| photo.exposure = 0.75);
    let (entered, reached) = std::sync::mpsc::sync_channel(1);
    let (release, resume) = std::sync::mpsc::sync_channel::<()>(0);
    let resume = std::sync::Mutex::new(resume);
    editor.document.state.write_observer = Some(Arc::new(move |phase| {
        if phase == crate::editor::save::WritePhase::BeforeWrite {
            entered.send(()).unwrap();
            let _ = resume.lock().unwrap().recv();
        }
    }));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("saved.antitone");
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.save_project(path.clone(), crate::project::Save::New, None, cx)
        });
        app.pump();
        reached.recv_timeout(Duration::from_secs(15)).unwrap();
        let acquisition = crate::background::testing::pause();
        let context = egui::Context::default();
        for _ in 0..2 {
            crate::editor::tests::app_frame(app, &context, vec![]);
        }
        let requested = app.read(|editor| {
            assert!(editor.document.write.pending() && editor.interaction_blocked());
            let working = &editor.document.visit.working_view;
            assert!(
                working.task.is_some(),
                "Save must not prevent a view request"
            );
            assert!(!working.support_ready());
            let requested = working.wanted.clone().unwrap();
            assert!(!requested.capture.is_inspection());
            assert_eq!(
                requested.capture.recipe().unwrap().grade.layers()[0]
                    .grade
                    .exposure,
                0.75
            );
            requested
        });
        drop(acquisition);
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.visit.working_view.support_ready()
        });
        crate::editor::tests::app_frame(app, &context, vec![]);
        app.read(|editor| {
            assert!(editor.document.write.pending() && editor.interaction_blocked());
            let working = &editor.document.visit.working_view;
            let displayed = working
                .displayed
                .as_ref()
                .expect("present the completed positive");
            let painted = editor.canvas_frame.displayed.as_ref().unwrap().view();
            assert!(Arc::ptr_eq(displayed, painted));
            assert_display_capture(painted, &requested);
            assert_eq!(painted.frame(), requested.frame);
            assert!(editor.active_canvas().preview.demand().is_none());
        });
        drop(release);
        app.run_until(Duration::from_secs(15), |editor| {
            !editor.document.write.pending()
        });
        assert!(path.is_file());
    });
}

#[test]
fn repaired_previews_preserve_constant_light_across_pans_between_repairs() {
    // Healing, filtering and grading must preserve constant light when a pan changes which repair is visible.
    let authored = crate::dng_fixture::Fixture {
        side: 768,
        ..Default::default()
    }
    .write();
    for capacity in [0, 128 << 20] {
        let mut editor =
            crate::editor::tests::authored_fixture(&[authored.path().to_str().unwrap()]);
        editor.set_dmin(Some(DVec3::splat(0.8)));
        let id = editor.document.visit.current_source.unwrap();
        for x in [90, 500] {
            editor
                .document
                .state
                .project
                .source_mut(id)
                .unwrap()
                .repairs
                .insert(
                    crate::dust_repair::RepairMask::new([x, 70], [2, 2], vec![true; 4]).unwrap(),
                    crate::dust_repair::RepairOrigin::Manual,
                    [32, 32],
                )
                .unwrap();
        }
        let recipe = Arc::new(
            editor
                .view_recipe(editor.input(), editor.photo_settings())
                .unwrap(),
        );
        assert_eq!(recipe.repairs.len(), 2);
        let mut full = FrameRaster::full(recipe.composition).unwrap();
        full.output = [384, 256];
        let pane = |x| {
            FrameRaster::new(
                recipe.composition,
                FramePoint([x, 16.5]),
                FramePoint([x + 192., 144.5]),
                [96, 64],
            )
            .unwrap()
        };
        let left = pane(20.25);
        let right = pane(420.25);
        let preview = editor.renderer.as_ref().unwrap();
        let device = preview.evaluation().device().clone();
        let queue = preview.queue().clone();
        preview.evaluation().set_retention_limit(capacity);
        let pixels = editor.source_context().unwrap().source;
        let coverage = |frame: FrameRaster, x: f64| frame.min.0[0] <= x && x < frame.max.0[0];
        assert!(coverage(left, 90.) && !coverage(left, 500.));
        assert!(coverage(right, 500.) && !coverage(right, 90.));
        let mut constant: Option<[f32; 4]> = None;
        with_application(editor, |app| {
            for frame in [full, left, right, left, full] {
                let demand = Demand {
                    rendering: OnceLock::new(),
                    target: OutputTarget::Srgb,
                    frame,
                    fit_output: frame.output,
                    pixels: pixels.clone(),
                    capture: PhotographRequest::Recipe(recipe.clone()),
                };
                app.enter(|editor, cx| editor.request_working(demand.clone(), cx));
                app.run_until(Duration::from_secs(15), |editor| {
                    let view = &editor.document.visit.working_view;
                    assert!(
                        view.error.is_none(),
                        "repaired viewport acquisition failed: {:?}",
                        view.error
                    );
                    view.support_ready()
                });
                let acquired = app.read(|editor| {
                    editor
                        .document
                        .visit
                        .working_view
                        .frame
                        .as_ref()
                        .unwrap()
                        .clone()
                });
                assert!(acquired.satisfies(&demand));
                let produced = acquired.source.display().unwrap();
                assert_display_capture(&produced, &demand);
                assert_eq!(produced.frame(), frame);
                assert_eq!(produced.size(), frame.output);
                let actual = crate::preview_readback::frame_pixels(&device, &queue, &produced);
                assert_eq!(
                    actual.len(),
                    frame.output[0] as usize * frame.output[1] as usize
                );
                if let Some(expected) = constant {
                    // Full-source edge demosaicing is outside this interior-pan invariant.
                    if frame != full {
                        for pixel in actual {
                            for channel in 0..3 {
                                assert!(
                                    (pixel[channel] - expected[channel]).abs() < 2e-5,
                                    "constant interior changed after pan: {pixel:?} vs {expected:?}"
                                );
                            }
                        }
                    }
                } else {
                    let expected = actual[actual.len() / 2 + frame.output[0] as usize / 2];
                    assert!(expected[..3].iter().all(|v| v.is_finite()));
                    assert!(expected[..3].iter().any(|v| v.abs() > 1e-3));
                    constant = Some(expected);
                }
            }
        });
    }
}

#[test]
fn repaired_and_unrepaired_views_remain_drawable_through_revisit_and_eviction() {
    let authored = crate::dng_fixture::Fixture {
        side: 768,
        ramp: true,
        ..Default::default()
    }
    .write();
    for repaired in [false, true] {
        let mut editor =
            crate::editor::tests::authored_fixture(&[authored.path().to_str().unwrap()]);
        editor.set_dmin(Some(DVec3::splat(0.8)));
        let id = editor.document.visit.current_source.unwrap();
        if repaired {
            editor
                .document
                .state
                .project
                .source_mut(id)
                .unwrap()
                .repairs
                .insert(
                    crate::dust_repair::RepairMask::new([90, 30], [2, 2], vec![true; 4]).unwrap(),
                    crate::dust_repair::RepairOrigin::Manual,
                    [-40, 0],
                )
                .unwrap();
        }
        let recipe = Arc::new(
            editor
                .view_recipe(editor.input(), editor.photo_settings())
                .unwrap(),
        );
        assert_eq!(recipe.repairs.len(), usize::from(repaired));
        let mut frame = FrameRaster::full(recipe.composition).unwrap();
        frame.output = [384, 256];
        frame.max.0[0] -= 16.;
        let demand = Demand {
            fit_output: [384, 256],
            rendering: OnceLock::new(),
            target: OutputTarget::Srgb,
            frame,
            pixels: editor.source_context().unwrap().source,
            capture: PhotographRequest::Recipe(recipe),
        };
        let preview = editor.renderer.clone().unwrap();
        let budget = 128 << 20;
        preview.evaluation().set_retention_limit(budget);

        with_application(editor, |app| {
            let mut first_pixels = None;
            let mut old_owner = None;
            for revisit in [false, true] {
                app.enter(|editor, cx| editor.request_working(demand.clone(), cx));
                app.run_until(Duration::from_secs(15), |e| {
                    e.document.visit.working_view.support_ready()
                });
                let (owner, detail, underlay) = app.update(|editor| {
                    let working = &mut editor.document.visit.working_view;
                    let ready = working.frame.as_ref().unwrap().clone();
                    assert!(ready.satisfies(&demand));
                    working.render(&egui::Context::default()).unwrap();
                    (
                        Arc::downgrade(&ready),
                        working.regional().unwrap().clone(),
                        working.underlay_rendered.as_ref().unwrap().clone(),
                    )
                });
                assert_display_capture(&detail, &demand);
                assert_display_capture(&underlay, &demand);
                let read = |view| {
                    crate::preview_readback::frame_pixels(
                        preview.evaluation().device(),
                        preview.queue(),
                        view,
                    )
                };
                let actual = [read(&detail), read(&underlay)];
                if revisit {
                    assert_eq!(&actual, first_pixels.as_ref().unwrap());
                    assert!(
                        old_owner
                            .as_ref()
                            .is_some_and(|owner: &std::sync::Weak<Frame>| owner
                                .upgrade()
                                .is_none())
                    );
                    preview.evaluation().set_retention_limit(0);
                    assert_eq!(
                        [read(&detail), read(&underlay)],
                        actual,
                        "eviction cannot invalidate either held result"
                    );
                    assert_eq!(preview.evaluation().retained_bytes(), 0);
                } else {
                    let bytes = preview.evaluation().retained_bytes();
                    assert!(0 < bytes && bytes <= budget);
                    old_owner = Some(owner.clone());
                    first_pixels = Some(actual);
                }
                app.update(|editor| {
                    editor.replace_photo_scope(editor.document.visit.current_source)
                });
                assert!(
                    owner.upgrade().is_none(),
                    "retention does not keep a visit alive"
                );
            }
        });
    }
}
