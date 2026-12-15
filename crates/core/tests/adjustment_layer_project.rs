#![cfg(feature = "project")]
use antitone::grade::GradeSettings;
use antitone::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage, AdjustmentLayerPipeline},
    geometry::SourcePoint,
    processing::{Calibration, DEFAULT_GAMMA, FilmBaseline, InputSettings, Pipeline, Response},
    project::{AdjustmentLayerId, AdjustmentLayers, Project, Save, Source, SourceId},
};
use glam::{DMat3, DVec3};

fn adjustment() -> AdjustmentLayer {
    AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([-10.25, 20.125]),
            end: SourcePoint([900.5, 20.125]),
        },
        grade: GradeSettings {
            exposure: 1.123456789012345,
            tone: antitone::grade::ToneSettings {
                contrast: 1.2,
                ..Default::default()
            },
            ..GradeSettings::default()
        },
        enabled: true,
        invert: false,
        strength: 0.765432109876543,
    }
}

fn fixture() -> (Project, SourceId) {
    let mut project = Project::default();
    let id = project
        .add_source(Source {
            id: SourceId(0),

            starting_ev: None,
            path: "one.ARW".into(),

            adjustment_layers: Some(antitone::project::AdjustmentLayers::with_default_global()),
            repairs: Default::default(),
            orientation: Some(Default::default()),
            crop: None,
        })
        .unwrap();
    (project, id)
}

fn with_locals() -> (Project, SourceId) {
    let (mut project, id) = fixture();
    let mut layers = AdjustmentLayers::default();
    layers.add("Linear 1".into(), adjustment()).unwrap();
    layers
        .add(
            "Radial 1".into(),
            AdjustmentLayer {
                mask: AdjustmentLayerCoverage::Radial {
                    center: SourcePoint([401.1234567890123, 299.9876543210987]),
                    radii: [201.2345678901234, 87.6543210987654],
                    angle: 0.2345678901234567,
                    feather: 0.6543210987654321,
                },
                invert: true,
                grade: GradeSettings {
                    saturation: antitone::grade::SaturationSettings {
                        amount: 0.6,
                        vibrance: 0.4,
                    },
                    ..GradeSettings::default()
                },
                ..adjustment()
            },
        )
        .unwrap();
    project.source_mut(id).unwrap().adjustment_layers = Some(layers);
    (project, id)
}

#[test]
fn initial_global_layer_is_serialized_as_an_ordinary_layer_and_empty_stacks_roundtrip() {
    let (mut project, id) = fixture();
    let json = serde_json::to_value(&project).unwrap();
    assert_eq!(json["schema"], antitone::project::SCHEMA_VERSION);
    assert!(json["sources"][0].get("photo").is_none());
    let mut malformed = json.clone();
    malformed["sources"][0]["adjustment_layers"][0]["adjustment"]["mask"]["center"] =
        serde_json::json!([0., 0.]);
    assert!(
        serde_json::from_value::<Project>(malformed).is_err(),
        "global coverage must not silently discard unsupported geometry"
    );
    let snapshot = project.source(id).unwrap().grade_snapshot();
    assert_eq!(
        snapshot.layers(),
        &[AdjustmentLayer::global(GradeSettings::default())]
    );
    assert_eq!(serde_json::from_value::<Project>(json).unwrap(), project);
    project
        .source_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap()
        .clear();
    let loaded: Project = serde_json::from_value(serde_json::to_value(&project).unwrap()).unwrap();
    serde_json::to_value(&loaded).unwrap();
    assert!(
        loaded
            .source(id)
            .unwrap()
            .grade_snapshot()
            .layers()
            .is_empty()
    );
}

#[test]
fn source_owned_local_records_roundtrip_exactly_without_recomputing_masks() {
    let (mut project, id) = with_locals();
    let mut other = project.source(id).unwrap().clone();
    other.path = "two.ARW".into();
    other.adjustment_layers = None;
    let other_id = project.add_source(other).unwrap();
    project.sources.reverse();
    let layers = project
        .source_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .move_relative(AdjustmentLayerId(2), AdjustmentLayerId(1), false)
        .unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("grade.json");
    project.save(&path, Save::New).unwrap();
    let loaded = Project::load(&path).unwrap();
    assert_eq!(loaded, project);
    assert_eq!(
        loaded.source(id).unwrap().grade_snapshot(),
        project.source(id).unwrap().grade_snapshot()
    );
    assert!(
        loaded
            .source(other_id)
            .unwrap()
            .grade_snapshot()
            .layers()
            .is_empty()
    );
    let json = serde_json::to_value(&loaded).unwrap();
    let source = json["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|source| source["id"] == id.0)
        .unwrap();
    let layers = source["adjustment_layers"].as_array().unwrap();
    assert_eq!(layers[0]["adjustment"]["mask"]["type"], "radial");
}

#[test]
fn an_empty_stack_roundtrips_without_allocation_history() {
    let mut layers = AdjustmentLayers::default();
    let one = layers.add("First".into(), adjustment()).unwrap();
    let two = layers.add("Second".into(), adjustment()).unwrap();
    layers
        .move_relative(layers.records()[1].id, layers.records()[0].id, false)
        .unwrap();
    layers
        .rename(layers.records()[0].id, "Renamed".into())
        .unwrap();
    assert_eq!(layers.records()[0].id, two);
    layers.remove(one).unwrap();
    layers.remove(two).unwrap();
    let (mut project, id) = fixture();
    project.source_mut(id).unwrap().adjustment_layers = Some(layers);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("empty-layers.json");
    project.save(&path, Save::New).unwrap();
    let mut loaded = Project::load(&path).unwrap();
    let layers = loaded
        .source_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    assert!(layers.records().is_empty());
    assert_eq!(
        layers.add("New session".into(), adjustment()).unwrap(),
        AdjustmentLayerId(1)
    );
}

#[test]
fn invalid_add_remove_and_exhausted_allocator_do_not_mutate_accepted_records() {
    let mut layers = AdjustmentLayers::default();
    layers.add("First".into(), adjustment()).unwrap();
    let before = layers.clone();
    assert!(
        layers
            .edit(AdjustmentLayerId(1), |layer| layer.strength = 2.)
            .is_err()
    );
    assert!(
        layers
            .move_relative(AdjustmentLayerId(1), AdjustmentLayerId(123), true)
            .is_err()
    );
    assert!(
        layers
            .add(
                "Invalid".into(),
                AdjustmentLayer {
                    strength: 2.,
                    ..adjustment()
                }
            )
            .is_err()
    );
    assert!(layers.remove(AdjustmentLayerId(123)).is_err());
    assert_eq!(layers, before);
    let mut last = layers.records()[0].clone();
    last.id = AdjustmentLayerId(u64::MAX);
    layers.insert_above(None, last).unwrap();
    let before = layers.clone();
    assert!(layers.add("Exhausted".into(), adjustment()).is_err());
    assert_eq!(layers, before);
}

#[test]
fn malformed_layer_records_fail_to_parse() {
    let (project, _) = with_locals();
    let original = serde_json::to_value(&project).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let malformed = directory.path().join("malformed-layer.antitone");
    for (pointer, bad) in [
        ("/sources/0/adjustment_layers/0/id", serde_json::json!(0)),
        ("/sources/0/adjustment_layers/1/id", serde_json::json!(1)),
        (
            "/sources/0/adjustment_layers/0/adjustment/strength",
            serde_json::json!(-0.1),
        ),
        (
            "/sources/0/adjustment_layers/0/adjustment/grade/tone/contrast",
            serde_json::json!(2.1),
        ),
        (
            "/sources/0/adjustment_layers/0/adjustment/mask/end",
            serde_json::json!([-10.25, 20.125]),
        ),
        (
            "/sources/0/adjustment_layers/1/adjustment/mask/radii",
            serde_json::json!([0., 1.]),
        ),
        (
            "/sources/0/adjustment_layers/1/adjustment/mask/feather",
            serde_json::json!(2.),
        ),
    ] {
        let mut json = original.clone();
        *json.pointer_mut(pointer).unwrap() = bad;
        std::fs::write(&malformed, serde_json::to_vec(&json).unwrap()).unwrap();
        assert!(Project::load(&malformed).is_err(), "accepted {pointer}");
        assert!(
            serde_json::from_value::<Project>(json).is_err(),
            "{pointer}"
        );
    }
    for pointer in [
        "/sources/0/adjustment_layers/0",
        "/sources/0/adjustment_layers/0/adjustment",
        "/sources/0/adjustment_layers/0/adjustment/mask",
        "/sources/0/adjustment_layers/0/adjustment/grade",
    ] {
        let mut json = original.clone();
        json.pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), serde_json::json!(1));
        assert!(
            serde_json::from_value::<Project>(json).is_err(),
            "accepted unknown field at {pointer}"
        );
    }
    let mut obsolete = original.clone();
    obsolete["sources"][0]["adjustment_layers"] = serde_json::json!({
        "next_id": 3,
        "layers": original["sources"][0]["adjustment_layers"],
    });
    assert!(serde_json::from_value::<Project>(obsolete).is_err());
}

#[test]
fn blank_names_roundtrip_and_processing_ignores_record_metadata() {
    let (project, id) = with_locals();
    let snapshot = project.source(id).unwrap().grade_snapshot();
    let mut external = serde_json::to_value(project).unwrap();
    external["sources"][0]["adjustment_layers"][0]["name"] = " ".into();
    external["sources"][0]["adjustment_layers"][0]["id"] = 3.into();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("blank-label.antitone");
    std::fs::write(&path, serde_json::to_vec(&external).unwrap()).unwrap();
    let mut opened = Project::load(&path).unwrap();
    opened.save(&path, Save::Replace).unwrap();
    assert_eq!(Project::load(&path).unwrap(), opened);
    assert_eq!(serde_json::to_value(&opened).unwrap(), external);

    let source = opened.source_mut(id).unwrap();
    assert_eq!(source.grade_snapshot(), snapshot);
    let layers = source.adjustment_layers.as_mut().unwrap();
    layers
        .move_relative(AdjustmentLayerId(2), AdjustmentLayerId(3), false)
        .unwrap();
    assert_ne!(snapshot, source.grade_snapshot());
    assert_eq!(snapshot.layers()[0], adjustment());
}

#[test]
fn spatial_pipeline_uses_snapshot_and_full_source_pixel_centres() {
    let (mut project, id) = fixture();
    let settings = AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([12., 7.]),
            end: SourcePoint([16., 7.]),
        },
        grade: GradeSettings {
            exposure: 2.,
            ..GradeSettings::default()
        },
        strength: 1.,
        ..adjustment()
    };
    let mut layers = AdjustmentLayers::default();
    layers.add("Exposure".into(), settings).unwrap();
    project.source_mut(id).unwrap().adjustment_layers = Some(layers);
    let snapshot = project.source(id).unwrap().grade_snapshot();
    let calibration = Calibration {
        dmin: DVec3::splat(0.2),
    };
    let input = InputSettings::Film {
        interpretation: antitone::processing::FilmInterpretation::Negative {
            dmin: Some(calibration.dmin),
            response: Response::film(),
            gamma: DEFAULT_GAMMA,
            gamma_balance: Default::default(),
        },
        noise_reduction: Default::default(),
        flat_field: None,
        baseline: Default::default(),
        scan_orientation: Default::default(),
    };
    let roll = FilmBaseline::default();
    let global = Pipeline::new(&input, roll, DMat3::IDENTITY).unwrap();
    let spatial = AdjustmentLayerPipeline::new(&input, roll, snapshot, DMat3::IDENTITY).unwrap();
    project.source_mut(id).unwrap().adjustment_layers = None;
    let scan = DVec3::new(0., 0.1, 0.3);
    let before = global.apply(scan).unwrap();
    for x in 12..16 {
        let t = (f64::from(x) + 0.5 - 12.) / 4.;
        let w = t * t * (3. - 2. * t);
        let after = spatial.apply(scan, [x, 7]).unwrap();
        let expected = before.rgb * (2. * w).exp2();
        for c in 0..3 {
            assert!((after.rgb[c] - expected[c]).abs() <= 2e-12 + 2e-11 * expected[c].abs());
        }
    }
    let empty = project.source(id).unwrap().grade_snapshot();
    let empty = AdjustmentLayerPipeline::new(input, roll, empty, DMat3::IDENTITY).unwrap();
    assert_eq!(empty.apply(scan, [12, 7]).unwrap(), before);
}
