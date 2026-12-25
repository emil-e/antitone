#![cfg(feature = "project")]
use antitone::{
    color::OutputTarget,
    colour_treatments::{
        Lut3D, LutAsset,
        colour_film::{self, Negative, Paper},
        frontier::{self, Variant},
        reproduction::{Reproduction, Selection},
        storage::StandaloneLook,
    },
    photographic::stages::{grain::GrainPreset, halation::HalationSettings},
    project::{Project, Save},
};
use serde_json::json;
use std::sync::Arc;

fn imported() -> Arc<LutAsset> {
    Arc::new(LutAsset::new(
        "Embedded treatment".into(),
        Arc::new(Lut3D::new(3, [-0.5; 3], [1.; 3], vec![[0.4; 3]; 27]).unwrap()),
    ))
}

#[test]
fn rendering_choices_and_imported_samples_survive_save_as_without_the_cube() {
    let mut project = Project::default();
    let default = serde_json::to_value(&project).unwrap();
    for name in ["lut", "reproduction", "film_preset", "film_emulation"] {
        assert!(default["rendering"].get(name).is_none());
    }
    let directory = tempfile::tempdir().unwrap();
    let cube = directory.path().join("creative.cube");
    std::fs::write(
        &cube,
        "LUT_3D_SIZE 2\n0 0 0\n1 0 0\n0 1 0\n1 1 0\n0 0 1\n1 0 1\n0 1 1\n1 1 1\n",
    )
    .unwrap();
    let asset =
        LutAsset::import_cube(&std::fs::read_to_string(&cube).unwrap(), "creative").unwrap();
    project.rendering.lut = Some(Arc::new(asset));
    project.rendering.display_target = OutputTarget::Rec2020_1000;
    project.rendering.grain = GrainPreset::MediumFormat.settings();
    project.rendering.halation = HalationSettings {
        enabled: true,
        strength: 0.4,
        ..Default::default()
    };
    let original = directory.path().join("original.antitone");
    project.save(&original, Save::New).unwrap();
    std::fs::remove_file(cube).unwrap();
    let restored = Project::load(&original).unwrap();
    assert_eq!(restored, project);
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&original).unwrap()).unwrap();
    let lut = &value["rendering"]["lut"];
    for field in ["name", "size", "domain_min", "domain_max", "samples"] {
        assert!(lut.get(field).is_some(), "{field}");
    }
    for field in [
        "origin",
        "contract",
        "encoding",
        "input_range",
        "content_id",
    ] {
        assert!(lut.get(field).is_none(), "{field}");
    }
    assert!(value["rendering"]["grain"].get("image_sigma").is_some());

    let moved = directory.path().join("elsewhere.antitone");
    restored.save(&moved, Save::New).unwrap();
    std::fs::remove_file(original).unwrap();
    assert_eq!(Project::load(&moved).unwrap(), project);
}

#[test]
fn saved_colour_treatments_preserve_unusable_labels_and_their_processing_data() {
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original.antitone");
    let saved = directory.path().join("saved.antitone");
    let asset = imported();
    let selection = Selection::Frontier(frontier::Selection {
        negative: None,
        variant: Variant::Standard,
    });
    let mut project = Project::default();
    project.rendering.lut = Some(asset.clone());
    project.rendering.reproduction = Some(selection.record());
    let mut wire = serde_json::to_value(&project).unwrap();

    for label in [
        String::new(),
        " \u{2003}".into(),
        "line\nbreak".into(),
        "x".repeat(513),
    ] {
        wire["rendering"]["lut"]["name"] = json!(label);
        std::fs::write(&original, serde_json::to_vec(&wire).unwrap()).unwrap();

        let restored = Project::load(&original).unwrap();
        let lut = restored.rendering.lut.as_ref().unwrap();
        assert_eq!(lut.id(), asset.id());
        assert_eq!(lut.name(), label);
        assert_eq!(lut.display_name(), "Unnamed LUT");
        let look = restored.rendering.reproduction.as_ref().unwrap();
        assert_eq!(look.resolve().unwrap(), selection);

        restored.save(&saved, Save::Replace).unwrap();
        let saved_wire: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
        assert_eq!(saved_wire["rendering"], wire["rendering"]);
    }
}

#[test]
fn reproduction_saves_only_the_process_and_catalogue_ids() {
    let stock = Negative::from_id("kodak_portra_400");
    let paper = Paper::from_id("kodak_supra_endura").unwrap();
    let directory = tempfile::tempdir().unwrap();
    for (index, (selection, expected)) in [
        (Selection::ColourPrint(colour_film::Selection { negative: stock, paper }), json!({
            "process": "colour_print", "negative": "kodak_portra_400", "paper": "kodak_supra_endura"
        })),
        (Selection::ColourPrint(colour_film::Selection { negative: None, paper }), json!({
            "process": "colour_print", "paper": "kodak_supra_endura"
        })),
        (Selection::BlackAndWhitePrint(antitone::colour_treatments::monochrome::Paper::default().into()), json!({
            "process": "black_and_white_print", "paper": "ilford_multigrade_rc_deluxe_filter_2"
        })),
        (Selection::Frontier(frontier::Selection { negative: stock, variant: Variant::Soft }), json!({
            "process": "frontier", "negative": "kodak_portra_400", "variant": "frontier_soft"
        })),
        (Selection::Frontier(frontier::Selection { negative: None, variant: Variant::Standard }), json!({
            "process": "frontier", "variant": "frontier_standard"
        })),
    ].into_iter().enumerate() {
        let mut project = Project::default();
        project.rendering.lut = Some(imported());
        project.rendering.reproduction = Some(selection.record());
        let path = directory.path().join(format!("{index}.antitone"));
        project.save(&path, Save::New).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["rendering"]["reproduction"], expected);
        let reopened = Project::load(&path).unwrap();
        assert_eq!(reopened, project);
        assert_eq!(reopened.rendering.reproduction.unwrap().resolve().unwrap(), selection);
    }
}

#[test]
fn imported_samples_stay_embedded_alongside_the_corresponding_reproduction_selection() {
    let directory = tempfile::tempdir().unwrap();
    for (index, archived) in [
        include_str!("../../../tests/fixtures/spektrafilm/supra-original.json"),
        include_str!("../../../tests/fixtures/frontier/legacy-none-standard.json"),
        include_str!("../../../tests/fixtures/frontier/legacy-none-soft.json"),
        include_str!("../../../tests/fixtures/frontier/legacy-portra-standard.json"),
        include_str!("../../../tests/fixtures/frontier/legacy-portra-soft.json"),
    ]
    .into_iter()
    .enumerate()
    {
        let historic: StandaloneLook = serde_json::from_str(archived).unwrap();
        let selection = historic.provenance().recorded_selection().unwrap();
        let mut project = Project::default();
        project.rendering.reproduction = Some(selection.record());
        project.rendering.lut = Some(Arc::new(historic.look().clone()));
        let path = directory.path().join(format!("{index}.antitone"));
        project.save(&path, Save::New).unwrap();
        let restored = Project::load(&path).unwrap();
        assert_eq!(
            restored.rendering.reproduction.unwrap().resolve().unwrap(),
            selection
        );
        let lut = restored.rendering.lut.unwrap();
        assert_eq!(lut.lut().nodes(), historic.look().lut().nodes());
    }
}

#[test]
fn retired_material_identity_opens_and_saves_without_catalogue_resolution() {
    let directory = tempfile::tempdir().unwrap();
    for record in [
        Reproduction::ColourPrint {
            negative: Some("retired_stock".into()),
            paper: "retired_paper".into(),
        },
        Reproduction::Frontier {
            negative: None,
            variant: "retired_variant".into(),
        },
    ] {
        let mut project = Project::default();
        project.rendering.reproduction = Some(record);
        let original = directory.path().join("original.antitone");
        project.save(&original, Save::Replace).unwrap();
        let reopened = Project::load(&original).unwrap();
        assert_eq!(reopened, project);
        let record = reopened.rendering.reproduction.as_ref().unwrap();
        let error = record.resolve().unwrap_err().to_string();
        assert!(
            error.contains("retired_stock") || error.contains("retired_variant"),
            "{error}"
        );
        let saved = directory.path().join("saved.antitone");
        reopened.save(&saved, Save::Replace).unwrap();
        assert_eq!(Project::load(&saved).unwrap(), project);
    }
}

#[test]
fn the_import_slot_cannot_silently_save_a_smooth_grid_as_a_uniform_cube() {
    let mut project = Project::default();
    let generated = antitone::colour_treatments::authoring::bake(
        "Generated".into(),
        3,
        &std::sync::atomic::AtomicBool::new(false),
        &|scene| Ok(scene.map(|v| v.clamp(0., 1.))),
    )
    .unwrap();
    project.rendering.lut = Some(Arc::new(generated));
    assert!(serde_json::to_value(project).is_err());
}

#[test]
fn malformed_imports_and_obsolete_fields_are_rejected() {
    let mut project = Project::default();
    project.rendering.lut = Some(imported());
    project.rendering.reproduction = Some(
        Selection::Frontier(frontier::Selection {
            negative: None,
            variant: Variant::Standard,
        })
        .record(),
    );
    let value = serde_json::to_value(project).unwrap();
    for (field, invalid) in [
        ("contract", json!("acescct-ap1-d60-tetrahedral-v1")),
        ("encoding", json!("zlib-rgb32le-base64-v1")),
        ("input_range", json!("clip")),
        ("content_id", json!("0".repeat(64))),
        ("size", json!(257)),
        ("samples", json!("not valid base64")),
    ] {
        let mut bad = value.clone();
        bad["rendering"]["lut"]["name"] = json!("");
        bad["rendering"]["lut"][field] = invalid;
        assert!(serde_json::from_value::<Project>(bad).is_err(), "{field}");
    }
    let mut bad = value.clone();
    bad["rendering"]["reproduction"] = value["rendering"]["lut"].clone();
    assert!(serde_json::from_value::<Project>(bad).is_err());

    let mut bad = value.clone();
    let rendering = bad["rendering"].as_object_mut().unwrap();
    let look = rendering.remove("reproduction").unwrap();
    rendering.insert("look".into(), look);
    assert!(serde_json::from_value::<Project>(bad).is_err());

    for old_shape in [
        json!({"process":"frontier","variant":"frontier_standard","name":"Arbitrary"}),
        json!({"process":"colour_print","variant":"frontier_standard"}),
        json!({"name": "Frontier Standard", "selection": {"kind": "frontier", "variant": "frontier_standard"}}),
        json!({"name": "Frontier Standard", "model": {"kind": "renderer", "renderer": "frontier_standard"}}),
    ] {
        let mut bad = value.clone();
        bad["rendering"]["reproduction"] = old_shape;
        assert!(serde_json::from_value::<Project>(bad).is_err());
    }

    let directory = tempfile::tempdir().unwrap();
    for field in ["variant", "negative"] {
        let mut bad = value.clone();
        bad["rendering"]["reproduction"][field] = "invalid/path".into();
        let bad: Project = serde_json::from_value(bad).unwrap();
        let path = directory.path().join(format!("bad-{field}.antitone"));
        assert!(bad.save(&path, Save::New).is_err());
        std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert!(Project::load(&path).is_err());
    }
}
