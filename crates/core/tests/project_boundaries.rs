#![cfg(feature = "project")]

use antitone::{
    processing::InputSettings,
    project::{Photo, PhotoId, Project, Save},
};

fn project() -> Project {
    let mut project = Project::default();
    for path in ["one.dng", "two.dng"] {
        project
            .add_photo(Photo {
                adjustment_layers: None,
                orientation: Some(Default::default()),
                ..Photo::from_capture(path.into())
            })
            .unwrap();
    }
    project
}

#[test]
fn photo_edits_and_capture_data_have_distinct_owners() {
    use serde_json::json;

    let project = project();
    let encoded = serde_json::to_value(&project).unwrap();
    let photo = &encoded["photos"][0];
    assert_eq!(photo["id"], 1);
    assert!(photo.get("orientation").is_some());
    assert_eq!(
        photo["source"],
        json!({"kind": "capture", "path": "one.dng"})
    );
    assert!(photo.get("path").is_none());

    for source in [
        json!({"path": "one.dng"}),
        json!({"kind": "unknown", "path": "one.dng"}),
        json!({"kind": "capture"}),
        json!({"kind": "capture", "path": "one.dng", "orientation": photo["orientation"]}),
    ] {
        let mut malformed = encoded.clone();
        malformed["photos"][0]["source"] = source.clone();
        assert!(
            serde_json::from_value::<Project>(malformed).is_err(),
            "{source}"
        );
    }

    for (field, value) in [("path", json!("two.dng")), ("starting_ev", json!(1.))] {
        let mut malformed = encoded.clone();
        malformed["photos"][0][field] = value;
        assert!(
            serde_json::from_value::<Project>(malformed).is_err(),
            "{field}"
        );
    }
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
    project.input.film_baseline_mut().unwrap().exposure = 0.5;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("project.antitone");
    project.save(&path, Save::New).unwrap();
    assert_eq!(Project::load(&path).unwrap(), project);
    let encoded = serde_json::to_value(&project).unwrap();
    for (pointer, value) in [
        ("/schema", serde_json::json!(47)),
        (
            "/input/interpretation/characteristic/gamma",
            serde_json::json!(0.),
        ),
        (
            "/input/interpretation/dmin",
            serde_json::json!([null, 0.1, 0.1]),
        ),
        (
            "/input/interpretation/characteristic/toe",
            serde_json::json!(4.1),
        ),
        ("/input/baseline/exposure", serde_json::json!("many stops")),
        ("/photos/0/source/path", serde_json::json!("")),
        ("/photos/1/id", serde_json::json!(1)),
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
    obsolete["photos"][0]["active_area"] = serde_json::json!([0, 0, 64, 48]);
    std::fs::write(&path, serde_json::to_vec(&obsolete).unwrap()).unwrap();
    assert!(
        Project::load(&path)
            .unwrap_err()
            .to_string()
            .contains("unknown field `active_area`")
    );
}

#[test]
fn finite_out_of_range_baseline_and_effect_amounts_survive_open_and_save() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("imported.antitone");
    let saved = directory.path().join("saved.antitone");
    let mut project = project();
    project.rendering.halation.enabled = true;
    let mut wire = serde_json::to_value(project).unwrap();
    for (ev, warmth, tint, luminance, chroma, strength) in [
        (17., -2., 3., -0.5, 1.5, 1.25),
        (-17., 3., -2., 1.5, -0.5, -0.25),
    ] {
        wire["input"]["baseline"]["exposure"] = ev.into();
        wire["input"]["baseline"]["wb"] = serde_json::json!({"warmth": warmth, "tint": tint});
        wire["input"]["noise_reduction"] =
            serde_json::json!({"scale": 0.75, "luminance": luminance, "chroma": chroma});
        wire["rendering"]["halation"]["strength"] = strength.into();
        std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();

        let restored = Project::load(&path).unwrap();
        restored.save(&saved, Save::Replace).unwrap();
        let written: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&saved).unwrap()).unwrap();
        assert_eq!(written, wire);
    }
}

#[test]
fn null_adjustments_load_as_zero_and_nonfinite_adjustments_save_as_zero() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let mut expected = project();
    expected.input.film_baseline_mut().unwrap().wb.tint = -0.5;
    expected.photos[0].adjustment_layers = Some(
        antitone::project::AdjustmentLayers::with_global(antitone::grade::GradeSettings {
            wb: antitone::color::Balance {
                warmth: 0.25,
                tint: 0.,
            },
            ..Default::default()
        })
        .unwrap(),
    );
    let InputSettings::Film {
        noise_reduction,
        interpretation:
            antitone::processing::FilmInterpretation::Negative {
                material: antitone::processing::Material::Colour { gamma_balance },
                ..
            },
        ..
    } = &mut expected.input
    else {
        unreachable!("film fixture");
    };
    noise_reduction.chroma = 0.75;
    gamma_balance.tint = 0.375;
    expected.rendering.halation.enabled = true;
    expected.rendering.halation.strength = 0.;
    expected.rendering.grain.enabled = true;
    expected.rendering.grain.amount = 0.;
    expected.rendering.grain.colour = 0.;

    let mut wire = serde_json::to_value(&expected).unwrap();
    for field in [
        "/input/baseline/exposure",
        "/input/baseline/wb/warmth",
        "/input/interpretation/material/gamma_balance/warmth",
        "/photos/0/adjustment_layers/0/adjustment/grade/wb/tint",
        "/input/noise_reduction/luminance",
        "/rendering/halation/strength",
        "/rendering/grain/amount",
        "/rendering/grain/colour",
    ] {
        *wire.pointer_mut(field).unwrap() = serde_json::Value::Null;
    }
    std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
    assert_eq!(Project::load(&path).unwrap(), expected);

    let mut in_memory = expected.clone();
    in_memory.input.film_baseline_mut().unwrap().exposure = f64::NAN;
    in_memory.input.film_baseline_mut().unwrap().wb.warmth = f64::INFINITY;
    let InputSettings::Film {
        noise_reduction, ..
    } = &mut in_memory.input
    else {
        unreachable!("film fixture");
    };
    noise_reduction.luminance = f64::NEG_INFINITY;
    in_memory.rendering.halation.strength = f64::NAN;
    in_memory.rendering.grain.amount = f64::INFINITY;
    in_memory.rendering.grain.colour = f64::NAN;
    in_memory.save(&path, Save::Replace).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(written, serde_json::to_value(&expected).unwrap());
    assert_eq!(Project::load(&path).unwrap(), expected);
}

#[test]
fn the_project_stores_records_without_an_allocator() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let mut live = project();
    let photo = live.photos[1].clone();
    live.remove_from_filmstrip(photo.id).unwrap();
    live.save(&path, Save::New).unwrap();
    let mut reopened = Project::load(&path).unwrap();
    assert_eq!(live, reopened);

    assert_eq!(reopened.add_photo(photo).unwrap(), PhotoId(2));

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
            p.rendering.grain.enabled = true;
            p.rendering.grain.size = 0.;
            p
        },
        {
            let mut p = project.clone();
            p.rendering.halation.enabled = true;
            p.rendering.halation.size = 0.;
            p
        },
        {
            let mut p = project.clone();
            p.rendering.halation.size = f64::NAN;
            p
        },
        {
            let mut p = project.clone();
            p.photos[0].source = antitone::project::Source::capture(Default::default());
            p
        },
        {
            let mut p = project.clone();
            p.photos[1].id = p.photos[0].id;
            p
        },
        {
            let mut p = project.clone();
            if let InputSettings::Film {
                interpretation:
                    antitone::processing::FilmInterpretation::Negative {
                        characteristic: antitone::processing::Characteristic { gamma, .. },
                        ..
                    },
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
