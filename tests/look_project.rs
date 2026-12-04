#![cfg(feature = "project")]
use antitone::{
    looks::{LookAsset, LookOrigin, Lut3D},
    project::{Project, Save},
};
use std::sync::Arc;

fn lut(origin: LookOrigin) -> Arc<LookAsset> {
    Arc::new(
        LookAsset::new(
            "Embedded treatment".into(),
            origin,
            Arc::new(Lut3D::new(3, [-0.5; 3], [1.; 3], vec![[0.4; 3]; 27]).unwrap()),
        )
        .unwrap(),
    )
}
fn material() -> Arc<LookAsset> {
    lut(LookOrigin::Photochemical {
        negative: Some("historic_stock".into()),
        paper: "historic_paper".into(),
        revision: "a".repeat(40),
        generator: "retired-generator".into(),
        attribution: "Retained source attribution".into(),
    })
}

#[test]
fn rendering_choices_and_embedded_looks_survive_save_as_without_external_files() {
    use antitone::{
        color::OutputTarget,
        photographic::stages::{grain::GrainPreset, halation::HalationSettings},
    };

    let mut project = Project::default();
    let default = serde_json::to_value(&project).unwrap();
    for name in ["lut", "film_and_paper", "film_preset", "film_emulation"] {
        assert!(default["rendering"].get(name).is_none());
    }
    assert_eq!(serde_json::from_value::<Project>(default).unwrap(), project);
    project.rendering.lut = Some(lut(LookOrigin::Imported));
    project.rendering.film_and_paper = Some(material());
    project.rendering.display_target = OutputTarget::Rec2020_1000;
    project.rendering.grain = GrainPreset::MediumFormat.settings();
    project.rendering.halation = HalationSettings {
        enabled: true,
        strength: 0.4,
        ..Default::default()
    };
    let directory = tempfile::tempdir().unwrap();
    let original = directory.path().join("original.antitone");
    project.save(&original, Save::New).unwrap();
    let restored = Project::load(&original).unwrap();
    assert_eq!(restored, project);
    let value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&original).unwrap()).unwrap();
    assert!(value.get("output").is_none());
    let rendering = value["rendering"].as_object().unwrap();
    assert!(!rendering.contains_key("contract"));
    assert!(!rendering.contains_key("film_preset"));
    assert!(rendering["grain"].get("image_sigma").is_some());

    let mut legacy = value.as_object().unwrap().clone();
    let rendering = legacy.remove("rendering").unwrap();
    legacy.insert("output".into(), rendering);
    assert!(serde_json::from_value::<Project>(serde_json::Value::Object(legacy)).is_err());

    let moved = directory.path().join("elsewhere.antitone");
    restored.save(&moved, Save::New).unwrap();
    std::fs::remove_file(original).unwrap();
    assert_eq!(Project::load(&moved).unwrap(), project);
}

#[test]
fn current_material_labels_do_not_rebake_a_saved_129_cube_with_a_retired_generator() {
    use antitone::looks::{authoring, monochrome};
    use std::sync::atomic::AtomicBool;

    // Deliberately authored numeric data, not a golden result of the current
    // generator: the embedded payload is authoritative even for known labels.
    let mut nodes = Vec::with_capacity(129_usize.pow(3));
    for b in 0..129 {
        for g in 0..129 {
            for r in 0..129 {
                nodes.push([r, g, b].map(|v| 0.125 + v as f32 / 256.));
            }
        }
    }
    let paper = monochrome::Paper::default();
    let negative = monochrome::Negative::from_id("ilford_hp5_plus_ilfotec_hc_6m30s").unwrap();
    let selection = monochrome::Selection {
        negative: Some(negative),
        paper,
    };
    let mut origin = selection.origin();
    let LookOrigin::Photochemical { generator, .. } = &mut origin else {
        unreachable!()
    };
    *generator = "retired-generator".into();
    let saved = Arc::new(
        LookAsset::new(
            selection.name(),
            origin,
            Arc::new(Lut3D::new(129, [-0.5; 3], [1.0386752; 3], nodes).unwrap()),
        )
        .unwrap(),
    );
    let fresh = monochrome::Model::new(selection)
        .bake(authoring::DEFAULT_GRID, &AtomicBool::new(false))
        .unwrap();
    assert_eq!(fresh.lut().size(), 65);
    assert_ne!(fresh.id(), saved.id());
    let mut project = Project::default();
    project.rendering.film_and_paper = Some(saved.clone());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("accepted.antitone");
    project.save(&path, Save::New).unwrap();
    let restored = Project::load(&path)
        .unwrap()
        .rendering
        .film_and_paper
        .unwrap();
    assert_eq!(restored, saved);
    assert_eq!(restored.lut().size(), 129);
    assert_eq!(restored.lut().nodes(), saved.lut().nodes());
    assert_eq!(restored.lut().domain(), saved.lut().domain());
}

#[test]
fn saved_supra_samples_remain_authoritative_when_the_current_paper_generator_changes() {
    use antitone::looks::{authoring, spektrafilm};
    use std::sync::atomic::AtomicBool;
    let saved: Arc<LookAsset> = Arc::new(
        serde_json::from_str(include_str!("fixtures/spektrafilm/supra-original.json")).unwrap(),
    );
    let selection = spektrafilm::Selection {
        negative: None,
        paper: spektrafilm::Paper::from_id("kodak_supra_endura").unwrap(),
    };
    assert_eq!(
        spektrafilm::Selection::from_origin(saved.origin()),
        Some(selection)
    );
    let fresh = spektrafilm::Model::new(selection, &AtomicBool::new(false))
        .unwrap()
        .bake(authoring::DEFAULT_GRID, &AtomicBool::new(false))
        .unwrap();
    assert_ne!(fresh.origin(), saved.origin());
    assert_ne!(fresh.id(), saved.id());
    let mut project = Project::default();
    project.rendering.film_and_paper = Some(saved.clone());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("accepted-supra.antitone");
    project.save(&path, Save::New).unwrap();
    let reopened = Project::load(&path)
        .unwrap()
        .rendering
        .film_and_paper
        .unwrap();
    assert_eq!(reopened.origin(), saved.origin());
    assert_eq!(reopened.id(), saved.id());
    assert_eq!(reopened.lut().nodes(), saved.lut().nodes());
    assert_eq!(reopened.lut().domain(), saved.lut().domain());
}

#[test]
fn saved_frontier_samples_survive_catalogue_recalibration() {
    use antitone::looks::frontier::{Selection, Variant};
    use std::sync::atomic::AtomicBool;
    let portra = antitone::looks::spektrafilm::Negative::from_id("kodak_portra_400");
    for (negative, variant, text) in [
        (
            None,
            Variant::A,
            include_str!("fixtures/frontier/legacy-none-a.json"),
        ),
        (
            None,
            Variant::B,
            include_str!("fixtures/frontier/legacy-none-b.json"),
        ),
        (
            portra,
            Variant::A,
            include_str!("fixtures/frontier/legacy-portra-a.json"),
        ),
        (
            portra,
            Variant::B,
            include_str!("fixtures/frontier/legacy-portra-b.json"),
        ),
    ] {
        let saved: Arc<LookAsset> = Arc::new(serde_json::from_str(text).unwrap());
        let selection = Selection { negative, variant };
        assert_eq!(Selection::from_origin(saved.origin()), Some(selection));
        let fresh = antitone::looks::material::Selection::Frontier(selection)
            .bake(3, &AtomicBool::new(false))
            .unwrap();
        assert_ne!(fresh.id(), saved.id());
        assert_ne!(fresh.origin(), saved.origin());
        let mut project = Project::default();
        project.rendering.film_and_paper = Some(saved.clone());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("accepted-frontier.antitone");
        project.save(&path, Save::New).unwrap();
        let reopened = Project::load(&path)
            .unwrap()
            .rendering
            .film_and_paper
            .unwrap();
        assert_eq!(reopened, saved);
        for input in [
            glam::DVec3::ZERO,
            glam::DVec3::splat(0.18),
            glam::DVec3::new(0.7, 0.2, -0.01),
        ] {
            assert_eq!(
                reopened.lut().apply(input).unwrap(),
                saved.lut().apply(input).unwrap()
            );
        }
    }
}

#[test]
fn malformed_embedded_assets_in_either_slot_are_rejected_at_their_actual_fields() {
    let mut project = Project::default();
    project.rendering.lut = Some(lut(LookOrigin::Imported));
    project.rendering.film_and_paper = Some(material());
    let value = serde_json::to_value(project).unwrap();
    assert!(serde_json::from_value::<Project>(value.clone()).is_ok());
    for slot in ["lut", "film_and_paper"] {
        for (field, new) in [
            ("contract", serde_json::json!("rec709-drt")),
            ("content_id", serde_json::json!("bad")),
            ("size", serde_json::json!(257)),
        ] {
            let mut bad = value.clone();
            bad["rendering"][slot][field] = new;
            assert!(
                serde_json::from_value::<Project>(bad).is_err(),
                "{slot}/{field}"
            );
        }
    }
}

#[test]
fn material_and_imported_asset_roles_cannot_be_silently_swapped() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("wrong-role.antitone");
    let mut project = Project::default();
    for (lut, film_and_paper) in [
        (Some(material()), None),
        (None, Some(lut(LookOrigin::Imported))),
    ] {
        project.rendering.lut = lut;
        project.rendering.film_and_paper = film_and_paper;
        std::fs::write(&path, serde_json::to_vec(&project).unwrap()).unwrap();
        assert!(Project::load(&path).is_err());
        assert!(project.save(&path, Save::Replace).is_err());
    }

    project.rendering.lut = Some(lut(LookOrigin::Imported));
    project.rendering.film_and_paper = Some(material());
    project.save(&path, Save::Replace).unwrap();
    assert_eq!(Project::load(&path).unwrap(), project);
}
