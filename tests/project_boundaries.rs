#![cfg(feature = "project")]

use antitone::{
    processing::InputSettings,
    project::{DevelopmentWhiteBalance, Project, Save, Source, SourceId},
};

fn project() -> Project {
    let mut project = Project::default();
    for path in ["one.dng", "two.dng"] {
        project
            .add_source(Source {
                id: SourceId(0),
                path: path.into(),
                capture_time: None,
                starting_ev: None,
                white_balance: Some(antitone::project::RecordedWhiteBalance {
                    mode: DevelopmentWhiteBalance::Unity,
                    gains: [1.; 4],
                }),

                repairs: Default::default(),
                adjustment_layers: None,
                orientation: Default::default(),
                crop: None,
            })
            .unwrap();
    }
    project
}

#[test]
fn loading_validates_records_and_cross_record_identity() {
    let mut project = project();
    let Some(antitone::processing::FilmInterpretation::Negative { dmin, .. }) =
        project.input.film_interpretation_mut()
    else {
        panic!("negative fixture");
    };
    *dmin = Some(glam::DVec3::splat(0.6));
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("project.antitone");
    project.save(&path, Save::New).unwrap();
    assert_eq!(Project::load(&path).unwrap(), project);
    let encoded = serde_json::to_value(&project).unwrap();
    for (pointer, value) in [
        ("/schema", serde_json::json!(45)),
        ("/input/interpretation/gamma", serde_json::json!(0.)),
        (
            "/input/interpretation/dmin",
            serde_json::json!([0., 0.1, 0.1]),
        ),
        ("/input/interpretation/response/toe", serde_json::json!(4.1)),
        ("/roll/exposure", serde_json::json!(17.)),
        (
            "/sources/0/white_balance/gains",
            serde_json::json!([1., 0., 1., 1.]),
        ),
        ("/sources/0/path", serde_json::json!("")),
        ("/sources/1/id", serde_json::json!(1)),
    ] {
        let mut malformed = encoded.clone();
        *malformed.pointer_mut(pointer).unwrap() = value;
        std::fs::write(&path, serde_json::to_vec(&malformed).unwrap()).unwrap();
        assert!(Project::load(&path).is_err(), "{pointer}");
    }
    let mut obsolete = encoded.clone();
    obsolete["order"] = serde_json::json!([1, 2]);
    std::fs::write(&path, serde_json::to_vec(&obsolete).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());

    let mut obsolete = encoded;
    obsolete["sources"][0]["active_area"] = serde_json::json!([0, 0, 64, 48]);
    std::fs::write(&path, serde_json::to_vec(&obsolete).unwrap()).unwrap();
    assert!(
        Project::load(&path)
            .unwrap_err()
            .to_string()
            .contains("unknown field `active_area`")
    );
}

#[test]
fn the_project_stores_records_without_an_allocator() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let mut live = project();
    let source = live.sources[1].clone();
    live.remove_from_filmstrip(source.id).unwrap();
    live.save(&path, Save::New).unwrap();
    let mut reopened = Project::load(&path).unwrap();
    assert_eq!(live, reopened);

    assert_eq!(reopened.add_source(source).unwrap(), SourceId(2));

    let mut wire: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(wire.get("next_source_id").is_none());
    wire["next_source_id"] = serde_json::json!(3);
    std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
}

#[test]
fn saved_texture_settings_have_no_per_stage_contract_tags() {
    let mut project = project();
    project.rendering.grain.enabled = true;
    project.rendering.halation.enabled = true;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("stages.antitone");
    project.save(&path, Save::New).unwrap();
    assert_eq!(Project::load(&path).unwrap(), project);
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let obsolete = directory.path().join("obsolete-stage-tag.antitone");

    for (pointer, retired_tag) in [
        ("/rendering/grain", "frame-mtf-grain-gaussian-rgb-v4"),
        (
            "/rendering/halation",
            "ap1-positive-redistribution-gaussian-crop-v1",
        ),
    ] {
        assert!(
            json.pointer(pointer).unwrap().get("contract").is_none(),
            "{pointer}"
        );
        let mut bad = json.clone();
        bad.pointer_mut(pointer).unwrap()["contract"] = retired_tag.into();
        std::fs::write(&obsolete, serde_json::to_vec(&bad).unwrap()).unwrap();
        assert!(Project::load(&obsolete).is_err(), "{pointer}");
    }
}

#[test]
fn invalid_records_cannot_replace_a_saved_project() {
    let project = project();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("accepted.antitone");
    project.save(&path, Save::New).unwrap();
    let accepted = std::fs::read(&path).unwrap();
    for malformed in [
        {
            let mut p = project.clone();
            p.rendering.grain.amount = 0.21;
            p
        },
        {
            let mut p = project.clone();
            p.rendering.halation.strength = 1.1;
            p
        },
        {
            let mut p = project.clone();
            p.roll.exposure = f64::NAN;
            p
        },
        {
            let mut p = project.clone();
            p.sources[0].path.clear();
            p
        },
        {
            let mut p = project.clone();
            p.sources[1].id = p.sources[0].id;
            p
        },
        {
            let mut p = project.clone();
            if let InputSettings::Film {
                interpretation: antitone::processing::FilmInterpretation::Negative { gamma, .. },
                ..
            } = &mut p.input
            {
                *gamma = 0.;
            }
            p
        },
    ] {
        assert!(malformed.save(&path, Save::Replace).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), accepted);
        assert_eq!(Project::load(&path).unwrap(), project);
    }
}
