use super::*;
use crate::adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage};
use crate::geometry::SourcePoint;

fn author_supported_controls(editor: &mut Editor, cx: &UiContext<'_, Editor>) {
    editor.roll_grade_control(
        ui::ControlResponse::action(egui::Id::new("authoring-exposure"), true),
        |roll| roll.exposure = 1.25,
    );
    assert_eq!(
        editor.document.project.roll.exposure, 1.25,
        "{}",
        editor.status
    );
    // Exercise direct grade authoring, not the optional reference measurement.
    editor.toggle_gamma_pivot();
    editor.gamma_control(
        ui::ControlResponse::action(egui::Id::new("authoring-gamma"), true),
        cx,
        |gamma, _| *gamma = 0.9,
    );
    assert_eq!(editor.input().gamma(), 0.9, "{}", editor.status);

    editor.response_control(
        ui::ControlResponse::action(egui::Id::new("authoring-response"), true),
        |response| response.toe = 1.1,
    );
    assert_eq!(editor.response().toe, 1.1, "{}", editor.status);
    let balance = Balance {
        warmth: 0.15,
        tint: -0.08,
    };
    white_balance::set_roll(editor, balance).unwrap();
    assert_eq!(editor.document.project.roll.wb, balance);

    editor.photo_control(
        ui::ControlResponse::action(egui::Id::new("layer-authoring"), true),
        |layer| layer.photo.exposure = 0.75,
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
        editor.document.visit.current_source.unwrap(),
        editor.adjustment_layer_target(),
    );
    white_balance::set_layer(editor, balance, target).unwrap();
    assert_eq!(editor.photo_settings().wb, balance);

    let accepted = editor.document.state.project.clone();
    editor.photo_control(
        ui::ControlResponse::action(egui::Id::new("invalid-layer"), true),
        |layer| layer.photo.contrast = f64::NAN,
    );
    assert_eq!(editor.document.state.project, accepted);
}

#[test]
fn authoring_supported_controls_does_not_require_complete_or_compatible_calibration() {
    pollster::block_on(async {
        for missing in [true, false] {
            let (mut editor, _, _) = processing::tests::fixture().await;
            if let InputSettings::Film {
                interpretation: crate::processing::FilmInterpretation::Negative { dmin, dmax, .. },
                ..
            } = &mut editor.document.project.input
            {
                *dmax = if missing { None } else { *dmin };
            }
            crate::application::test_support::with_application(editor, |app| {
                app.enter(|editor, cx| {
                    author_supported_controls(editor, cx);
                    assert!(
                        editor
                            .prepared_positive_recipe(
                                editor.input(),
                                editor.document.project.roll,
                                editor.photo_settings()
                            )
                            .is_err()
                    );
                    let accepted = editor.document.state.project.clone();
                    editor.restore_history(history::Direction::Undo, cx);
                    assert_ne!(editor.document.state.project, accepted);
                    editor.restore_history(history::Direction::Redo, cx);
                    assert_eq!(editor.document.state.project, accepted);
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
            let current = editor.document.visit.current_source.unwrap();
            let source = if offscreen {
                let mut other = editor.document.project.source(current).unwrap().clone();
                other.id = SourceId(0);
                other.path = "offscreen-authoring.ARW".into();
                editor.document.project.add_source(other).unwrap()
            } else {
                current
            };
            let layer = editor
                .document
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
                        ..AdjustmentLayer::global(AdjustmentLayerSettings {
                            exposure: 1.,
                            ..Default::default()
                        })
                    },
                )
                .unwrap();
            let (_, grading) = processing::source_stages(
                Some(&device),
                editor.input(),
                editor.document.project.roll,
                editor.document.project.source(source).unwrap(),
                editor.document.state.fixture_area(current),
            )
            .unwrap();
            let mask = grading.snapshot().layers().last().unwrap().mask;
            crate::application::test_support::with_application(editor, |app| {
                app.enter(|editor, cx| {
                    author_supported_controls(editor, cx);
                    let layers = editor
                        .document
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
                    editor
                        .prepared_positive_recipe(
                            editor.input(),
                            editor.document.project.roll,
                            editor.photo_settings(),
                        )
                        .unwrap();
                });
            });
        }
    });
}
