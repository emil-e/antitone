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
            assert_eq!(editor.source_exposure, 0.);
        });
        let accepted = h.read(|editor| editor.document.state.project.clone());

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
            assert_eq!(editor.source_exposure, 6.5);
            assert_eq!(editor.document.state.project, accepted);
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
            editor.document.project.input = crate::processing::InputSettings::Digital {};
            editor.document.set_target(OutputTarget::Srgb);
            // Zero grain amplitude keeps the constant-patch oracle; MTF still needs padding.
            editor.document.project.rendering.grain.enabled = film_enabled;
            editor.document.project.rendering.grain.amount = 0.;
        });
        h.enter(|editor, cx| editor.add_raws(vec![file.path().to_owned()], cx));
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked()
                && editor.document.visit.working_view.support_ready()
                && editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document, editor.document.target())
                    == 1
        });
        h.event(egui::Event::PointerGone);
        h.step();
        h.render().unwrap();
        let image = h.read(|editor| {
            assert!(!editor.document.source);
            let painted = editor.canvas_frame.displayed.as_ref().unwrap();
            let recipe = painted.view().capture().recipe().unwrap();
            assert_eq!(recipe.grain.enabled, film_enabled);
            assert_eq!(recipe.grain.amount, 0.);
            assert_eq!(editor.document.project.input.film_baseline().exposure, 0.);
            assert_eq!(editor.photo_settings().exposure, 0.);
            let reference = editor
                .document
                .visit
                .canvas
                .ready
                .as_ref()
                .unwrap()
                .reference
                .as_ref()
                .unwrap();
            assert!(matches!(
                reference,
                crate::exposure_reference::ReferenceExposure::Matched(_)
            ));
            assert!((reference.ev() - 1.3).abs() < 0.03, "{reference:?}");
            editor
                .document
                .visit
                .canvas
                .last_layout
                .unwrap()
                .0
                .image
                .center()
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
            editor
                .document
                .visit
                .canvas
                .last_layout
                .unwrap()
                .0
                .image
                .center()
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
            !editor.interaction_blocked() && editor.document.visit.working_view.support_ready()
        });
        let (selected, native, development) = h.read(|editor| {
            assert!(editor.document.project.input.is_negative());
            let ready = editor.document.visit.canvas.ready.as_ref().unwrap();
            assert!(ready.reference.as_ref().is_none());
            (
                editor.document.visit.current_source,
                ready.developed.clone(),
                ready.record.development.clone(),
            )
        });
        h.enter(|editor, cx| editor.add_raws(vec![second], cx));
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.visit.working_view.support_ready()
        });
        h.read(|editor| {
            assert!(editor.document.project.input.is_negative());
            assert_eq!(editor.document.visit.current_source, selected);
            let ready = editor.document.visit.canvas.ready.as_ref().unwrap();
            assert!(ready.reference.is_none());
            assert!(Arc::ptr_eq(&native, &ready.developed));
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
            !editor.document.visit.source.pending()
                && editor.document.visit.working_view.support_ready()
        });
        h.render().unwrap();
        h.read(|editor| {
            assert_eq!(
                editor.document.project.input,
                crate::processing::InputSettings::Digital {}
            );
            assert_eq!(editor.document.visit.current_source, selected);
            let ready = editor.document.visit.canvas.ready.as_ref().unwrap();
            use crate::{source::DevelopmentWhiteBalance, source::SourceKey};
            assert_eq!(development.mode, DevelopmentWhiteBalance::Unity);
            assert_eq!(
                ready.record.development.mode,
                DevelopmentWhiteBalance::AsShot
            );
            assert_eq!(
                SourceKey::new(first.path(), &ready.record.development),
                SourceKey::new(first.path(), &development),
                "identical physical development remains reusable across the two policies"
            );
            assert!(
                Arc::ptr_eq(&native, &ready.developed),
                "the selected pixels must not be redeveloped"
            );
            let reference = ready
                .reference
                .as_ref()
                .expect("Digital readiness must include preparation");
            assert!((reference.ev() - 1.3).abs() < 0.03, "{reference:?}");
            assert!(!editor.document.source);
            assert_eq!(editor.document.project.input.film_baseline().exposure, 0.);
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
    let id = document.project.sources[0].id;
    let document: crate::editor::document_scope::DocumentScope = document.into();
    let loader = crate::source::SourceLoader::new();
    let input = document.source_input(id).unwrap();
    pollster::block_on(input.source(&loader, crate::source::Priority::Foreground)).unwrap();
    document.capture().save(&first, Save::New).unwrap();
    let mut saved = Project::load(&first).unwrap();
    let source = saved.source_mut(id).unwrap();
    assert!((source.starting_ev.unwrap() - 1.3).abs() < 0.03);
    source.starting_ev = Some(0.);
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
                                .edit(layers.records()[0].id, |layer| layer.photo.exposure = 0.6)
                                .unwrap();
                            Ok(())
                        })
                        .unwrap()
                });
            }
            wait_for(&mut h, |editor| {
                !editor.interaction_blocked()
                    && editor.document.visit.working_view.support_ready()
                    && editor
                        .document
                        .thumbnails
                        .ready_count(&editor.document, editor.document.target())
                        == 1
            });
            h.event(egui::Event::PointerGone);
            h.step();
            h.render().unwrap();
            let center = h.read(|editor| {
                if stage > 0 {
                    assert_eq!(
                        editor
                            .document
                            .visit
                            .canvas
                            .ready
                            .as_ref()
                            .unwrap()
                            .reference
                            .as_ref(),
                        Some(&ReferenceExposure::Recorded(0.))
                    );
                }
                editor
                    .document
                    .visit
                    .canvas
                    .last_layout
                    .unwrap()
                    .0
                    .image
                    .center()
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
        project::{Project, Save, Source},
    };

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("digital.antitone");
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    let bad = project
        .add_source(Source::new(fixture("roll-0.dng")))
        .unwrap();
    let good = project
        .add_source(Source::new(fixture("roll-1.dng")))
        .unwrap();
    project.source_mut(bad).unwrap().starting_ev = Some(1000.);
    project.source_mut(good).unwrap().starting_ev = Some(0.);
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
            assert_eq!(editor.document.visit.current_source, Some(bad));
            let ready = editor.document.visit.canvas.ready.as_ref().unwrap();
            assert_eq!(ready.reference, Some(ReferenceExposure::Recorded(1000.)));
            assert!(!editor.document.dirty());
        });

        h.get_by_label("View source").click();
        h.step();
        wait_for(&mut h, |editor| {
            editor
                .canvas_frame
                .displayed
                .as_ref()
                .is_some_and(|painted| painted.view().capture().is_inspection())
        });
        h.get_by_label("roll-1.dng").click();
        h.step();
        wait_opened_photo(&mut h);
        h.read(|editor| assert_eq!(editor.document.visit.current_source, Some(good)));
        if h.read(|editor| editor.document.source) {
            h.get_by_label("View source").click();
            h.step();
        }
        workflow::wait_settled(&mut h);
        h.read(|editor| {
            assert!(editor.preview_failure_status().is_none());
            let painted = editor.canvas_frame.displayed.as_ref().unwrap();
            assert!(!painted.view().capture().is_inspection());
            assert!(!editor.document.dirty());
            let saved = crate::editor::tests::project_for_save(&editor.document.capture());
            assert_eq!(saved.source(bad).unwrap().starting_ev, Some(1000.));
        });
    });
}

#[test]
fn cold_open_preserves_metadata_and_valid_extreme_normalized_layers_render() {
    use crate::{
        adjustment_layers::{AdjustmentLayer, AdjustmentLayerSettings},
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
    let id = document.project.sources[0].id;
    let other_id = document.project.sources[1].id;
    let mut layers = AdjustmentLayers::default();
    for exposure in [16., 16., 16., 16., 16., 16., 16., 5.5] {
        layers
            .add(
                "Range control".into(),
                AdjustmentLayer::global(AdjustmentLayerSettings {
                    exposure,
                    ..Default::default()
                }),
            )
            .unwrap();
    }
    document.project.source_mut(id).unwrap().adjustment_layers = Some(layers);
    super::super::processing::source_stages(
        None,
        document.project.input.clone(),
        document.project.input.film_baseline(),
        document.project.source(id).unwrap(),
        document.fixture_area(id),
    )
    .expect("the authored controls are valid before source preparation");
    document.save(&path, Save::New).unwrap();
    assert!(
        crate::project::Project::load(&path)
            .unwrap()
            .source(id)
            .unwrap()
            .starting_ev
            .is_none()
    );
    let accepted =
        Document::open(&path).expect("metadata Open defers this unresolved numerical domain");
    editor_harness(|mut h, capture| {
        open_project(&mut h, path.clone());
        wait_opened_photo(&mut h);
        super::workflow::wait_settled(&mut h);
        h.render().unwrap();
        h.read(|editor| {
            assert_eq!(editor.document.state.project, accepted.project);
            assert_eq!(editor.document.visit.current_source, Some(id));
            assert!(
                editor.document.visit.canvas.ready.is_some(),
                "{}",
                editor.status
            );
            crate::editor::tests::photograph(
                &editor.document.capture(),
                id,
                &editor.source_services.as_ref().unwrap().device.limits(),
            )
            .unwrap();
            let displayed = editor.canvas_frame.displayed.as_ref().unwrap();
            assert!(!displayed.view().capture().is_inspection());
            let recipe = editor
                .positive_recipe(editor.input(), editor.photo_settings())
                .unwrap();
            assert_eq!(
                displayed.view().capture().recipe().map(AsRef::as_ref),
                Some(&recipe)
            );
        });
        // These finite gains are not a reason to reject the whole image from a
        // conservative range bound. The positive must really paint, not stay a proxy.
        let center = h.read(|editor| {
            editor
                .document
                .visit
                .canvas
                .last_layout
                .unwrap()
                .0
                .image
                .center()
        });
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
                editor.document.visit.current_source,
                Some(other_id),
                "a valid extreme positive must not veto navigation to another photo"
            );
            assert_eq!(editor.document.state.project, accepted.project);
            assert!(!editor.document.dirty());
        });
        super::workflow::wait_settled(&mut h);
        h.get_by_label("extreme.dng").click();
        h.step();
        wait_opened_photo(&mut h);
        h.update(|editor| {
            let layers = editor
                .document
                .project
                .source_mut(id)
                .unwrap()
                .adjustment_layers
                .as_mut()
                .unwrap();
            layers
                .edit(layers.records()[0].id, |layer| layer.photo.exposure = 0.)
                .unwrap();
        });
        h.step();
        super::workflow::wait_settled(&mut h);
        h.read(|editor| {
            crate::editor::tests::photograph(
                &editor.document.capture(),
                id,
                &editor.source_services.as_ref().unwrap().device.limits(),
            )
            .unwrap();
            assert!(
                !editor
                    .canvas_frame
                    .displayed
                    .as_ref()
                    .unwrap()
                    .view()
                    .capture()
                    .is_inspection(),
                "the same resolved source can display the edited positive"
            );
        });
    });
}
