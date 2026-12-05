#![cfg(feature = "project")]
use antitone::{
    color::OutputTarget,
    looks::{
        LookAsset, LookOrigin, Lut3D,
        frontier::{self, Variant},
        material::Selection,
        spektrafilm::{self, Negative, Paper},
    },
    photographic::stages::{grain::GrainPreset, halation::HalationSettings},
    project::{FilmAndPaper, MaterialIds, Project, Save},
};
use serde_json::json;
use std::sync::Arc;

fn imported() -> Arc<LookAsset> {
    Arc::new(
        LookAsset::new(
            "Embedded treatment".into(),
            LookOrigin::Imported,
            Arc::new(Lut3D::new(3, [-0.5; 3], [1.; 3], vec![[0.4; 3]; 27]).unwrap()),
        )
        .unwrap(),
    )
}

#[test]
fn rendering_choices_and_imported_samples_survive_save_as_without_the_cube() {
    let mut project = Project::default();
    let default = serde_json::to_value(&project).unwrap();
    for name in ["lut", "film_and_paper", "film_preset", "film_emulation"] {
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
        LookAsset::import_cube(&std::fs::read_to_string(&cube).unwrap(), "creative").unwrap();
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
fn film_and_paper_saves_only_a_label_and_the_selected_material_ids() {
    let stock = Negative::from_id("kodak_portra_400");
    let paper = Paper::from_id("kodak_supra_endura").unwrap();
    let directory = tempfile::tempdir().unwrap();
    for (index, (selection, expected)) in [
        (Selection::Colour(spektrafilm::Selection { negative: stock, paper }), json!({
            "name": "Kodak Portra 400 · Kodak Professional Supra Endura",
            "selection": {"kind": "photochemical", "negative": "kodak_portra_400", "paper": "kodak_supra_endura"}
        })),
        (Selection::Colour(spektrafilm::Selection { negative: None, paper }), json!({
            "name": "Kodak Professional Supra Endura",
            "selection": {"kind": "photochemical", "paper": "kodak_supra_endura"}
        })),
        (Selection::Frontier(frontier::Selection { negative: stock, variant: Variant::B }), json!({
            "name": "Kodak Portra 400 · Frontier B",
            "selection": {"kind": "renderer", "negative": "kodak_portra_400", "renderer": "frontier_b"}
        })),
        (Selection::Frontier(frontier::Selection { negative: None, variant: Variant::A }), json!({
            "name": "Frontier A",
            "selection": {"kind": "renderer", "renderer": "frontier_a"}
        })),
    ].into_iter().enumerate() {
        let mut project = Project::default();
        project.rendering.lut = Some(imported());
        project.rendering.film_and_paper = Some(selection.record());
        let path = directory.path().join(format!("{index}.antitone"));
        project.save(&path, Save::New).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["rendering"]["film_and_paper"], expected);
        let reopened = Project::load(&path).unwrap();
        assert_eq!(reopened, project);
        assert_eq!(reopened.rendering.film_and_paper.unwrap().resolve().unwrap(), selection);
    }
}

#[test]
fn catalogue_bakes_can_change_without_changing_the_saved_selection() {
    let directory = tempfile::tempdir().unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for (index, archived) in [
        include_str!("fixtures/spektrafilm/supra-original.json"),
        include_str!("fixtures/frontier/legacy-none-a.json"),
        include_str!("fixtures/frontier/legacy-none-b.json"),
        include_str!("fixtures/frontier/legacy-portra-a.json"),
        include_str!("fixtures/frontier/legacy-portra-b.json"),
    ]
    .into_iter()
    .enumerate()
    {
        let historic: LookAsset = serde_json::from_str(archived).unwrap();
        let selection = Selection::from_origin(historic.origin()).unwrap();
        let mut project = Project::default();
        project.rendering.film_and_paper = Some(selection.record());
        let path = directory.path().join(format!("{index}.antitone"));
        project.save(&path, Save::New).unwrap();
        let record = Project::load(&path)
            .unwrap()
            .rendering
            .film_and_paper
            .unwrap();
        assert_eq!(record.resolve().unwrap(), selection);
        let fresh = record
            .resolve()
            .unwrap()
            .bake(historic.lut().size(), &cancel)
            .unwrap();
        assert_ne!(fresh.lut().nodes(), historic.lut().nodes());
    }
}

#[test]
fn retired_material_identity_opens_and_saves_without_catalogue_resolution() {
    let mut project = Project::default();
    project.rendering.film_and_paper = Some(FilmAndPaper {
        name: "Historical treatment".into(),
        selection: MaterialIds::Photochemical {
            negative: Some("retired_stock".into()),
            paper: "retired_paper".into(),
        },
    });
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original.antitone");
    project.save(&original, Save::New).unwrap();
    let reopened = Project::load(&original).unwrap();
    assert_eq!(reopened, project);
    assert!(
        reopened
            .rendering
            .film_and_paper
            .as_ref()
            .unwrap()
            .resolve()
            .is_err()
    );
    let saved = directory.path().join("saved.antitone");
    reopened.save(&saved, Save::New).unwrap();
    assert_eq!(Project::load(&saved).unwrap(), project);
}

#[test]
fn malformed_imports_and_obsolete_fields_are_rejected() {
    let mut project = Project::default();
    project.rendering.lut = Some(imported());
    project.rendering.film_and_paper = Some(
        Selection::Frontier(frontier::Selection {
            negative: None,
            variant: Variant::A,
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
        bad["rendering"]["lut"][field] = invalid;
        assert!(serde_json::from_value::<Project>(bad).is_err(), "{field}");
    }
    let mut bad = value.clone();
    bad["rendering"]["film_and_paper"] = value["rendering"]["lut"].clone();
    assert!(serde_json::from_value::<Project>(bad).is_err());

    let mut bad = value;
    bad["rendering"]["film_and_paper"]["selection"]["renderer"] = "invalid/path".into();
    let bad: Project = serde_json::from_value(bad).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("bad.antitone");
    assert!(bad.save(&path, Save::New).is_err());
    std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
}
