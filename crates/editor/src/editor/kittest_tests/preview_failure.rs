use super::*;

use egui::accesskit::Role;

const PREPARING_VIEW: &str = "Preparing photo view";
const STALE: &str = "Preview not updated — showing previous image: not enough graphics memory";
const UNAVAILABLE: &str = "Preview unavailable: not enough graphics memory";

#[test]
fn unusable_saved_film_base_leaves_source_view_available_and_can_be_replaced() {
    use crate::{
        processing::Calibration,
        project::{Project, Save, Source},
    };

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film-base.antitone");
    let invalid = Calibration {
        dmin: DVec3::new(0.8, 0., 0.75),
    };
    let mut project = Project {
        input: InputSettings::negative(invalid),
        ..Default::default()
    };
    project
        .add_source(Source::new(fixture("roll-0.dng")))
        .unwrap();
    project.save(&path, Save::New).unwrap();

    editor_harness(|mut h, _| {
        open_project(&mut h, path);
        wait_opened_photo(&mut h);
        h.read(|editor| {
            assert!(!editor.dialogs.is_open());
            assert!(!editor.document.dirty());
            assert_eq!(editor.input().calibration(), Some(invalid));
        });

        if h.read(|editor| editor.document.view().showing_source()) {
            h.get_by_label("View source").click();
            h.step();
        }
        wait_for(&mut h, |editor| {
            editor.preview_failure_status().is_some_and(|(_, error)| {
                matches!(error, Error::InvalidCalibration { channel: 1, .. })
            })
        });

        h.get_by_label("View source").click();
        h.step();
        wait_for(&mut h, |editor| {
            editor
                .displayed_frame()
                .is_some_and(|frame| frame.view().capture().is_inspection())
        });
        let measured = DVec3::splat(0.8);
        h.update(|editor| {
            super::super::conversion_ui::negative::calibration::set_dmin(editor, measured).unwrap()
        });
        grain::painted(&mut h);
        h.read(|editor| {
            assert_eq!(editor.calibration(), Some(Calibration { dmin: measured }));
            assert!(editor.document.dirty());
            assert!(!editor.document.view().showing_source());
            assert!(editor.preview_failure_status().is_none());
        });
    });
}

#[test]
fn deferred_proxy_delivery_publishes_without_paint_and_draws_before_the_working_view() {
    let file = crate::dng_fixture::Fixture {
        side: 384,
        ..Default::default()
    }
    .write();
    editor_harness(|mut h, _| {
        h.update(|e| e.document.fixture().project.input = InputSettings::Digital {});
        h.enter(|e, cx| e.add_raws(vec![file.path().to_owned()], cx));
        wait_opened_photo(&mut h);
        wait_for(&mut h, |e| {
            e.document.view().preview().developed_proxy().is_some()
        });

        let held = h.enter(|e, cx| {
            let photo_view = e.document.view();
            let mut preview = photo_view.preview_mut();
            let working = &mut preview.working;
            working.clear();
            // Hold the preferred view without pausing the shared GPU workers.
            working.task = cx.spawn(|_| std::future::pending());
            let fallback = &mut preview.fallback;
            fallback.clear();
            fallback.hold_next_delivery()
        });

        h.step();
        h.read(|e| {
            let photo_view = e.document.view();
            let preview = photo_view.preview();
            let fallback = &preview.fallback;
            assert!(
                fallback.pending(),
                "expected deferred proxy; proxy error={:?}, proxy ready={}, displayed={}, working error={:?}",
                fallback.error(),
                fallback.rendered().is_some(),
                e.displayed_frame().is_some(),
                preview.working.error(),
            );
            assert!(e.displayed_frame().is_none());
            assert!(preview.working.error().is_none());
        });
        assert!(h.query_by_label("Loading preview…").is_some());
        assert!(h.query_by_label("Preview unavailable").is_none());

        h.run_until(Duration::from_secs(15), |_| held.produced());
        h.read(|e| assert!(e.document.view().preview().fallback.pending()));
        assert!(held.release());
        h.run_until(Duration::from_secs(15), |e| {
            e.document.view().preview().fallback.rendered().is_some()
        });
        h.read(|e| {
            assert!(!e.document.view().preview().fallback.pending());
            assert!(e.displayed_frame().is_none(), "no paint since publication");
        });

        h.step();
        h.render().unwrap();
        let spinner = h.get_by_role_and_label(Role::ProgressIndicator, PREPARING_VIEW);
        let help = h.get_by_role_and_label(Role::Button, "Viewer help").rect();
        assert!(spinner.rect().is_positive() && spinner.rect().left() >= help.right());
        assert!(spinner.accesskit_node().numeric_value().is_none());
        h.read(|e| {
            let photo_view = e.document.view();
            let preview = photo_view.preview();
            let proxy = preview.fallback.rendered().unwrap();
            assert!(Arc::ptr_eq(proxy, e.displayed_frame().unwrap().view()));
            assert!(preview.working.displayed.is_none());
            assert!(preview.working.error().is_none());
        });

        h.update(|e| e.document.view().preview_mut().working.task = None);
        wait_for(&mut h, |e| {
            let photo_view = e.document.view();
            let working = &photo_view.preview().working;
            !working.updating
                && e.displayed_frame().is_some_and(|painted| {
                    working
                        .displayed
                        .as_ref()
                        .is_some_and(|rendered| Arc::ptr_eq(rendered, painted.view()))
                })
        });
        h.read(|e| {
            let photo_view = e.document.view();
            let preview = photo_view.preview();
            assert!(preview.fallback.demand().is_none());
            assert!(preview.working.error().is_none());
        });
        // The bar is painted before the canvas and observes its result on the next frame.
        h.step();
        assert!(
            h.query_by_role_and_label(Role::ProgressIndicator, PREPARING_VIEW)
                .is_none()
        );
        assert!(
            h.query_by_role_and_label(Role::Label, "Display P3")
                .is_none()
        );
        assert_eq!(
            h.get_by_role_and_label(Role::Button, "Viewer help").rect(),
            help
        );
    });
}

fn snapshot(h: &mut Harness<'_, Editor>, name: &str) {
    h.event(egui::Event::PointerGone);
    h.try_run_realtime().unwrap();
    save_capture(&h.render().unwrap(), name);
}

fn edit_exposure(h: &mut Harness<'_, Editor>, value: &str) {
    let role = egui::accesskit::Role::SpinButton;
    h.get_by_role_and_label(role, "Exposure").scroll_to_me();
    h.try_run_realtime().unwrap();
    h.get_by_role_and_label(role, "Exposure").click();
    h.step();
    h.event(egui::Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    });
    h.event(egui::Event::Text(value.into()));
    h.step();
    for event in ui::test_support::key(egui::Key::Enter) {
        h.event(event);
    }
    h.step();
}

fn assert_passive_status(h: &Harness<'_, Editor>, label: &str) {
    assert!(h.query_by_label(label).is_some());
    assert!(
        h.query_by_role_and_label(Role::ProgressIndicator, PREPARING_VIEW)
            .is_none()
    );
    assert!(h.query_by_label("Retry").is_none());
    assert!(h.query_by_label("Details").is_none());
    let status = h.get_by_label(label).rect();
    h.read(|e| {
        let canvas = e.canvas_layout().unwrap().0.canvas;
        assert!(
            status.top() >= canvas.bottom(),
            "failure belongs in the existing status bar"
        );
        assert!(
            !e.document.view().preview().working.preparing(),
            "a failed demand must not spin retries"
        );
        assert!(!e.dialogs.is_open() && !e.interaction_blocked());
    });
}

fn exercise(mut h: Harness<'_, Editor>, size: egui::Vec2, name: &str) {
    h.set_size(size);
    h.step();
    stage(&mut h, "Photo");
    wait_for(&mut h, |e| {
        let photo_view = e.document.view();
        let working = &photo_view.preview().working;
        working.support_ready() && working.displayed.is_some()
    });
    h.render().unwrap();
    wait_for(&mut h, |e| e.document.view().preview().working.idle());
    let previous = h.read(|e| {
        e.document
            .view()
            .preview()
            .working
            .displayed
            .clone()
            .unwrap()
    });
    h.update(|e| {
        e.document.view().preview_mut().working.fail_next = Some(Error::GpuOutOfMemory(
            "Injected allocation failure; no real memory exhaustion.".into(),
        ));
        e.set_test_photo_settings(|photo| photo.exposure += 0.125);
    });
    h.run_steps(3);
    let accepted = h.read(|e| {
        let photo_view = e.document.view();
        let working = &photo_view.preview().working;
        assert!(matches!(working.error(), Some(Error::GpuOutOfMemory(_))));
        assert!(working.displayed.as_ref().unwrap().capture() == previous.capture());
        e.document.project_snapshot()
    });
    assert_passive_status(&h, STALE);
    snapshot(&mut h, &format!("preview-status-{name}"));

    let activity = h.update(|editor| {
        editor
            .activities
            .start(ActivityOptions::new("Reading capture times…"))
    });
    activity.progress(1, 4);
    h.step();
    assert_passive_status(&h, STALE);
    h.get_by_role_and_label(Role::ProgressIndicator, "Reading capture times…");
    drop(activity);

    // Tabs and repaints leave the calculation unchanged and must not cause retries.
    stage(&mut h, "Conversion");
    stage(&mut h, "Photo");
    h.run_steps(5);
    assert_passive_status(&h, STALE);
    h.read(|e| assert_eq!(e.document.project_snapshot(), accepted));

    edit_exposure(&mut h, "0.75");
    wait_for(&mut h, |e| {
        let photo_view = e.document.view();
        let working = &photo_view.preview().working;
        working.support_ready() && working.error().is_none() && !working.updating
    });
    h.render().unwrap();
    assert!(h.query_by_label(STALE).is_none());
    h.read(|e| {
        assert_eq!(e.photo_settings().exposure, 0.75);
        assert!(
            e.document
                .view()
                .preview()
                .working
                .displayed
                .as_ref()
                .unwrap()
                .capture()
                != previous.capture()
        );
        assert!(!e.interaction_blocked());
    });

    // Failure without usable pixels also stays passive; an ordinary edit starts new work.
    h.update(|e| {
        let photo_view = e.document.view();
        let mut preview = photo_view.preview_mut();
        preview.clear();
        preview.working.fail_next = Some(Error::GpuOutOfMemory(
            "Injected first-preview allocation failure".into(),
        ));
    });
    h.run_steps(3);
    assert_passive_status(&h, UNAVAILABLE);
    snapshot(&mut h, &format!("preview-status-unavailable-{name}"));
    edit_exposure(&mut h, "0.875");
    wait_for(&mut h, |e| {
        let photo_view = e.document.view();
        let working = &photo_view.preview().working;
        working.support_ready() && working.error().is_none() && !working.updating
    });
    h.render().unwrap();
    assert!(h.query_by_label(UNAVAILABLE).is_none());
    h.read(|e| assert_eq!(e.photo_settings().exposure, 0.875));

    h.update(|e| {
        e.document.view().preview_mut().working.fail_next = Some(Error::GpuOutOfMemory(
            "Injected failure before navigation".into(),
        ));
        e.set_test_photo_settings(|photo| photo.exposure += 0.125);
    });
    h.run_steps(3);
    assert_passive_status(&h, STALE);
    let (navigation, center) = h.read(|e| {
        (
            e.document.view().viewport(),
            e.canvas_layout().unwrap().0.canvas.center(),
        )
    });
    h.hover_at(center);
    h.event(egui::Event::Zoom(1.25));
    h.step();
    wait_for(&mut h, |e| {
        let photo_view = e.document.view();
        let working = &photo_view.preview().working;
        working.support_ready() && working.error().is_none() && !working.updating
    });
    h.render().unwrap();
    assert!(h.query_by_label(STALE).is_none());
    h.read(|e| {
        assert_ne!(e.document.view().viewport(), navigation);
        assert_eq!(e.photo_settings().exposure, 1.);
    });
}

#[test]
fn preview_failure_stays_in_status_bar_and_recovers_on_an_ordinary_edit() {
    for (size, name) in [
        (egui::vec2(1440., 900.), "wide"),
        (egui::vec2(800., 600.), "narrow"),
    ] {
        tools::calibrated_harness(|h| exercise(h, size, name));
    }
}

#[test]
fn an_unrepresentable_mask_does_not_interrupt_preview_or_prevent_repair() {
    tools::calibrated_harness(|mut h| {
        wait_for(&mut h, |editor| {
            editor.document.view().preview().working.idle() && editor.displayed_frame().is_some()
        });
        h.update(|editor| {
            editor
                .edit_adjustment_layers(|layers| {
                    layers.edit(layers.records()[0].id, |layer| {
                        layer.grade.exposure = 1.;
                        layer.invert = true;
                        layer.mask = crate::adjustment_layers::AdjustmentLayerCoverage::Radial {
                            center: crate::geometry::SourcePoint([216., 88.]),
                            radii: [f64::MIN_POSITIVE, 1.],
                            angle: 0.,
                            feather: 0.5,
                        };
                    })
                })
                .unwrap();
        });
        workflow::wait_settled(&mut h);
        let extreme = h.read(|editor| {
            assert!(editor.preview_failure_status().is_none());
            let paint = editor.displayed_frame().unwrap();
            let shown = paint.view();
            let crate::rendering::preview::PhotographRequest::Recipe(recipe) = shown.capture()
            else {
                panic!("expected the new positive preview");
            };
            let mask = recipe.grade.layers()[0].mask;
            assert!(matches!(
                mask,
                crate::adjustment_layers::AdjustmentLayerCoverage::Radial {
                    radii: [f64::MIN_POSITIVE, 1.],
                    ..
                }
            ));
            recipe.clone()
        });

        h.update(|editor| {
            editor
                .edit_adjustment_layers(|layers| {
                    layers.edit(layers.records()[0].id, |layer| {
                        layer.mask = crate::adjustment_layers::AdjustmentLayerCoverage::Global {};
                        layer.invert = false;
                    })
                })
                .unwrap();
        });
        workflow::wait_settled(&mut h);
        h.read(|editor| {
            assert!(editor.preview_failure_status().is_none());
            let paint = editor.displayed_frame().unwrap();
            let shown = paint.view();
            let crate::rendering::preview::PhotographRequest::Recipe(recipe) = shown.capture()
            else {
                panic!("expected the repaired positive preview");
            };
            assert_ne!(recipe.grade, extreme.grade);
            assert_eq!(
                recipe.grade.layers()[0].mask,
                crate::adjustment_layers::AdjustmentLayerCoverage::Global {}
            );
        });
    });
}

#[test]
#[ignore = "optional read-only photograph for preview-error screenshots"]
fn preview_failure_screenshots() {
    let path = PathBuf::from(
        std::env::var_os("ANTITONE_PREVIEW_SAMPLE").expect("ANTITONE_PREVIEW_SAMPLE"),
    );
    editor_harness_with_thumbnails(true, |mut h, _| {
        h.set_size(egui::vec2(1440., 900.));
        h.step();
        h.update(|e| {
            e.document.fixture().project.input = crate::processing::InputSettings::Digital {}
        });
        h.enter(|e, cx| e.add_raws(vec![path], cx));
        wait_opened_photo(&mut h);
        wait_for(&mut h, |e| {
            let photo_view = e.document.view();
            let working = &photo_view.preview().working;
            working.support_ready() && working.displayed.is_some()
        });
        h.render().unwrap();
        wait_for(&mut h, |e| e.document.view().preview().working.idle());
        for (size, name) in [
            (egui::vec2(1440., 900.), "photo-wide"),
            (egui::vec2(800., 600.), "photo-narrow"),
        ] {
            h.update(|e| {
                e.document.view().preview_mut().working.fail_next = Some(Error::GpuOutOfMemory(
                    "Injected allocation failure; no real memory exhaustion.".into(),
                ));
                e.set_test_photo_settings(|photo| photo.exposure += 0.125);
            });
            h.set_size(size);
            h.run_steps(3);
            assert_passive_status(&h, STALE);
            snapshot(&mut h, &format!("preview-status-{name}"));
        }
        h.update(|e| {
            let photo_view = e.document.view();
            let mut preview = photo_view.preview_mut();
            preview.clear();
            preview.working.fail_next = Some(Error::GpuOutOfMemory(
                "Injected first-preview allocation failure".into(),
            ));
        });
        h.run_steps(3);
        assert_passive_status(&h, UNAVAILABLE);
        snapshot(&mut h, "preview-status-unavailable-photo-narrow");
    });
}
