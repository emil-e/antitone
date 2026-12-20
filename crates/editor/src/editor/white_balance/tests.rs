use super::measurement::testing;
use super::*;
use crate::processing::FilmBaseline;
use crate::{editor::PickerCase, raw::Rect};
use glam::DVec3;
use std::time::Duration;

#[test]
fn film_balance_publishes_to_the_live_photograph_without_a_workspace() {
    use crate::editor::{document::Document, editing::session::Editing, history::Direction};
    let mut document = Document::default();
    let id = document
        .register_with_development(
            crate::project::Source::new("negative.dng".into()),
            [0, 0, 900, 600],
            [1.; 4],
        )
        .unwrap();
    let editing = Editing::new(document).unwrap();
    let reader = editing.reader();
    let writer = editing.writer();
    let balance = Balance {
        warmth: 0.15,
        tint: -0.08,
    };
    let mut drag = writer.edit("Exposure").unwrap();
    for exposure in [0.25, 0.75] {
        drag.update(|project| project.input.film_baseline_mut().unwrap().exposure = exposure)
            .unwrap();
        assert_eq!(reader.photograph(id).unwrap().baseline.exposure, exposure);
        assert_eq!(
            reader
                .accepted()
                .unwrap()
                .image_recipe(id)
                .unwrap()
                .baseline
                .exposure,
            0.
        );
    }
    assert!(set_film_white_balance(&writer, balance).is_err());
    writer.commit(drag).unwrap();
    set_film_white_balance(&writer, balance).unwrap();
    let graded = reader.photograph(id).unwrap();
    assert_eq!(graded.baseline.wb, balance);
    assert_eq!(graded.baseline.exposure, 0.75);

    editing.restore(Direction::Undo).unwrap().unwrap();
    let previous = reader.photograph(id).unwrap();
    assert_eq!(previous.baseline.wb, Balance::default());
    assert_eq!(previous.baseline.exposure, 0.75);
    editing.restore(Direction::Undo).unwrap().unwrap();
    assert_eq!(reader.photograph(id).unwrap().baseline.exposure, 0.);
    assert!(editing.restore(Direction::Undo).unwrap().is_none());
    drop(editing);
    assert!(set_film_white_balance(&writer, balance).is_err());
}

fn warm_layer() -> crate::adjustment_layers::AdjustmentLayer {
    crate::adjustment_layers::AdjustmentLayer::global(GradeSettings {
        wb: Balance {
            warmth: 0.35,
            tint: 0.2,
        },
        ..Default::default()
    })
}

#[test]
fn film_wb_feature_measures_before_its_existing_balance_and_adjustment_layers() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    let mut editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
    editor.set_dmin(Some(DVec3::splat(0.25)));
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .wb = Balance {
        warmth: 0.3,
        tint: -0.2,
    };
    editor.set_test_photo_settings(|photo| {
        photo.wb = Balance {
            warmth: -0.4,
            tint: 0.2,
        }
    });
    let area = editor.document.visit.source.ready.as_ref().unwrap().area();
    let region = crate::coverage::Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    });
    let context = editor.source_context().unwrap();
    let working = crate::scan::ImageSource::new(
        &context.source,
        editor.input(),
        context.reference.as_ref().map(|reference| reference.ev()),
        None,
    )
    .unwrap()
    .sample([area.x + 16, area.y + 16])
    .unwrap();
    assert!((working - DVec3::splat(working.y)).abs().max_element() > 0.001);
    let expected = query::baseline(
        measurement::query_gpu(editor.gpu.as_ref()).unwrap(),
        &editor
            .document
            .visit
            .source
            .ready
            .as_ref()
            .unwrap()
            .developed,
        editor
            .document
            .visit
            .source
            .ready
            .as_ref()
            .unwrap()
            .reference
            .as_ref(),
        None,
        region,
        film_wb_input(&editor).unwrap(),
        &|| false,
    )
    .unwrap();
    let neutral = crate::color::film_wb_matrix(expected) * working;
    assert!((neutral - DVec3::splat(neutral.y)).abs().max_element() / neutral.y < 2e-6);
    editor
        .edit_adjustment_layers(|layers| {
            layers.add("Warm downstream".into(), warm_layer())?;
            Ok(())
        })
        .unwrap();
    let input = editor.document.accepted().project.input.clone();
    let photo = editor.photo_settings();
    assert_ne!(
        expected,
        editor.document.accepted().project.input.film_baseline().wb
    );
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::FilmWb, cx));
        app.pump();
        app.enter(|editor, cx| {
            editor.set_test_pick_region(Some(region));
            editor.apply_pick(cx);
        });
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.interaction_blocked()
        });
        app.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                expected
            );
            let mut expected_input = input.clone();
            expected_input.film_baseline_mut().unwrap().wb = expected;
            assert_eq!(editor.document.accepted().project.input, expected_input);
            assert_eq!(editor.photo_settings(), photo);
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                Some("Calibration pick")
            );
            assert!(editor.test_pick().is_none());
        });
    });
}

#[test]
fn layer_white_balance_pick_captures_only_preceding_layers_and_fits_a_replacement() {
    use crate::{adjustment_layers::AdjustmentLayer, project::AdjustmentLayers};
    let mut editor = crate::editor::tests::accepted_input(
        crate::editor::tests::authored_fixture(&["patches.dng"]),
        crate::processing::InputSettings::Digital {},
    );
    let source = editor.document.visit.current_source.unwrap();
    let upstream = Balance {
        warmth: 0.2,
        tint: -0.1,
    };
    let mut layers = AdjustmentLayers::with_global(GradeSettings {
        wb: upstream,
        exposure: 1.,
        ..GradeSettings::default()
    })
    .unwrap();
    let selected = layers
        .add(
            "Selected".into(),
            AdjustmentLayer::global(GradeSettings {
                wb: Balance {
                    warmth: 0.4,
                    tint: 0.3,
                },
                exposure: 0.5,
                ..GradeSettings::default()
            }),
        )
        .unwrap();
    layers.add("Warm downstream".into(), warm_layer()).unwrap();
    editor.document.fixture().project.grade.wb = Balance {
        warmth: -0.5,
        tint: 0.3,
    };
    editor
        .document
        .fixture()
        .project
        .source_mut(source)
        .unwrap()
        .adjustment_layers = Some(layers);
    editor.select_adjustment_layer(crate::editor::adjustment_layers::Target::Layer(selected));
    let ready = editor.document.visit.source.ready.as_ref().unwrap();
    let region = Coverage::rectangle(Rect {
        x: ready.area().x + ready.area().width / 3,
        y: ready.area().y + ready.area().height / 3,
        width: ready.area().width / 3,
        height: ready.area().height / 3,
    });
    let captured = LayerInput::capture(&editor).unwrap();
    let captured_image = editor.source_context().unwrap();
    let camera_mean =
        crate::sampling::camera::reference_coverage(&ready.developed, None, region).unwrap();
    let (input, camera_to_working) = captured.recipe.neutral.processing_transform().unwrap();
    assert_eq!(input, crate::processing::InputInterpretation::Digital);
    let working_mean = camera_to_working * camera_mean;
    editor
        .edit_adjustment_layers(|layers| {
            layers
                .edit(layers.records()[0].id, |layer| {
                    layer.grade.wb = Balance::default()
                })
                .unwrap();
            Ok(())
        })
        .unwrap();
    let actual = captured
        .measure(
            &captured_image.source,
            captured_image.reference.as_ref(),
            None,
            region,
            measurement::query_gpu(editor.gpu.as_ref()).unwrap(),
            &|| false,
        )
        .unwrap();
    let upstream_light = crate::color::wb_matrix(upstream).unwrap() * working_mean;
    let neutral = crate::color::wb_matrix(actual).unwrap() * upstream_light;
    let chroma =
        |rgb: DVec3| (rgb - DVec3::splat(rgb.y)).abs().max_element() / rgb.abs().max_element();
    assert!(
        chroma(upstream_light) > 0.01,
        "the fixture must need correction"
    );
    assert!(
        chroma(neutral) < 2e-6,
        "{actual:?} did not neutralize the captured upstream light: {neutral:?}"
    );
    set_layer(&mut editor, actual, (source, Target::Layer(selected))).unwrap();
    assert_eq!(editor.photo_settings().wb, actual);
}

#[test]
fn masked_and_partial_layer_wb_picks_neutralize_the_captured_patch_before_own_creative_controls() {
    use crate::{
        adjustment_layers::AdjustmentLayerCoverage, geometry::SourcePoint,
        project::AdjustmentLayers,
    };
    let mut editor = crate::editor::tests::accepted_input(
        crate::editor::tests::authored_fixture(&["patches.dng"]),
        InputSettings::Digital {},
    );
    let source = editor.document.visit.current_source.unwrap();
    let ready = editor.document.visit.source.ready.as_ref().unwrap();
    let developed = ready.developed.clone();
    let patch = Rect {
        x: ready.area().x + ready.area().width / 3,
        y: ready.area().y + ready.area().height / 3,
        width: ready.area().width / 3,
        height: ready.area().height / 3,
    };
    let center = [
        f64::from(patch.x) + f64::from(patch.width) / 2.,
        f64::from(patch.y) + f64::from(patch.height) / 2.,
    ];
    for (mask, invert, strength) in [
        (AdjustmentLayerCoverage::Global {}, false, 0.45),
        (
            AdjustmentLayerCoverage::Linear {
                start: SourcePoint([f64::from(patch.x), center[1]]),
                end: SourcePoint([f64::from(patch.x + patch.width), center[1]]),
            },
            true,
            0.7,
        ),
        (
            AdjustmentLayerCoverage::Radial {
                center: SourcePoint(center),
                radii: [f64::from(patch.width), f64::from(patch.height)],
                angle: 0.3,
                feather: 1.,
            },
            false,
            0.65,
        ),
    ] {
        let selected = AdjustmentLayer {
            mask,
            invert,
            strength,
            enabled: true,
            grade: GradeSettings {
                exposure: 0.5,
                wb: Balance {
                    warmth: 0.8,
                    tint: -0.7,
                },
                tone: crate::grade::ToneSettings {
                    contrast: 1.5,
                    shadows: 1.,
                    highlights: -0.75,
                    ..Default::default()
                },
                saturation: crate::grade::SaturationSettings {
                    amount: 1.8,
                    vibrance: 0.9,
                },
            },
        };
        let mut layers = AdjustmentLayers::default();
        let id = layers.add("Selected".into(), selected).unwrap();
        layers
            .add(
                "Finishing".into(),
                AdjustmentLayer::global(GradeSettings {
                    wb: Balance {
                        warmth: -0.5,
                        tint: 0.4,
                    },
                    ..Default::default()
                }),
            )
            .unwrap();
        editor
            .document
            .fixture()
            .project
            .source_mut(source)
            .unwrap()
            .adjustment_layers = Some(layers);
        editor.select_adjustment_layer(crate::editor::adjustment_layers::Target::Layer(id));
        let balance = LayerInput::capture(&editor)
            .unwrap()
            .measure(
                &editor
                    .document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed,
                editor
                    .document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .reference
                    .as_ref(),
                None,
                Coverage::rectangle(patch),
                measurement::query_gpu(editor.gpu.as_ref()).unwrap(),
                &|| false,
            )
            .unwrap();
        let mut measured = selected;
        measured.grade.wb = balance;
        measured.grade.tone = Default::default();
        measured.grade.saturation = Default::default();
        let pipeline = crate::adjustment_layers::AdjustmentLayerPipeline::new(
            InputSettings::Digital {},
            editor.document.accepted().project.input.film_baseline(),
            GradingSnapshot::new(vec![measured]).unwrap(),
            developed.camera_to_ap1(),
        )
        .unwrap();
        let scan = developed.clone();
        let mut rgb = DVec3::ZERO;
        for y in patch.y..patch.y + patch.height {
            for x in patch.x..patch.x + patch.width {
                rgb += pipeline
                    .apply(scan.pixel(x, y).unwrap(), [x, y])
                    .unwrap()
                    .rgb;
            }
        }
        rgb /= f64::from(patch.width * patch.height);
        assert!(
            (rgb - DVec3::splat(rgb.y)).abs().max_element() / rgb.abs().max_element() < 2e-6,
            "{mask:?}, {balance:?}: {rgb:?}"
        );
    }
}

#[test]
fn wb_target_is_locked_while_open_and_cancel_allows_a_new_layer_pick_without_old_publication() {
    use crate::{adjustment_layers::AdjustmentLayer, editor::adjustment_layers::Target};
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    let mut editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
    editor = crate::editor::tests::accepted_input(editor, InputSettings::Digital {});
    editor
        .edit_adjustment_layers(|layers| {
            layers.add(
                "Other".into(),
                AdjustmentLayer::global(GradeSettings {
                    wb: Balance {
                        warmth: 0.4,
                        tint: -0.2,
                    },
                    ..Default::default()
                }),
            )?;
            Ok(())
        })
        .unwrap();
    let source = editor.document.visit.current_source.unwrap();
    let document = editor.document.accepted();
    let layers = document
        .project
        .source(source)
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
        .records();
    let first = layers[0].id;
    let second = layers.last().unwrap().id;
    assert_ne!(first, second);
    let first_adjustment = layers[0].adjustment;
    editor.select_adjustment_layer(Target::Layer(first));
    let before = editor.document.accepted().project.clone();
    let undo = editor
        .history_label(crate::editor::history::Direction::Undo)
        .map(str::to_owned);
    let area = editor.document.visit.source.ready.as_ref().unwrap().area();
    let region = Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    });
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            editor.begin_test_picker(PickerCase::Wb, cx);
        });
        app.pump();
        app.update(|editor| {
            assert_eq!(editor.test_pick(), Some(LAYER));
            editor.select_adjustment_layer(Target::Layer(second));
            assert_eq!(editor.adjustment_layer_target(), Target::Layer(first));
            editor.end_tool();
            editor.select_adjustment_layer(Target::Layer(second));
            assert_eq!(editor.adjustment_layer_target(), Target::Layer(second));
        });
        app.pump();
        app.read(|editor| {
            assert!(editor.test_pick().is_none() && !editor.interaction_blocked());
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                undo.as_deref()
            );
        });
        let expected = app.read(|editor| {
            LayerInput::capture(editor)
                .unwrap()
                .measure(
                    &editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .unwrap()
                        .developed,
                    editor
                        .document
                        .visit
                        .source
                        .ready
                        .as_ref()
                        .unwrap()
                        .reference
                        .as_ref(),
                    None,
                    region,
                    measurement::query_gpu(editor.gpu.as_ref()).unwrap(),
                    &|| false,
                )
                .unwrap()
        });
        assert_ne!(expected, app.read(|editor| editor.photo_settings().wb));
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Wb, cx));
        app.pump();
        app.enter(|editor, cx| {
            editor.set_test_pick_region(Some(region));
            editor.apply_pick(cx);
        });
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.interaction_blocked()
        });
        app.read(|editor| {
            assert_eq!(editor.adjustment_layer_target(), Target::Layer(second));
            assert_eq!(editor.photo_settings().wb, expected);
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .source(source)
                    .unwrap()
                    .adjustment_layers
                    .as_ref()
                    .unwrap()
                    .records()[0]
                    .adjustment,
                first_adjustment
            );
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                Some("Calibration pick")
            );
        });
    });
}

#[test]
fn a_completed_wb_result_applies_to_its_captured_layer_after_selection_changes() {
    use crate::{adjustment_layers::AdjustmentLayer, editor::adjustment_layers::Target};
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    let mut editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
    editor = crate::editor::tests::accepted_input(editor, InputSettings::Digital {});
    let source = editor.document.visit.current_source.unwrap();
    let first = editor
        .document
        .accepted()
        .project
        .source(source)
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
        .records()[0]
        .id;
    let other = GradeSettings {
        exposure: 0.5,
        wb: Balance {
            warmth: 0.4,
            tint: -0.2,
        },
        ..Default::default()
    };
    let second = editor
        .document
        .fixture()
        .project
        .source_mut(source)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap()
        .add("Other".into(), AdjustmentLayer::global(other))
        .unwrap();
    editor.select_adjustment_layer(Target::Layer(first));
    let target = (source, Target::Layer(first));
    let image = editor.source_context().unwrap();
    let area = image.source.area();
    let region = Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    });
    let input = LayerInput::capture(&editor).unwrap();
    let gpu = editor.gpu.clone().unwrap();
    let before = editor.photo_settings().wb;
    crate::application::test_support::with_application(editor, |app| {
        let reading = app
            .access()
            .spawn(move |cx| async move {
                let region = picking::pick(&cx, LAYER).await?;
                let (ui, gate) = cx.read(|editor| {
                    (
                        editor.context(&cx),
                        editor.document.visit.measurement_gate.clone(),
                    )
                });
                measurement::run(&ui, LAYER.label, async move {
                    measurement::query(gate, move |cancelled| {
                        input.measure(
                            &image.source,
                            image.reference.as_ref(),
                            None,
                            region,
                            measurement::query_gpu(Some(&gpu)).unwrap(),
                            &|| cancelled.is_cancelled(),
                        )
                    })
                    .await
                })
                .await
            })
            .unwrap();
        app.pump();
        app.enter(|editor, cx| {
            editor.set_test_pick_region(Some(region));
            editor.apply_pick(cx);
        });
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.picking() && reading.is_finished()
        });
        app.update(|editor| {
            editor.select_adjustment_layer(Target::Layer(second));
            assert_eq!(editor.adjustment_layer_target(), Target::Layer(second));
        });
        let value = reading.get().copied().flatten().unwrap();
        assert_ne!(value, before);
        app.update(|editor| set_layer(editor, value, target).unwrap());
        app.read(|editor| {
            assert_eq!(editor.adjustment_layer_target(), Target::Layer(second));
            assert_eq!(editor.photo_settings(), other);
            let document = editor.document.accepted();
            let layers = document
                .project
                .source(source)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records();
            assert_eq!(
                layers
                    .iter()
                    .find(|layer| layer.id == first)
                    .unwrap()
                    .adjustment
                    .grade
                    .wb,
                value
            );
            assert_eq!(
                layers
                    .iter()
                    .find(|layer| layer.id == second)
                    .unwrap()
                    .adjustment
                    .grade,
                other
            );
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                Some("Calibration pick")
            );
        });
    });
}

#[test]
fn layer_selection_is_locked_during_wb_measurement_and_unlocked_after_completion() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    let mut editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    editor = crate::editor::tests::accepted_input(editor, InputSettings::Digital {});
    let source = editor.document.visit.current_source.unwrap();
    let first = editor
        .document
        .accepted()
        .project
        .source(source)
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
        .records()[0]
        .id;
    let second_settings = GradeSettings {
        exposure: 0.5,
        ..Default::default()
    };
    let second = editor
        .document
        .fixture()
        .project
        .source_mut(source)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap()
        .add("Other".into(), AdjustmentLayer::global(second_settings))
        .unwrap();
    editor.select_adjustment_layer(crate::editor::adjustment_layers::Target::Layer(first));
    let area = editor.document.visit.source.ready.as_ref().unwrap().area();
    let region = Coverage::rectangle(Rect {
        x: area.x + 8,
        y: area.y + 8,
        width: 32,
        height: 32,
    });
    let balance = LayerInput::capture(&editor)
        .unwrap()
        .measure(
            &editor
                .document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .developed,
            editor
                .document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .reference
                .as_ref(),
            None,
            region,
            measurement::query_gpu(editor.gpu.as_ref()).unwrap(),
            &|| false,
        )
        .unwrap();
    assert_ne!(balance, editor.photo_settings().wb);
    let gate = testing::Gate::install(&mut editor);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| editor.begin_test_picker(PickerCase::Wb, cx));
        app.pump();
        app.enter(|editor, cx| {
            editor.set_test_pick_region(Some(region));
            editor.apply_pick(cx);
        });
        let call = gate.next(app);
        app.update(|editor| {
            editor.select_layer_from_list(crate::editor::adjustment_layers::Target::Layer(second));
            assert_eq!(
                editor.adjustment_layer_target(),
                crate::editor::adjustment_layers::Target::Layer(first)
            );
            assert!(editor.measurement_pending());
            assert!(!editor.picking());
        });
        call.run();
        app.run_until(Duration::from_secs(5), |editor| {
            !editor.interaction_blocked()
        });
        app.read(|editor| {
            assert!(!editor.measurement_pending());
            assert!(editor.test_pick().is_none());
            let document = editor.document.accepted();
            let layers = document
                .project
                .source(source)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records();
            assert_eq!(
                layers
                    .iter()
                    .find(|l| l.id == first)
                    .unwrap()
                    .adjustment
                    .grade
                    .wb,
                balance
            );
            assert_eq!(
                layers
                    .iter()
                    .find(|l| l.id == second)
                    .unwrap()
                    .adjustment
                    .grade,
                second_settings
            );
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                Some("Calibration pick")
            );
        });
        app.update(|editor| {
            editor.select_layer_from_list(crate::editor::adjustment_layers::Target::Layer(second));
            assert_eq!(
                editor.adjustment_layer_target(),
                crate::editor::adjustment_layers::Target::Layer(second)
            );
        });
    });
}

#[test]
fn completed_wb_measurement_cannot_publish_after_cancellation_photo_or_document_retirement() {
    #[derive(Clone, Copy)]
    enum Replacement {
        Crop,
        Photo,
        Document,
    }
    for replacement in [Replacement::Crop, Replacement::Photo, Replacement::Document] {
        let first = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
        let second = crate::raw_fixture::bayer_dng_with_rgb([500, 300, 400]);
        let mut editor = crate::editor::tests::authored_fixture(&[
            first.path().to_str().unwrap(),
            second.path().to_str().unwrap(),
        ]);
        editor = crate::editor::tests::accepted_input(editor, InputSettings::Digital {});

        let area = editor.selected_area().unwrap();
        let region = Coverage::rectangle(Rect {
            x: area.x + 8,
            y: area.y + 8,
            width: 32,
            height: 32,
        });
        let would_apply = LayerInput::capture(&editor)
            .unwrap()
            .measure(
                &editor
                    .document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .developed,
                editor
                    .document
                    .visit
                    .source
                    .ready
                    .as_ref()
                    .unwrap()
                    .reference
                    .as_ref(),
                None,
                region,
                measurement::query_gpu(editor.gpu.as_ref()).unwrap(),
                &|| false,
            )
            .unwrap();
        assert_ne!(would_apply, editor.photo_settings().wb);
        let gate = testing::Gate::after_work();
        editor.document.visit.measurement_gate = Some(gate.clone());
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                editor.begin_test_picker(crate::editor::PickerCase::Wb, cx);
            });
            app.pump();
            app.enter(|editor, cx| {
                editor.set_test_pick_region(Some(region));
                editor.apply_pick(cx);
            });
            let worker = gate.next(app);
            app.enter(|editor, cx| match replacement {
                Replacement::Crop => editor.activities.view().unwrap().request_cancel(),
                Replacement::Photo => {
                    editor.browse_photo(editor.document.accepted().project.sources[1].id, cx)
                }
                Replacement::Document => {
                    editor.document = crate::editor::document::Document::default().into()
                }
            });
            app.pump();
            assert!(worker.cancelled.is_cancelled());
            if matches!(replacement, Replacement::Crop) {
                app.update(Editor::begin_crop);
                app.read(|editor| assert!(editor.cropping()));
            }
            app.run_until(Duration::from_secs(10), |editor| {
                !editor.document.visit.source.pending()
            });
            let accepted = app.read(|editor| {
                (
                    editor.document.accepted().project.clone(),
                    editor
                        .history_label(crate::editor::history::Direction::Undo)
                        .map(str::to_owned),
                    editor.status.get(),
                )
            });
            let completed = worker.completed.clone();
            worker.run();
            completed.wait(app);
            app.pump();
            app.read(|editor| {
                assert_eq!(editor.document.accepted().project, accepted.0);
                assert_eq!(
                    editor.history_label(crate::editor::history::Direction::Undo),
                    accepted.1.as_deref()
                );
                assert_eq!(editor.status.get(), accepted.2);
                assert!(editor.test_pick().is_none());
                if matches!(replacement, Replacement::Crop) {
                    assert!(editor.cropping());
                }
            });
        });
    }
}

#[test]
fn photo_wb_pick_uses_its_captured_baseline_before_upstream_contrast() {
    use crate::exposure_reference::{ReferenceExposure, StartingExposure};
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    let mut editor = crate::editor::tests::authored_fixture(&[file.path().to_str().unwrap()]);
    let id = editor.document.visit.current_source.unwrap();
    let baseline = ReferenceExposure::Matched(StartingExposure {
        ev: 2.75,
        samples: 1024,
        spread: 0.,
    });
    editor
        .document
        .accepted()
        .exposure_slot(id)
        .set(baseline.clone())
        .unwrap();
    editor = crate::editor::tests::accepted_input(editor, InputSettings::Digital {});
    let ready = editor.document.visit.source.ready.as_ref().unwrap();
    let scan = ready.developed.clone();
    let scan_reference = Some(baseline);
    let patch = Rect {
        x: scan.area().x + 8,
        y: scan.area().y + 8,
        width: 32,
        height: 32,
    };
    // Near the ACEScc foot, losing the baseline changes chromaticity. Pure-log
    // contrast commutes with exposure scaling and cannot distinguish that error.
    let mut layers = crate::project::AdjustmentLayers::with_global(GradeSettings {
        exposure: -12.,
        tone: crate::grade::ToneSettings {
            contrast: 0.6,
            ..Default::default()
        },
        ..Default::default()
    })
    .unwrap();
    let upstream = layers.records()[0].adjustment;
    let selected = layers
        .add(
            "WB target".into(),
            AdjustmentLayer::global(Default::default()),
        )
        .unwrap();
    editor
        .document
        .fixture()
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers = Some(layers);
    editor.select_adjustment_layer(crate::editor::adjustment_layers::Target::Layer(selected));

    let expected_signature = crate::scan::ImageSource::new(
        &scan,
        InputSettings::Digital {},
        scan_reference.as_ref().map(|reference| reference.ev()),
        None,
    )
    .unwrap()
    .gpu_program()
    .unwrap();
    assert_eq!(
        editor.neutral_source_signature().unwrap(),
        expected_signature
    );
    let captured = LayerInput::capture(&editor).unwrap();
    let captured_image = editor.source_context().unwrap();
    let zero_image = editor.source_context().unwrap().source;
    let mut control = LayerInput::capture(&editor).unwrap();
    control.recipe.neutral.reference = Some(ReferenceExposure::Unavailable(
        crate::exposure_reference::UnavailableReference::NoUsablePreview,
    ));
    let control = control
        .measure(
            &zero_image,
            None,
            None,
            Coverage::rectangle(patch),
            measurement::query_gpu(editor.gpu.as_ref()).unwrap(),
            &|| false,
        )
        .unwrap();
    editor
        .document
        .visit
        .source
        .ready
        .as_mut()
        .unwrap()
        .reference = None;
    let balance = captured
        .measure(
            &captured_image.source,
            captured_image.reference.as_ref(),
            None,
            Coverage::rectangle(patch),
            measurement::query_gpu(editor.gpu.as_ref()).unwrap(),
            &|| false,
        )
        .unwrap();

    let rendered = |balance| {
        let target = AdjustmentLayer::global(GradeSettings {
            wb: balance,
            ..Default::default()
        });
        let pipeline = crate::adjustment_layers::AdjustmentLayerPipeline::new(
            InputSettings::Digital {},
            FilmBaseline::default(),
            GradingSnapshot::new(vec![upstream, target]).unwrap(),
            scan.camera_to_ap1() * 2.75_f64.exp2(),
        )
        .unwrap();
        let mut mean = DVec3::ZERO;
        for y in patch.y..patch.y + patch.height {
            for x in patch.x..patch.x + patch.width {
                mean += pipeline
                    .apply(scan.pixel(x, y).unwrap(), [x, y])
                    .unwrap()
                    .rgb;
            }
        }
        mean / f64::from(patch.width * patch.height)
    };
    let correct = rendered(balance);
    let wrong = rendered(control);
    let chroma =
        |rgb: DVec3| (rgb - DVec3::splat(rgb.y)).abs().max_element() / rgb.abs().max_element();
    assert!(
        chroma(wrong) > 1e-3,
        "control must distinguish the lost baseline: {wrong:?}"
    );
    assert!(
        chroma(correct) < 2e-6,
        "captured pick must neutralize the displayed patch: {correct:?}"
    );
}
