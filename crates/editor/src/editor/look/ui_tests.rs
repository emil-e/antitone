use super::*;
use crate::looks::{LookOrigin, Lut3D};
use crate::photographic::parameters::ProcessingParameters;
use crate::rendering::preview::PhotographRequest;

fn asset() -> Arc<LookAsset> {
    let mut nodes = Vec::new();
    for b in 0..2 {
        for g in 0..2 {
            for r in 0..2 {
                nodes.push([r as f32, g as f32, b as f32]);
            }
        }
    }
    Arc::new(
        LookAsset::new(
            "Embedded test look".into(),
            LookOrigin::Imported,
            Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], nodes).unwrap()),
        )
        .unwrap(),
    )
}

#[test]
fn loaded_menu_names_are_unique_without_relabelling_the_accepted_assets() {
    let first = asset();
    let mut nodes = first.lut().nodes().to_vec();
    nodes[0][0] += 0.01;
    let second = Arc::new(
        LookAsset::new(
            first.name().into(),
            LookOrigin::Imported,
            Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], nodes).unwrap()),
        )
        .unwrap(),
    );
    assert_eq!(
        loaded_lut_labels(&[first.clone(), second.clone()]),
        ["Embedded test look", "Embedded test look (2)"]
    );
    assert_eq!(first.name(), "Embedded test look");
    assert_eq!(second.name(), "Embedded test look");
    let reserved =
        Arc::new(LookAsset::new("None".into(), LookOrigin::Imported, first.lut().clone()).unwrap());
    let collision = Arc::new(
        LookAsset::new(
            "None (2)".into(),
            LookOrigin::Imported,
            second.lut().clone(),
        )
        .unwrap(),
    );
    assert_eq!(
        loaded_lut_labels(&[reserved.clone(), collision, reserved]),
        ["None (2)", "None (2) (2)", "None (3)"]
    );
}

#[test]
fn positive_input_adopts_look_but_source_inspection_cannot() {
    let (mut editor, _, _) = pollster::block_on(crate::editor::processing::tests::fixture());
    let capture = |editor: &Editor| {
        editor
            .positive_recipe(
                editor.input(),
                editor.document.project.roll,
                editor.photo_settings(),
            )
            .unwrap()
    };
    let unlooked = capture(&editor);
    let look = asset();
    editor.document.project.output.lut = Some(look.clone());
    let looked = capture(&editor);
    assert_eq!(looked.luts.lut.as_ref(), Some(&look));
    assert_eq!(unlooked.neutral, looked.neutral);
    assert_eq!(unlooked.roll, looked.roll);
    assert_eq!(unlooked.grade, looked.grade);

    let inspection = PhotographRequest::inspection(ProcessingParameters::source()).unwrap();
    assert!(inspection.luts().is_empty());
}
