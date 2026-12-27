use super::*;
use crate::adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage};
use crate::geometry::SourcePoint;

fn author_supported_controls(editor: &mut Editor) {
    editor
        .document
        .interpretation
        .negative
        .film_baseline_control(
            &editor.test_pass(),
            ui::ControlResponse::action(egui::Id::new("authoring-exposure"), true),
            |roll| roll.exposure = 1.25,
        );
    assert_eq!(
        editor
            .document
            .accepted()
            .project
            .input
            .film_baseline()
            .exposure,
        1.25,
        "{}",
        editor.status
    );
    editor.document.interpretation.negative.gamma_control(
        &editor.test_pass(),
        ui::ControlResponse::action(egui::Id::new("authoring-gamma"), true),
        |gamma, _| *gamma = 0.9,
    );
    assert_eq!(editor.input().gamma(), 0.9, "{}", editor.status);

    editor.document.interpretation.negative.response_control(
        &editor.test_pass(),
        ui::ControlResponse::action(egui::Id::new("authoring-response"), true),
        |response| response.toe = 1.1,
    );
    assert_eq!(editor.characteristic().toe, 1.1, "{}", editor.status);
    let balance = Balance {
        warmth: 0.15,
        tint: -0.08,
    };
    white_balance::set_film_white_balance(&editor.document.editing.writer(), balance).unwrap();
    assert_eq!(
        editor.document.accepted().project.input.film_baseline().wb,
        balance
    );

    editor.photo_control(
        ui::ControlResponse::action(egui::Id::new("layer-authoring"), true),
        |layer| layer.grade.exposure = 0.75,
    );
    assert_eq!(editor.photo_settings().exposure, 0.75, "{}", editor.status);
    editor
        .edit_adjustment_layers(|layers| {
            layers.add(
                "Independent".into(),
                AdjustmentLayer::global(Default::default()),
            )?;
            Ok(())
        })
        .unwrap();
    let target = (
        editor.document.view().id().unwrap(),
        editor.adjustment_layer_target(),
    );
    white_balance::set_layer(editor, balance, target).unwrap();
    assert_eq!(editor.photo_settings().wb, balance);

    let accepted = editor.document.accepted().project.clone();
    editor.photo_control(
        ui::ControlResponse::action(egui::Id::new("invalid-layer"), true),
        |layer| layer.grade.tone.contrast = f64::NAN,
    );
    assert_eq!(editor.document.accepted().project, accepted);
}

#[test]
fn authoring_supported_controls_does_not_require_valid_film_base() {
    pollster::block_on(async {
        for missing in [true, false] {
            let (mut editor, _, _) = processing::tests::fixture().await;
            if let InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { dmin, .. },
                ..
            } = &mut editor.document.fixture().project.input
            {
                *dmin = if missing { None } else { Some(DVec3::ZERO) };
            }
            crate::application::test_support::with_application(editor, |app| {
                app.enter(|editor, cx| {
                    author_supported_controls(editor);
                    assert!(editor.prepared_positive_recipe().is_err());
                    let accepted = editor.document.accepted().project.clone();
                    editor.restore_history(history::Direction::Undo, cx);
                    assert_ne!(editor.document.accepted().project, accepted);
                    editor.restore_history(history::Direction::Redo, cx);
                    assert_eq!(editor.document.accepted().project, accepted);
                });
            });
        }
    });
}

#[test]
fn authoring_does_not_change_an_unrepresentable_mask_until_explicitly_removed() {
    pollster::block_on(async {
        for offscreen in [true, false] {
            let (mut editor, device, _) = processing::tests::fixture().await;
            let current = editor.document.view().id().unwrap();
            let source = if offscreen {
                let mut document = editor.document.fixture();
                let mut other = document.project.source(current).unwrap().clone();
                let development = document.known_development(current).unwrap();
                other.id = SourceId(0);
                other.path = "offscreen-authoring.ARW".into();
                document.register_resolved(other, development).unwrap()
            } else {
                current
            };
            let layer = editor
                .document
                .fixture()
                .project
                .source_mut(source)
                .unwrap()
                .adjustment_layers
                .as_mut()
                .unwrap()
                .add(
                    "Tiny mask".into(),
                    AdjustmentLayer {
                        mask: AdjustmentLayerCoverage::Radial {
                            center: SourcePoint([121., 74.]),
                            radii: [f64::MIN_POSITIVE, 1.],
                            angle: 0.,
                            feather: 0.5,
                        },
                        ..AdjustmentLayer::global(GradeSettings {
                            exposure: 1.,
                            ..Default::default()
                        })
                    },
                )
                .unwrap();
            let accepted = editor.document.accepted();
            let (_, grading) = processing::source_stages(
                Some(&device),
                editor.input(),
                accepted.project.input.film_baseline(),
                accepted.project.source(source).unwrap(),
                accepted.fixture_area(current),
            )
            .unwrap();
            let mask = grading.snapshot().layers().last().unwrap().mask;
            crate::application::test_support::with_application(editor, |app| {
                app.update(|editor| {
                    author_supported_controls(editor);
                    let accepted = editor.document.accepted();
                    let layers = accepted
                        .project
                        .source(source)
                        .unwrap()
                        .adjustment_layers
                        .as_ref()
                        .unwrap();
                    assert_eq!(
                        layers
                            .records()
                            .iter()
                            .find(|record| record.id == layer)
                            .unwrap()
                            .adjustment
                            .mask,
                        mask
                    );
                    if !offscreen {
                        editor
                            .edit_adjustment_layers(|layers| layers.remove(layer))
                            .unwrap();
                    }
                    editor.prepared_positive_recipe().unwrap();
                });
            });
        }
    });
}
