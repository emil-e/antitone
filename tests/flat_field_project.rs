#![cfg(feature = "project")]
use antitone::adjustment_layers::AdjustmentLayerSettings;
use antitone::{
    flat_field::{FlatField, FlatFieldSettings},
    processing::{DEFAULT_GAMMA, InputSettings, NegativeInput, Response},
    project::{Project, Save, Source, SourceId},
};
use glam::DVec3;
use std::sync::Arc;

fn fixture() -> Project {
    let mut project = Project {
        input: InputSettings::Film {
            interpretation: antitone::processing::FilmInterpretation::Negative {
                dmin: Some(DVec3::splat(0.2)),
                dmax: Some(DVec3::splat(0.001)),
                response: Response::film(),
                gamma: DEFAULT_GAMMA,
                gamma_balance: Default::default(),
            },
            noise_reduction: Default::default(),
            flat_field: None,
        },
        ..Project::default()
    };
    let source = Source {
        capture_time: None,
        starting_ev: None,

        id: SourceId(0),
        path: "photo.ARW".into(),
        white_balance: Some(antitone::project::RecordedWhiteBalance {
            mode: antitone::project::DevelopmentWhiteBalance::Unity,
            gains: [1.; 4],
        }),

        adjustment_layers: Some(antitone::project::AdjustmentLayers::with_global(
            AdjustmentLayerSettings::default(),
        )),
        repairs: Default::default(),
        orientation: Default::default(),
        crop: None,
    };
    let id = project.add_source(source).unwrap();
    let map = Arc::new(
        FlatField::from_nodes(
            [30, 30, 760, 550],
            [2, 2],
            vec![
                DVec3::new(0.932345678912345, 1.01, 0.98),
                DVec3::new(1.2, 1.3, 1.1),
                DVec3::ONE,
                DVec3::splat(1.1),
            ],
        )
        .unwrap(),
    );
    *project.input.flat_field_mut().unwrap() = Some(FlatFieldSettings::new(
        project.source(id).unwrap().path.clone(),
        map,
    ));
    project
}

#[test]
fn reference_provenance_stores_only_the_filename() {
    let mut project = fixture();
    let map = project.input.flat_field().unwrap().map.clone();
    let reference = std::path::Path::new("outside-the-roll").join("light.ARW");
    let settings = FlatFieldSettings::new(reference, map);
    assert_eq!(settings.reference_name, "light.ARW");
    *project.input.flat_field_mut().unwrap() = Some(settings);
    let json = serde_json::to_string(&project).unwrap();
    assert!(!json.contains("outside-the-roll"));
    let reopened: Project = serde_json::from_str(&json).unwrap();
    assert_eq!(
        reopened.input.flat_field().unwrap().reference_name,
        "light.ARW"
    );
}

#[test]
fn map_roundtrip_is_exact_and_does_not_require_reference_file_or_resample_rgb() {
    let mut project = fixture();
    let correction = project.input.flat_field().cloned();
    let calibration = project.calibration().unwrap();
    project.orientation.turn_clockwise();
    project.orientation.flip_horizontal = true;
    project.sources[0]
        .orientation
        .get_or_insert_default()
        .turn_counterclockwise();
    project.sources[0]
        .orientation
        .get_or_insert_default()
        .flip_vertical = true;
    project.sources[0].crop = Some(antitone::crop::Crop {
        center: [412., 312.],
        size: [420, 310],
        angle: 0.27,
    });
    serde_json::to_value(&project).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("roll.antitone.json");
    project.save(&path, Save::New).unwrap();
    let reopened = Project::load(&path).unwrap();
    assert_eq!(reopened, project);
    assert_eq!(reopened.input.flat_field(), correction.as_ref());
    assert_eq!(reopened.calibration().unwrap(), calibration);
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(stored.get("flat_field").is_none());
    let saved = &stored["input"]["flat_field"];
    assert_eq!(
        *saved,
        serde_json::to_value(correction.as_ref().unwrap()).unwrap()
    );

    let mut obsolete = stored.clone();
    obsolete["input"]["flat_field"]["enabled"] = serde_json::json!(false);
    std::fs::write(&path, serde_json::to_vec(&obsolete).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());

    let mut top_level = stored;
    let field = top_level["input"]
        .as_object_mut()
        .unwrap()
        .remove("flat_field")
        .unwrap();
    top_level["flat_field"] = field;
    std::fs::write(&path, serde_json::to_vec(&top_level).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
    let mut plain = project;
    *plain.input.flat_field_mut().unwrap() = None;
    assert_eq!(plain.calibration().unwrap(), calibration);
    let json = serde_json::to_string(&plain).unwrap();
    assert!(!json.contains("flat_field"));
    assert_eq!(serde_json::from_str::<Project>(&json).unwrap(), plain);
}

#[test]
fn map_and_development_validate_independently() {
    let project = fixture();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("correction.antitone");
    let mut changed = project.clone();
    changed
        .input
        .flat_field_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .reference_name = "reference.ARW".into();
    changed.save(&path, Save::New).unwrap();
    changed = project.clone();
    changed.sources[0].white_balance.as_mut().unwrap().gains[0] = 2.;
    assert!(changed.save(&path, Save::Replace).is_err());
    changed = project.clone();
    changed
        .input
        .flat_field_mut()
        .unwrap()
        .as_mut()
        .unwrap()
        .map =
        Arc::new(FlatField::from_nodes([0, 0, 10, 10], [2, 2], vec![DVec3::ONE; 4]).unwrap());
    changed.save(&path, Save::Replace).unwrap();
    changed = project.clone();
    let mut other = changed.sources[0].clone();

    other.path = "other.ARW".into();
    changed.add_source(other).unwrap();
    changed.save(&path, Save::Replace).unwrap();
    let mut json = serde_json::to_value(&project).unwrap();
    json["input"]["flat_field"]["map"]["size"] = serde_json::json!([0, 2]);
    assert!(serde_json::from_value::<Project>(json).is_err());
}

#[test]
fn dense_calibration_remains_usable_with_or_without_correction() {
    use antitone::processing::{Inversion, Response};

    let directory = tempfile::tempdir().unwrap();
    for (index, (anchor_scale, flat_gain)) in [
        (2. * std::f64::consts::SQRT_2, 1.),
        (1., 2. * std::f64::consts::SQRT_2),
        (2. * std::f64::consts::SQRT_2, 1.1),
    ]
    .into_iter()
    .enumerate()
    {
        let mut project = fixture();
        *project.input.flat_field_mut().unwrap() = None;
        if flat_gain > 1. {
            let map = Arc::new(
                FlatField::from_nodes([30, 30, 760, 550], [2, 2], vec![DVec3::splat(flat_gain); 4])
                    .unwrap(),
            );
            *project.input.flat_field_mut().unwrap() =
                Some(FlatFieldSettings::new(project.sources[0].path.clone(), map));
        }

        let floor = anchor_scale * flat_gain / 65535.;
        if let InputSettings::Film {
            interpretation:
                antitone::processing::FilmInterpretation::Negative {
                    dmin,
                    dmax,
                    gamma,
                    response,
                    ..
                },
            ..
        } = &mut project.input
        {
            *dmin = Some(DVec3::splat(2.));
            *dmax = Some(DVec3::splat(floor * 1.01));
            *gamma = 0.1;
            *response = Response {
                toe: 1.,
                shoulder: 0.02,
            };
        }
        let negative = project.input.negative_input().unwrap();
        let native = negative.calibration;
        // Dense anchors remain usable without tying the curve domain to correction strength.
        let expected = Inversion::new(negative)
            .unwrap()
            .apply(DVec3::ZERO)
            .unwrap();
        assert!(expected.rgb.is_finite() && expected.rgb.min_element() > 1.);
        Inversion::new(NegativeInput {
            calibration: native,
            ..negative
        })
        .unwrap();
        serde_json::to_value(&project).unwrap();

        let path = directory.path().join(format!("floor-{index}.antitone"));
        project.save(&path, Save::New).unwrap();
        assert_eq!(Project::load(&path).unwrap(), project);

        if flat_gain == 1. {
            let mut native_source = project.sources[0].clone();
            native_source.path = "native.ARW".into();
            let mut mixed = project.clone();
            mixed.add_source(native_source).unwrap();
            serde_json::to_value(&mixed).unwrap();
            assert_eq!(mixed.input, project.input);
            project.sources.clear();
            *project.input.flat_field_mut().unwrap() = None;
            serde_json::to_value(&project).unwrap();
            assert_eq!(
                Inversion::new(project.input.negative_input().unwrap())
                    .unwrap()
                    .apply(DVec3::ZERO)
                    .unwrap(),
                expected
            );
        }
    }
}

#[test]
fn digital_roundtrips_without_correction_and_rejects_a_flat_field_key() {
    let mut project = fixture();
    let field = serde_json::to_value(project.input.flat_field().unwrap()).unwrap();
    project.input = InputSettings::Digital {};
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("digital.antitone.json");
    project.save(&path, Save::New).unwrap();
    let reopened = Project::load(&path).unwrap();
    assert_eq!(reopened, project);
    assert!(
        reopened
            .image_recipe(reopened.sources[0].id, [12, 12, 800, 600].into())
            .unwrap()
            .neutral
            .correction
            .is_none()
    );

    let mut stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored["input"], serde_json::json!({"kind": "digital"}));
    stored["input"]["flat_field"] = field;
    std::fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
    let error = Project::load(&path).unwrap_err().to_string();
    assert!(error.contains("unknown field `flat_field`"), "{error}");
}

#[test]
fn film_recipes_capture_the_same_map_for_independent_active_areas() {
    let mut project = fixture();
    let mut other = project.sources[0].clone();
    other.path = "larger-same-camera.ARW".into();

    project.add_source(other).unwrap();

    let map = &project.input.flat_field().unwrap().map;
    for (id, area) in project
        .source_ids()
        .zip([[12, 12, 800, 600], [12, 12, 1000, 800]])
    {
        let correction = project
            .image_recipe(id, area.into())
            .unwrap()
            .neutral
            .correction
            .unwrap();
        assert!(Arc::ptr_eq(&correction, map));
    }
}

#[test]
fn removing_a_photo_deletes_its_record_without_removing_the_map() {
    let mut project = fixture();
    let id = project.sources[0].id;
    project.remove_from_filmstrip(id).unwrap();
    serde_json::to_value(&project).unwrap();
    assert!(project.sources.is_empty());
    assert!(project.input.flat_field().is_some());
    assert!(project.source(id).is_err());
}
