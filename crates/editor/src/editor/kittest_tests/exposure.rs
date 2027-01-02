use super::*;

#[test]
fn shared_exposure_control_keeps_film_photo_and_source_edits_separate() {
    use egui::accesskit::Role;

    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Conversion");
        scroll_to_control(&mut h, Role::Button, "Exposure");
        h.get_by_role_and_label(Role::Button, "Exposure").click();
        h.step();
        workflow::enter_numeric(&mut h, "Exposure", "-4.25");
        h.read(|editor| assert_eq!(editor.input().film_baseline().exposure, -4.25));

        stage(&mut h, "Photo");
        workflow::enter_numeric(&mut h, "Exposure", "5.125");
        h.read(|editor| {
            assert_eq!(editor.photo_settings().exposure, 5.125);
            assert_eq!(editor.input().film_baseline().exposure, -4.25);
            assert_eq!(editor.document.view().viewing().exposure, 0.);
        });
        let accepted = h.read(|editor| editor.document.accepted().project.clone());

        h.get_by_label("View source").click();
        h.step();
        // The popup and Photo both have an Exposure control.
        h.key_press(egui::Key::F);
        h.step();
        h.get_by_role_and_label(Role::Button, "Source inspection")
            .click();
        h.step();
        h.step();
        workflow::enter_numeric(&mut h, "Exposure", "6.5");
        h.read(|editor| {
            assert_eq!(editor.document.view().viewing().exposure, 6.5);
            assert_eq!(editor.document.accepted().project, accepted);
        });
    });
}

#[test]
fn matched_reference_reaches_selected_canvas_and_navigation_at_zero_manual_exposure() {
    assert_matched_reference_in_views(false);
}

#[test]
fn matched_reference_reaches_padded_film_views_at_zero_manual_exposure() {
    assert_matched_reference_in_views(true);
}

fn assert_matched_reference_in_views(film_enabled: bool) {
    let file = crate::exposure_fixture::neutral_dng(1.3);
    editor_harness_with_thumbnails(true, |mut h, capture| {
        h.update(|editor| {
            editor.document.fixture().project.input = crate::processing::InputSettings::Digital {};
            editor.document.set_target(OutputTarget::Srgb);
            // Zero grain amplitude keeps the constant-patch oracle; MTF still needs padding.
            editor.document.fixture().project.rendering.grain.enabled = film_enabled;
            editor.document.fixture().project.rendering.grain.amount = 0.;
        });
        h.enter(|editor, cx| editor.add_raws(vec![file.path().to_owned()], cx));
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked()
                && editor.document.view().preview().working.support_ready()
                && editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document.accepted(), editor.document.target())
                    == 1
        });
        h.event(egui::Event::PointerGone);
        h.step();
        h.render().unwrap();
        let image = h.read(|editor| {
            assert!(!editor.document.view().showing_source());
            let painted = editor.displayed_frame().unwrap();
            let recipe = painted.view().capture().recipe().unwrap();
            assert_eq!(recipe.grain.enabled, film_enabled);
            assert_eq!(recipe.grain.amount, 0.);
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .exposure,
                0.
            );
            assert_eq!(editor.photo_settings().exposure, 0.);
            assert!(editor.document.view().loaded().is_some());
            let id = editor.document.view().id().unwrap();
            let document = editor.document.accepted();
            let reference = document.exposure_slot(id).get().unwrap();
            assert!(matches!(
                reference,
                crate::exposure_reference::ReferenceExposure::Matched(_)
            ));
            assert!((reference.ev() - 1.3).abs() < 0.03, "{reference:?}");
            editor.canvas_layout().unwrap().0.image.center()
        });
        let card = h
            .get_by_label(file.path().file_name().unwrap().to_str().unwrap())
            .rect()
            .center();
        let linear = crate::ocio::CpuRenderer::new(OutputTarget::Srgb)
            .unwrap()
            .render(&[DVec3::splat(6000. / 65535. * 1.3_f64.exp2())])
            .unwrap()[0];
        let expected = linear
            .to_array()
            .map(|v| OutputTarget::Srgb.encode(f64::from(v)).unwrap());
        let captured = capture.borrow();
        for (name, point) in [("selected canvas", image), ("navigation positive", card)] {
            let actual = captured.pixels
                [point.y.floor() as usize * captured.size[0] as usize + point.x.floor() as usize];
            for c in 0..3 {
                assert!(
                    (f64::from(actual[c]) - expected[c]).abs() < 0.004,
                    "{name}: {actual:?} vs independent reference {expected:?}"
                );
            }
        }
        drop(captured);

        h.enter(|editor, cx| editor.begin_test_picker(PickerCase::Wb, cx));
        h.step();
        workflow::wait_settled(&mut h);
        h.event(egui::Event::PointerGone);
        h.step();
        h.render().unwrap();
        let point = h.read(|editor| {
            assert_eq!(editor.test_pick(), Some(PickerCase::Wb.display()));
            editor.canvas_layout().unwrap().0.image.center()
        });
        let pixels = capture.borrow();
        let actual = pixels.pixels
            [point.y.floor() as usize * pixels.size[0] as usize + point.x.floor() as usize];
        for c in 0..3 {
            assert!(
                (f64::from(actual[c]) - expected[c]).abs() < 0.004,
                "WB precision view {actual:?} vs {expected:?}"
            );
        }
    });
}

#[test]
fn explicit_digital_switch_prepares_reused_negative_pixels_before_ready() {
    let first = crate::exposure_fixture::neutral_dng(1.3);
    let second = fixture("patches.dng");
    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.add_raws(vec![first.path().to_owned()], cx));
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked()
                && editor.document.view().preview().working.support_ready()
        });
        let (selected, native, source_key) = h.read(|editor| {
            let document = editor.document.accepted();
            assert!(document.project.input.is_negative());
            let id = editor.document.view().id().unwrap();
            let ready = editor.document.view().loaded().unwrap();
            assert!(document.exposure_slot(id).get().is_none());
            (id, ready, document.source_key(id).unwrap())
        });
        h.enter(|editor, cx| editor.add_raws(vec![second], cx));
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked()
                && editor.document.view().preview().working.support_ready()
        });
        h.read(|editor| {
            let document = editor.document.accepted();
            assert!(document.project.input.is_negative());
            assert_eq!(editor.document.view().id(), Some(selected));
            let ready = editor.document.view().loaded().unwrap();
            assert!(document.exposure_slot(selected).get().is_none());
            assert!(Arc::ptr_eq(&native, &ready));
        });

        stage(&mut h, "Conversion");
        use egui::accesskit::{Role, Toggled};
        assert_eq!(
            h.get_by_role_and_label(Role::RadioButton, "Film negative")
                .accesskit_node()
                .toggled(),
            Some(Toggled::True),
        );
        scroll_to_control(&mut h, Role::RadioButton, "Digital");
        h.get_by_role_and_label(Role::RadioButton, "Digital")
            .click();
        h.step();
        wait_for(&mut h, |editor| {
            !editor.document.view().loading()
                && editor.document.view().preview().working.support_ready()
        });
        h.render().unwrap();
        h.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input,
                crate::processing::InputSettings::Digital {}
            );
            assert_eq!(editor.document.view().id(), Some(selected));
            let ready = editor.document.view().loaded().unwrap();
            assert_eq!(
                ready.key(),
                &source_key,
                "changing interpretation must keep the original capture key"
            );
            assert!(
                Arc::ptr_eq(native.inputs().first(), ready.inputs().first()),
                "Digital must meter the same selected capture"
            );
            let document = editor.document.accepted();
            let reference = document
                .exposure_slot(selected)
                .get()
                .expect("Digital readiness must include preparation");
            assert!((reference.ev() - 1.3).abs() < 0.03, "{reference:?}");
            assert!(!editor.document.view().showing_source());
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .film_baseline()
                    .exposure,
                0.
            );
            assert_eq!(editor.photo_settings().exposure, 0.);
        });
    });
}

#[test]
fn opening_same_source_with_different_normalization_replaces_navigation_pixels_and_regrades() {
    use crate::{
        exposure_reference::ReferenceExposure,
        project::{Project, Save},
    };
    let file = crate::exposure_fixture::neutral_dng(1.3);
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("matched.antitone");
    let second = directory.path().join("unavailable.antitone");
    let mut document = Document::default();
    document.project.input = crate::processing::InputSettings::Digital {};
    document.import(&[file.path().to_owned()]).unwrap();
    let id = document.project.photos[0].id;
    let document: crate::editor::document_scope::DocumentScope = document.into();
    let loader = crate::capture::CaptureLoader::new();
    crate::editor::prepare_photo(&document.accepted(), id, &loader, None);
    document.capture().save(&first, Save::New).unwrap();
    let mut saved = Project::load(&first).unwrap();
    let photo = saved.photo_mut(id).unwrap();
    let capture = photo.source.first_capture();
    assert!((capture.starting_ev.unwrap() - 1.3).abs() < 0.03);
    photo.source.set_starting_ev(Some(0.));
    saved.save(&second, Save::New).unwrap();

    editor_harness_with_thumbnails(true, |mut h, capture| {
        for (stage, expected_ev) in [(0, 1.3_f64), (1, 0.), (2, 0.6)] {
            if stage < 2 {
                open_project(
                    &mut h,
                    if stage == 0 {
                        first.clone()
                    } else {
                        second.clone()
                    },
                );
            } else {
                h.update(|editor| {
                    editor
                        .edit_adjustment_layers(|layers| {
                            layers
                                .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.6)
                                .unwrap();
                            Ok(())
                        })
                        .unwrap()
                });
            }
            wait_for(&mut h, |editor| {
                !editor.interaction_blocked()
                    && editor.document.view().preview().working.support_ready()
                    && editor
                        .document
                        .thumbnails
                        .ready_count(&editor.document.accepted(), editor.document.target())
                        == 1
            });
            h.event(egui::Event::PointerGone);
            h.step();
            h.render().unwrap();
            let center = h.read(|editor| {
                if stage > 0 {
                    assert!(editor.document.view().loaded().is_some());
                    assert_eq!(editor.document.view().id(), Some(id));
                    assert_eq!(
                        editor.document.accepted().exposure_slot(id).get(),
                        Some(&ReferenceExposure::Recorded(0.))
                    );
                }
                editor.canvas_layout().unwrap().0.image.center()
            });
            let card = h
                .get_by_label(file.path().file_name().unwrap().to_str().unwrap())
                .rect()
                .center();
            let expected = crate::ocio::CpuRenderer::new(OutputTarget::Srgb)
                .unwrap()
                .render(&[DVec3::splat(6000. / 65535. * expected_ev.exp2())])
                .unwrap()[0]
                .to_array()
                .map(|v| OutputTarget::Srgb.encode(f64::from(v)).unwrap());
            let pixels = capture.borrow();
            for (name, point) in [("canvas", center), ("navigation", card)] {
                let actual = pixels.pixels
                    [point.y.floor() as usize * pixels.size[0] as usize + point.x.floor() as usize];
                for c in 0..3 {
                    assert!(
                        (f64::from(actual[c]) - expected[c]).abs() < 0.004,
                        "stage {stage} {name}: {actual:?} vs independent reference {expected:?}"
                    );
                }
            }
        }
    });
}

#[test]
fn unusable_recorded_digital_ev_leaves_source_view_and_other_photos_available() {
    use crate::{
        exposure_reference::ReferenceExposure,
        project::{Photo, Project, Save},
    };

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("digital.antitone");
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    let bad = project
        .add_photo(Photo::from_capture(fixture("roll-0.dng")))
        .unwrap();
    let good = project
        .add_photo(Photo::from_capture(fixture("roll-1.dng")))
        .unwrap();
    project
        .photo_mut(bad)
        .unwrap()
        .source
        .set_starting_ev(Some(1000.));
    project
        .photo_mut(good)
        .unwrap()
        .source
        .set_starting_ev(Some(0.));
    project.save(&path, Save::New).unwrap();

    editor_harness(|mut h, _| {
        open_project(&mut h, path);
        wait_opened_photo(&mut h);
        wait_for(&mut h, |editor| {
            editor.preview_failure_status().is_some_and(|(_, error)| {
                matches!(
                    error,
                    Error::InvalidParameter(
                        "Digital starting exposure is outside the supported range"
                    )
                )
            })
        });
        h.read(|editor| {
            assert_eq!(editor.document.view().id(), Some(bad));
            assert!(editor.document.view().loaded().is_some());
            assert_eq!(
                editor.document.accepted().exposure_slot(bad).get(),
                Some(&ReferenceExposure::Recorded(1000.))
            );
            assert!(!editor.document.dirty());
        });

        h.get_by_label("View source").click();
        h.step();
        wait_for(&mut h, |editor| {
            editor
                .displayed_frame()
                .is_some_and(|painted| painted.view().capture().is_inspection())
        });
        h.get_by_label("roll-1.dng").click();
        h.step();
        wait_opened_photo(&mut h);
        h.read(|editor| assert_eq!(editor.document.view().id(), Some(good)));
        if h.read(|editor| editor.document.view().showing_source()) {
            h.get_by_label("View source").click();
            h.step();
        }
        workflow::wait_settled(&mut h);
        h.read(|editor| {
            assert!(editor.preview_failure_status().is_none());
            let painted = editor.displayed_frame().unwrap();
            assert!(!painted.view().capture().is_inspection());
            assert!(!editor.document.dirty());
            let saved = crate::editor::tests::project_for_save(&editor.document.capture());
            let capture = saved.photo(bad).unwrap().source.first_capture();
            assert_eq!(capture.starting_ev, Some(1000.));
        });
    });
}

#[test]
fn cold_open_preserves_metadata_and_valid_extreme_normalized_layers_render() {
    use crate::{
        adjustment_layers::AdjustmentLayer,
        grade::GradeSettings,
        project::{AdjustmentLayers, Save},
    };
    let file = crate::exposure_fixture::neutral_dng(1.3);
    let other = crate::exposure_fixture::neutral_dng(0.);
    let other_name = "supported.dng";
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("extreme.dng");
    let second = directory.path().join(other_name);
    std::fs::copy(file.path(), &first).unwrap();
    std::fs::copy(other.path(), &second).unwrap();
    let path = directory.path().join("unprepared.antitone");
    let mut document = Document::default();
    document.project.input = crate::processing::InputSettings::Digital {};
    document.import(&[first, second]).unwrap();
    let id = document.project.photos[0].id;
    let other_id = document.project.photos[1].id;
    let mut layers = AdjustmentLayers::default();
    for exposure in [16., 16., 16., 16., 16., 16., 16., 5.5] {
        layers
            .add(
                "Range control".into(),
                AdjustmentLayer::global(GradeSettings {
                    exposure,
                    ..Default::default()
                }),
            )
            .unwrap();
    }
    document.project.photo_mut(id).unwrap().adjustment_layers = Some(layers);
    super::super::processing::source_stages(
        None,
        document.project.input.clone(),
        document.project.input.film_baseline(),
        document.project.photo(id).unwrap(),
        document.fixture_area(id),
    )
    .expect("the authored controls are valid before source preparation");
    document.save(&path, Save::New).unwrap();
    assert!(
        crate::project::Project::load(&path)
            .unwrap()
            .photo(id)
            .unwrap()
            .source
            .captures()
            .all(|capture| capture.starting_ev.is_none())
    );
    let accepted =
        Document::open(&path).expect("metadata Open defers this unresolved numerical domain");
    editor_harness(|mut h, capture| {
        open_project(&mut h, path.clone());
        wait_opened_photo(&mut h);
        super::workflow::wait_settled(&mut h);
        h.render().unwrap();
        h.read(|editor| {
            assert_eq!(editor.document.accepted().project, accepted.project);
            assert_eq!(editor.document.view().id(), Some(id));
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            );
            crate::editor::tests::photograph(
                &editor.document.capture(),
                id,
                &editor.gpu.as_ref().unwrap().evaluation.device().limits(),
            )
            .unwrap();
            let displayed = editor.displayed_frame().unwrap();
            assert!(!displayed.view().capture().is_inspection());
            let recipe = editor.document.view().photograph().unwrap();
            assert_eq!(
                displayed.view().capture().recipe().map(AsRef::as_ref),
                Some(&recipe)
            );
        });
        // These finite gains are not a reason to reject the whole image from a
        // conservative range bound. The positive must really paint, not stay a proxy.
        let center = h.read(|editor| editor.canvas_layout().unwrap().0.image.center());
        {
            let painted = capture.borrow();
            let pixel = painted.pixels
                [center.y.floor() as usize * painted.size[0] as usize + center.x.floor() as usize];
            assert!(
                pixel[..3]
                    .iter()
                    .all(|value| value.is_finite() && *value > 0.9),
                "extreme positive: {pixel:?}"
            );
        }
        h.get_by_label(other_name).scroll_to_me();
        h.try_run_realtime().unwrap();
        h.get_by_label(other_name).click();
        h.step();
        wait_opened_photo(&mut h);
        h.read(|editor| {
            assert_eq!(
                editor.document.view().id(),
                Some(other_id),
                "a valid extreme positive must not veto navigation to another photo"
            );
            assert_eq!(editor.document.accepted().project, accepted.project);
            assert!(!editor.document.dirty());
        });
        super::workflow::wait_settled(&mut h);
        h.get_by_label("extreme.dng").click();
        h.step();
        wait_opened_photo(&mut h);
        h.update(|editor| {
            let mut fixture = editor.document.fixture();
            let layers = fixture
                .project
                .photo_mut(id)
                .unwrap()
                .adjustment_layers
                .as_mut()
                .unwrap();
            layers
                .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.)
                .unwrap();
        });
        h.step();
        super::workflow::wait_settled(&mut h);
        h.read(|editor| {
            crate::editor::tests::photograph(
                &editor.document.capture(),
                id,
                &editor.gpu.as_ref().unwrap().evaluation.device().limits(),
            )
            .unwrap();
            assert!(
                !editor
                    .displayed_frame()
                    .unwrap()
                    .view()
                    .capture()
                    .is_inspection(),
                "the same resolved source can display the edited positive"
            );
        });
    });
}
