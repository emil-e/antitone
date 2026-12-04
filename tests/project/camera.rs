use antitone::{
    processing::{DEFAULT_GAMMA, InputSettings, Response},
    project::{
        AdjustmentLayers, Developer, Development, DevelopmentMode, Project, Save, Source,
        SourceDevelopment, SourceId,
    },
};
use glam::{DMat3, DVec3};

fn source(model: &str, matrix: DMat3) -> Source {
    Source {
        capture_time: None,
        development_mode: antitone::project::DevelopmentMode::Unity,
        id: SourceId(0),
        path: "test.ARW".into(),
        development: SourceDevelopment {
            decode: Development::new([1.; 4]),
            dimensions: [900, 600],
            active_area: [0, 0, 900, 600],
            camera_model: model.into(),
            camera_to_ap1: matrix.to_cols_array_2d(),
        },
        adjustment_layers: Some(antitone::project::AdjustmentLayers::with_global(
            Default::default(),
        )),
        repairs: Default::default(),
        orientation: Default::default(),
        crop: None,
    }
}

fn project() -> Project {
    let mut project = Project {
        input: InputSettings::Film {
            interpretation: antitone::processing::FilmInterpretation::Negative {
                dmin: Some(DVec3::splat(0.2)),
                dmax: Some(DVec3::splat(0.01)),
                response: Response::film(),
                gamma: DEFAULT_GAMMA,
                balance: Default::default(),
            },
            noise_reduction: Default::default(),
        },
        ..Default::default()
    };
    project
        .add_source(source("camera A", DMat3::IDENTITY))
        .unwrap();
    project
}

#[test]
fn saved_gamma_is_explicit_and_preserved_independently_of_the_new_grade_default() {
    assert_eq!(
        match Project::default().input {
            InputSettings::Film {
                interpretation: antitone::processing::FilmInterpretation::Negative { gamma, .. },
                ..
            } => gamma,
            InputSettings::Digital => DEFAULT_GAMMA,
        },
        DEFAULT_GAMMA
    );
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone.json");
    for response in [
        Response::film(),
        Response {
            toe: 3.25,
            shoulder: 0.004,
        },
    ] {
        let mut p = project();
        if let InputSettings::Film {
            interpretation:
                antitone::processing::FilmInterpretation::Negative {
                    gamma,
                    response: selected,
                    ..
                },
            ..
        } = &mut p.input
        {
            *gamma = 0.65;
            *selected = response;
        }
        let positive = |p: &Project| {
            antitone::adjustment_layers::AdjustmentLayerSnapshot::new(vec![
                antitone::adjustment_layers::AdjustmentLayer::global(
                    p.sources[0].adjustment_layers.as_ref().unwrap().layers[0]
                        .adjustment
                        .photo,
                ),
            ])
            .and_then(|layers| {
                antitone::adjustment_layers::AdjustmentLayerPipeline::new(
                    p.input,
                    p.roll,
                    layers,
                    DMat3::IDENTITY,
                )
            })
            .unwrap()
            .apply(DVec3::new(0.02, 0.05, 0.08), [0, 0])
            .unwrap()
            .rgb
        };
        let before = positive(&p);
        p.save(&path, Save::Replace).unwrap();
        let restored = Project::load(&path).unwrap();
        assert_eq!(restored.input, p.input);
        assert_eq!(restored, p);
        assert_eq!(positive(&restored), before);
        let mut missing = serde_json::to_value(&p).unwrap();
        missing["input"]["interpretation"]
            .as_object_mut()
            .unwrap()
            .remove("gamma");
        assert!(serde_json::from_value::<Project>(missing).is_err());
    }
}

#[test]
fn analysis_area_roundtrips_without_changing_processing_and_old_documents_default_to_none() {
    let mut p = project();
    let old = serde_json::to_value(&p).unwrap();
    assert!(old.get("analysis_area").is_none());
    assert_eq!(
        serde_json::from_value::<Project>(old)
            .unwrap()
            .analysis_area,
        None
    );
    let before = p.clone();
    p.analysis_area = Some([40, 30, 820, 540]);
    serde_json::to_value(&p).unwrap();
    let saved = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<Project>(&saved).unwrap(), p);
    assert_eq!(p.roll, before.roll);
    assert_eq!(p.sources, before.sources);
    assert_eq!(p.calibration().unwrap(), before.calibration().unwrap());
    p.analysis_area = Some([0, 0, 901, 600]);
    let encoded = serde_json::to_string(&p).unwrap();
    assert_eq!(serde_json::from_str::<Project>(&encoded).unwrap(), p);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("invalid-area.antitone");
    for area in [[40, 30, 7, 540], [u32::MAX, 0, 8, 8]] {
        p.analysis_area = Some(area);
        assert!(p.save(&path, Save::New).is_err());
    }
}

#[test]
fn roll_wb_roundtrips_defaults_missing_optional_values_to_zero_and_rejects_invalid_values() {
    use antitone::color::Balance;
    let mut p = project();
    let mut old = serde_json::to_value(&p).unwrap();
    old["roll"].as_object_mut().unwrap().remove("wb");
    assert_eq!(serde_json::from_value::<Project>(old).unwrap(), p);
    p.roll.wb = Balance {
        warmth: -0.25,
        tint: 0.15,
    };
    serde_json::to_value(&p).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone.json");
    p.save(&path, Save::New).unwrap();
    assert_eq!(Project::load(&path).unwrap(), p);
    let outside = antitone::color::ROLL_WB_LIMIT.next_up();
    for value in [f64::NAN, f64::INFINITY, outside, -outside] {
        for tint in [false, true] {
            let mut invalid = p.clone();
            if tint {
                invalid.roll.wb.tint = value;
            } else {
                invalid.roll.wb.warmth = value;
            }
            assert!(invalid.save(&path, Save::Replace).is_err());
            assert_eq!(Project::load(&path).unwrap(), p);
        }
    }
}

fn digital(gain: f64) -> Project {
    let mut project = Project {
        input: InputSettings::Digital,
        ..Default::default()
    };
    project
        .add_source(Source {
            id: SourceId(0),
            capture_time: None,
            development_mode: antitone::project::DevelopmentMode::AsShot,
            path: "source.arw".into(),
            development: SourceDevelopment {
                decode: Development::new([gain, 1., 1., 1.]),
                dimensions: [64; 2],
                active_area: [0, 0, 64, 64],
                camera_model: "authored".into(),
                camera_to_ap1: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            },
            adjustment_layers: Some(AdjustmentLayers::with_global(
                antitone::adjustment_layers::AdjustmentLayerSettings {
                    exposure: 1.25,
                    ..Default::default()
                },
            )),
            repairs: Default::default(),
            orientation: Default::default(),
            crop: None,
        })
        .unwrap();
    project.roll.exposure = -0.5;
    project
}

#[test]
fn accepted_wb_roundtrips_without_capture_metadata_or_grade_changes() {
    for gain in [1., 2., 3.5, 4.] {
        let project = digital(gain);
        serde_json::to_value(&project).unwrap();
        let json = serde_json::to_string(&project).unwrap();
        assert!(!json.contains("pre_applied_wb"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap()["sources"][0]["development"]
                ["decode"]["white_balance"],
            serde_json::json!([gain, 1., 1., 1.])
        );
        let loaded: Project = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded, project);
        serde_json::to_value(&loaded).unwrap();
        assert!(!json.contains("precision_floor"));
        assert_eq!(loaded.roll.exposure, -0.5);
        assert_eq!(
            loaded.sources[0].grade_snapshot().unwrap().layers()[0]
                .photo
                .exposure,
            1.25
        );
    }
}

#[test]
fn accepted_wb_requires_representable_gains_and_the_selected_backend_basis() {
    let project = digital(1.);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("development.antitone");
    for value in [
        0.,
        -1.,
        f64::NAN,
        f64::INFINITY,
        f64::MAX,
        f64::MIN_POSITIVE,
    ] {
        let mut invalid = project.clone();
        invalid.sources[0].development.decode.white_balance[0] = value;
        assert!(invalid.save(&path, Save::Replace).is_err(), "gain {value}");
    }
    let mut sdk = project.clone();
    sdk.sources[0].development.decode.backend = Developer::DngSdk;
    sdk.sources[0].development.decode.white_balance = [4., 1., 2., 1.];
    sdk.save(&path, Save::New).unwrap();
    for wb in [[4., 1., 2., 2.], [8., 2., 4., 2.], [257., 1., 2., 1.]] {
        let mut valid = sdk.clone();
        valid.sources[0].development.decode.white_balance = wb;
        valid.save(&path, Save::Replace).unwrap();
    }
    let mut negative = project;
    negative.input = InputSettings::default();
    negative.sources[0].development.decode.white_balance = [2., 1., 1., 1.];
    negative.save(&path, Save::Replace).unwrap();
    assert!(
        negative
            .image_recipe(negative.sources[0].id)
            .unwrap()
            .neutral
            .source_development
            .resolved()
            .is_err(),
        "Negative intent must not relabel the recorded AsShot development"
    );
    negative.sources[0].development_mode = DevelopmentMode::Unity;
    assert!(
        negative.save(&path, Save::Replace).is_err(),
        "a registered Unity baseline must contain actual unity WB"
    );
}

#[test]
fn mixed_camera_sources_preserve_calibration_and_roundtrip_each_development() {
    let mut project = project();
    let input = project.input;
    for (index, other) in [
        source("camera B", DMat3::IDENTITY),
        source("camera A", DMat3::from_diagonal(DVec3::new(1.1, 1., 1.))),
    ]
    .into_iter()
    .enumerate()
    {
        let mut other = other;
        other.path = format!("other-{index}.ARW").into();
        let development = other.development.clone();
        let id = project.add_source(other).unwrap();
        assert_eq!(project.input, input);
        assert_eq!(
            project
                .image_recipe(id)
                .unwrap()
                .neutral
                .source_development
                .resolved()
                .unwrap(),
            &development
        );
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mixed.antitone");
    project.save(&path, Save::New).unwrap();
    assert_eq!(Project::load(&path).unwrap(), project);
}

#[test]
fn retained_calibration_survives_source_replacement_and_roundtrip() {
    let mut project = project();
    let input = project.input;
    project.sources.clear();
    serde_json::to_value(&project).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone.json");
    project.save(&path, Save::New).unwrap();
    let mut restored = Project::load(&path).unwrap();
    assert_eq!(restored, project);
    assert_eq!(restored.input, input);
    restored
        .add_source(source("camera B", DMat3::IDENTITY))
        .unwrap();
    serde_json::to_value(&restored).unwrap();
    let mut corrupt = restored.clone();
    let mut invalid = source("camera A", DMat3::ZERO);
    let id = SourceId(corrupt.next_source_id);
    invalid.id = id;
    corrupt.sources.push(invalid);
    corrupt.next_source_id += 1;
    assert!(
        corrupt.save(&path, Save::Replace).is_err(),
        "a structurally valid source list must still reject an invalid camera matrix"
    );
}
