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

#[test]
fn analyze_keeps_layer_identity_selection_and_masks_and_only_edits_the_film_settings() {
    let mut editor = state();
    let first = editor.document.view().id().unwrap();
    {
        let mut document = editor.document.fixture();
        document.project.photo_mut(first).unwrap().adjustment_layers = Some(local_records());
        document.seed_fixture_ids(first);
        for (name, layers) in [
            ("empty.ARW", Some(AdjustmentLayers::default())),
            ("absent.ARW", None),
        ] {
            let mut photo = Photo::from_capture(name.into());
            photo.adjustment_layers = layers;
            document.project.add_photo(photo).unwrap();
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
    let selected = adjustment_layers::Target::Layer(crate::project::AdjustmentLayerId(2));
    editor.select_adjustment_layer(selected);
    let before = editor.document.accepted();
    let next = before.ids.next_layer(before.project.photo(first).unwrap());
    let (edit, result) = captured_fit(&editor);
    let calibration = result.grade.calibration;
    let balance = result.grade.gamma_balance;
    let baseline = result.grade.baseline;
    editor.accept_analysis(edit, Ok(Some(Box::new(result))), false);

    let after = editor.document.accepted();
    assert_eq!(after.project.photos, before.project.photos);
    assert_eq!(
        after.ids.next_layer(after.project.photo(first).unwrap()),
        next
    );
    assert_eq!(editor.adjustment_layer_target(), selected);
    let input = &after.project.input;
    let negative = input.negative_input().unwrap();
    assert_eq!(negative.calibration, calibration);
    assert_eq!(negative.gamma_balance(), balance);
    assert_eq!(input.film_baseline(), baseline);
    assert_eq!(negative.characteristic.gamma, 0.83);
    assert_eq!(negative.characteristic.toe, 1.4);
    assert_eq!(input.noise_reduction().unwrap().chroma, 0.7);
}
