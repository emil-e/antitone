use super::*;
use crate::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    geometry::SourcePoint,
    project::AdjustmentLayers,
};

fn local_records() -> AdjustmentLayers {
    let mut layers = AdjustmentLayers::default();
    for (id, name, enabled, exposure) in [
        (1, "Active", true, 0.5),
        (2, "Disabled", false, 1.),
        (49, "Identity", true, 0.),
    ] {
        layers
            .insert_above(
                None,
                crate::project::AdjustmentLayerRecord {
                    id: crate::project::AdjustmentLayerId(id),
                    name: name.into(),
                    adjustment: AdjustmentLayer {
                        mask: AdjustmentLayerCoverage::Linear {
                            start: SourcePoint([20., 20.]),
                            end: SourcePoint([500., 300.]),
                        },
                        grade: GradeSettings {
                            exposure,
                            ..Default::default()
                        },
                        enabled,
                        invert: false,
                        strength: 1.,
                    },
                },
            )
            .unwrap();
    }
    layers
}

fn proposal(document: &Document) -> roll_analysis::Proposal {
    roll_analysis::Proposal {
        negative: crate::processing::NegativeInput::from(crate::processing::Calibration {
            dmin: DVec3::new(0.8, 0.4, 0.2),
        }),
        baseline: document.project.input.film_baseline(),
        photos: vec![
            GradeSettings {
                exposure: 0.4,
                ..Default::default()
            };
            document.project.sources.len()
        ],
        frames: Vec::new(),
    }
}

#[test]
fn photo_initialization_replaces_only_analyzed_layers_and_retains_id_history() {
    let mut editor = state();
    let first = editor.document.view().id().unwrap();
    {
        let mut document = editor.document.fixture();
        document
            .project
            .source_mut(first)
            .unwrap()
            .adjustment_layers = Some(local_records());
        document.seed_fixture_ids(first);
        for (name, ordered) in [("offscreen.ARW", true), ("retired.ARW", false)] {
            let mut source = document.project.source(first).unwrap().clone();
            source.id = SourceId(0);
            source.path = name.into();
            let id = document.project.add_source(source).unwrap();
            if !ordered {
                document.project.remove_from_filmstrip(id).unwrap();
            }
        }
        let crate::processing::InputSettings::Film {
            noise_reduction, ..
        } = &mut document.project.input
        else {
            panic!("analysis fixture must be negative");
        };
        noise_reduction.chroma = 0.7;
    }
    editor.set_characteristic(crate::processing::Characteristic {
        gamma: 0.83,
        toe: 1.4,
        ..crate::processing::Characteristic::colour()
    });
    let document = editor.document.accepted();
    let before = document.project.clone();
    let mut analyzed = proposal(&document);
    analyzed.baseline.exposure = 0.5;
    analyzed.negative.set_gamma_balance(Balance {
        warmth: 0.21,
        tint: 0.,
    });
    let fitted = analyzed.negative;
    let candidate = proposed_document(&document, analyzed).unwrap();
    assert_eq!(editor.document.accepted().project, before);
    assert_eq!(candidate.project.input.film_baseline().exposure, 0.5);
    let negative = candidate.project.input.negative_input().unwrap();
    assert_eq!(negative.calibration, fitted.calibration);
    assert_eq!(negative.gamma_balance(), fitted.gamma_balance());
    assert_eq!(negative.characteristic.gamma, 0.83);
    assert_eq!(negative.characteristic.toe, 1.4);
    assert_eq!(
        candidate.project.input.noise_reduction().unwrap().chroma,
        0.7
    );
    for prior in &before.sources {
        let mut source = candidate.project.source(prior.id).unwrap().clone();
        if before.contains_source(prior.id) {
            assert_eq!(
                source.adjustment_layers.as_ref().unwrap().records()[0]
                    .adjustment
                    .grade,
                GradeSettings {
                    exposure: 0.4,
                    ..Default::default()
                }
            );
            let layers = source.adjustment_layers.as_ref().unwrap();
            assert_eq!(layers.records().len(), 1);
            assert_eq!(layers.records()[0].id.0, 50);
            assert_eq!(
                layers.records()[0].adjustment.mask,
                AdjustmentLayerCoverage::Global {}
            );
            assert_eq!(candidate.ids.next_layer(&source), 51);
            let layers = source.adjustment_layers.as_mut().unwrap();
            layers
                .edit(layers.records()[0].id, |layer| {
                    layer.grade = prior.adjustment_layers.as_ref().unwrap().records()[0]
                        .adjustment
                        .grade
                })
                .unwrap();
            source.adjustment_layers = prior.adjustment_layers.clone();
        }
        assert_eq!(&source, prior);
    }
    assert_eq!(
        candidate.project.source_ids().collect::<Vec<_>>(),
        before.source_ids().collect::<Vec<_>>()
    );
    serde_json::to_value(&candidate.project).unwrap();
    let mut malformed = proposal(&document);
    malformed.photos.pop();
    assert!(proposed_document(&document, malformed).is_err());
    assert_eq!(editor.document.accepted().project, before);
}

#[test]
fn history_updates_the_retained_reviews_photo_reset_consequence() {
    let editor = ready_state();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            let source = editor.document.view().id().unwrap();
            let mut edit = editor.edit_photo("Photo grade").unwrap();
            edit.update(|project| {
                let layers = project
                    .source_mut(source)
                    .unwrap()
                    .adjustment_layers
                    .as_mut()
                    .unwrap();
                layers
                    .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.75)
                    .unwrap();
            })
            .unwrap();
            editor.commit_project(edit).unwrap();
            review_tests::prepared(editor, cx);
            assert!(editor.analysis_replaces_photos());
            editor.restore_history(crate::editor::history::Direction::Undo, cx);
            assert!(editor.document.analysis_review().is_some());
            assert!(!editor.analysis_replaces_photos());
            editor.restore_history(crate::editor::history::Direction::Redo, cx);
            assert!(editor.document.analysis_review().is_some());
            assert!(editor.analysis_replaces_photos());
            assert!(editor.tool_presentation().unwrap().warning.is_some());
            editor.end_analysis_review(cx);
        });
    });
}

#[test]
fn any_local_record_adds_an_explicit_reset_warning_to_the_area_review() {
    for index in 0..3 {
        let editor = ready_state();
        crate::application::test_support::with_application(editor, |app| {
            let before = app.enter(|editor, cx| {
                let mut layers = AdjustmentLayers::default();
                layers
                    .insert_above(None, local_records().records()[index].clone())
                    .unwrap();
                let id = editor.document.view().id().unwrap();
                editor
                    .document
                    .fixture()
                    .project
                    .source_mut(id)
                    .unwrap()
                    .adjustment_layers = Some(layers);

                let before = editor.document.accepted().project.clone();
                review_tests::prepared(editor, cx);
                assert!(editor.analysis_replaces_photos(), "record {index}");
                before
            });
            let ctx = egui::Context::default();
            super::super::super::tests::app_frame(app, &ctx, vec![]);
            let labels = super::super::super::tests::app_frame(app, &ctx, vec![]);
            assert!(labels.iter().any(|(label, _)| label == "Tool warning"));
            assert!(labels.iter().any(|(label, _)| {
                label.contains("replaces your Photo edits and removes local layers and masks")
            }));
            app.enter(|editor, cx| {
                editor.end_analysis_review(cx);
                assert_eq!(editor.document.accepted().project, before);
                assert!(!editor.analysis_fitting());
            });
        });
    }
}

#[test]
fn retired_local_records_do_not_trigger_reset_but_removing_the_last_layer_does() {
    let editor = ready_state();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            let mut retired = editor.document.accepted().project.sources[0].clone();
            retired.id = SourceId(0);
            retired.path = "retired.ARW".into();
            retired.adjustment_layers = Some(local_records());
            let id = editor
                .document
                .fixture()
                .project
                .add_source(retired)
                .unwrap();
            editor
                .document
                .fixture()
                .project
                .remove_from_filmstrip(id)
                .unwrap();
            assert!(!editor.analysis_replaces_photos());
            let mut empty = local_records();
            empty.clear();
            editor.document.fixture().project.sources[0].adjustment_layers = Some(empty);
            let before = editor.document.accepted().project.clone();
            review_tests::prepared(editor, cx);
            assert!(editor.analysis_replaces_photos());
            editor.end_analysis_review(cx);
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

#[test]
fn local_removal_is_installed_only_with_a_successful_current_analysis_candidate() {
    for mode in 0..3 {
        let mut editor = state();
        let id = editor.document.view().id().unwrap();
        editor
            .document
            .fixture()
            .project
            .source_mut(id)
            .unwrap()
            .adjustment_layers = Some(local_records());
        editor.document.accepted().seed_fixture_ids(id);
        let selected = adjustment_layers::Target::Layer(crate::project::AdjustmentLayerId(2));
        editor.select_adjustment_layer(selected);
        assert_eq!(editor.adjustment_layer_target(), selected);
        let settings_before = editor.photo_settings();
        let before = editor.document.accepted().project.clone();
        let edit = editor.edit_project("Analyze roll").unwrap();
        let document = editor.document.accepted();
        let grade = Grade::from_proposal(&document, proposal(&document)).unwrap();
        let result = if mode == 0 {
            Err("sampling failed".into())
        } else {
            Ok(Some(Box::new(Outcome {
                grade,
                frames: 1,
                base_source: BaseSource::Rebate,
                balance_source: BalanceSource::PhotoVotes(1),
            })))
        };
        editor.accept_analysis(edit, result, mode == 1);
        if mode == 2 {
            let document = editor.document.accepted();
            let source = document
                .project
                .source(editor.document.view().id().unwrap())
                .unwrap();
            let layers = source.adjustment_layers.as_ref().unwrap();
            assert_eq!(layers.records().len(), 1);
            assert_eq!(layers.records()[0].id.0, 50);
            assert_eq!(
                layers.records()[0].adjustment.mask,
                AdjustmentLayerCoverage::Global {}
            );
            assert_eq!(document.ids.next_layer(source), 51);
            assert_eq!(
                editor.adjustment_layer_target(),
                adjustment_layers::Target::Layer(crate::project::AdjustmentLayerId(50))
            );
        } else {
            assert_eq!(editor.document.accepted().project, before);
            assert_eq!(editor.photo_settings(), settings_before);
            assert_eq!(editor.adjustment_layer_target(), selected);
        }
    }
}
