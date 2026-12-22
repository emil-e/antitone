#![cfg(feature = "project")]

use antitone::{
    project::{Project, Save, Source, SourceId},
    repair::{RepairId, RepairMask, RepairOrigin, RepairSet, evaluate, nearest_offset},
};
use serde_json::json;

fn fixture() -> (Project, SourceId) {
    let mut project = Project::default();
    let id = project
        .add_source(Source {
            id: SourceId(0),

            starting_ev: None,
            path: "negative.ARW".into(),

            repairs: RepairSet::default(),
            adjustment_layers: Some(antitone::project::AdjustmentLayers::with_default_global()),
            orientation: Some(Default::default()),
            crop: None,
        })
        .unwrap();
    (project, id)
}

fn with_repairs() -> (Project, SourceId) {
    let (mut project, id) = fixture();
    let set = &mut project.source_mut(id).unwrap().repairs;
    // Keep the declared rectangle, including blank margins, holes and disconnected pixels.
    let bits = vec![
        false, true, false, false, true, true, false, false, false, false, false, true,
    ];
    set.insert(
        RepairMask::new([60, 60], [4, 3], bits).unwrap(),
        RepairOrigin::Manual,
        [64, 0],
    )
    .unwrap();
    set.insert(
        RepairMask::new([61, 60], [2, 2], vec![true; 4]).unwrap(),
        RepairOrigin::Detected,
        [-40, 30],
    )
    .unwrap();
    (project, id)
}

#[test]
fn exact_instructions_and_empty_repair_arrays_roundtrip() {
    let (project, id) = with_repairs();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("repairs.antitone");
    project.save(&path, Save::New).unwrap();
    let mut loaded = Project::load(&path).unwrap();
    assert_eq!(loaded, project);

    let mut wire: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let stored = &wire["sources"][0]["repairs"];
    let repairs = stored.as_array().unwrap();
    assert_eq!(repairs.len(), 2);
    let repair = &repairs[0];
    assert!(repair.get("enabled").is_none());
    assert_eq!(repair["offset"], json!([64, 0]));
    let mask = &repair["mask"];
    assert_eq!(mask["runs"], json!([[1, 1], [4, 2], [11, 1]]));
    assert_eq!(mask["origin"], json!([60, 60]));
    assert_eq!(mask["size"], json!([4, 3]));
    assert!(mask.get("bits").is_none());

    let repair = wire["sources"][0]["repairs"][0].as_object_mut().unwrap();
    let mask = repair.remove("mask").unwrap();
    repair.insert("support".into(), mask);
    let legacy = directory.path().join("legacy-repair.antitone");
    std::fs::write(&legacy, serde_json::to_vec(&wire).unwrap()).unwrap();
    assert!(Project::load(&legacy).is_err());

    let set = &mut loaded.source_mut(id).unwrap().repairs;
    let removed = set.remove(RepairId(2)).unwrap();
    let replacement = set
        .insert(removed.mask, removed.origin, removed.offset)
        .unwrap();
    assert_eq!(replacement, RepairId(2));
    set.clear();
    loaded.save(&path, Save::Replace).unwrap();
    let mut reopened = Project::load(&path).unwrap();
    let next = reopened
        .source_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([60, 60], [1, 1], vec![true]).unwrap(),
            RepairOrigin::Manual,
            [64, 0],
        )
        .unwrap();
    assert_eq!(next, RepairId(1));
    serde_json::to_value(&reopened).unwrap();
}

#[test]
fn malformed_repair_sets_reject_during_deserialization() {
    let (project, _) = with_repairs();
    let directory = tempfile::tempdir().unwrap();
    let malformed = directory.path().join("malformed-repairs.antitone");
    let baseline = serde_json::to_value(&project).unwrap();
    let changes = [
        ("/sources/0/repairs/0/id", json!(0)),
        ("/sources/0/repairs/1/id", json!(1)),
        ("/sources/0/repairs/0/mask/runs", json!([])),
        ("/sources/0/repairs/0/mask/runs", json!([[1, 0]])),
        ("/sources/0/repairs/0/mask/runs", json!([[1, 2], [2, 2]])),
        ("/sources/0/repairs/0/mask/runs", json!([[1, 2], [3, 1]])),
        ("/sources/0/repairs/0/mask/runs", json!([[4, 1], [1, 1]])),
        ("/sources/0/repairs/0/mask/runs", json!([[11, 2]])),
        ("/sources/0/repairs/0/mask/runs", json!([[1, u32::MAX]])),
        ("/sources/0/repairs/0/mask/size", json!([u32::MAX, 2])),
        ("/sources/0/repairs/0/mask/size", json!([513, 512])),
        ("/sources/0/repairs/0/mask/origin", json!([u32::MAX, 1])),
        ("/sources/0/repairs/0/origin", json!("future_detector")),
        (
            "/sources/0/repairs/0/mask",
            json!({"origin": [20, 20], "size": [300, 300], "runs": [[0, 65537]]}),
        ),
        ("/sources/0/repairs/0/mask/size", json!([0, 3])),
        ("/sources/0/repairs/0/offset", json!({"unknown": 1})),
    ];

    for (pointer, value) in changes {
        let mut wire = baseline.clone();
        *wire.pointer_mut(pointer).unwrap() = value;
        std::fs::write(&malformed, serde_json::to_vec(&wire).unwrap()).unwrap();
        assert!(Project::load(&malformed).is_err(), "{pointer}");
        assert!(
            serde_json::from_value::<RepairSet>(wire["sources"][0]["repairs"].clone()).is_err(),
            "standalone repair set accepted {pointer}"
        );
    }
}

#[test]
fn all_repair_fields_are_required_and_unknown_fields_reject() {
    let (project, _) = with_repairs();
    let baseline = serde_json::to_value(&project).unwrap();
    for pointer in [
        "/sources/0",
        "/sources/0/repairs/0",
        "/sources/0/repairs/0/mask",
    ] {
        let object = baseline.pointer(pointer).unwrap().as_object().unwrap();
        let required: Vec<_> = if pointer == "/sources/0" {
            vec!["repairs".to_owned()]
        } else {
            object.keys().cloned().collect()
        };

        for key in required {
            let mut wire = baseline.clone();
            wire.pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .remove(&key);
            assert!(
                serde_json::from_value::<Project>(wire).is_err(),
                "{pointer}/{key}"
            );
        }

        let mut wire = baseline.clone();
        wire.pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("unknown".into(), json!(true));
        assert!(
            serde_json::from_value::<Project>(wire).is_err(),
            "{pointer}"
        );
    }
}

#[test]
fn legacy_enabled_and_last_id_are_not_accepted_in_current_projects() {
    let (project, _) = with_repairs();
    let mut wire = serde_json::to_value(project).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("obsolete.antitone");

    let mut enabled = wire.clone();
    enabled["sources"][0]["repairs"][0]["enabled"] = json!(false);
    std::fs::write(&path, serde_json::to_vec(&enabled).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());

    wire["sources"][0]["repairs"] = json!({
        "last_id": 2,
        "repairs": wire["sources"][0]["repairs"]
    });
    std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
}

#[test]
fn schema_five_reports_unsupported_schema_instead_of_missing_repair_state() {
    let (project, _) = fixture();
    let mut wire = serde_json::to_value(project).unwrap();
    wire["schema"] = json!(5);
    wire["sources"][0]
        .as_object_mut()
        .unwrap()
        .remove("repairs");
    let error = serde_json::from_value::<Project>(wire).unwrap_err();
    assert!(
        error.to_string().contains("unsupported project schema"),
        "{error}"
    );
}

#[test]
fn exhausted_allocator_is_retained_but_cannot_wrap_or_reuse_an_id() {
    let (project, id) = with_repairs();
    let mut wire = serde_json::to_value(&project).unwrap();
    wire["sources"][0]["repairs"][1]["id"] = json!(u64::MAX);
    let mut loaded: Project = serde_json::from_value(wire).unwrap();
    serde_json::to_value(&loaded).unwrap();
    let before = loaded.clone();
    assert!(
        loaded
            .source_mut(id)
            .unwrap()
            .repairs
            .insert(
                RepairMask::new([300, 60], [1, 1], vec![true]).unwrap(),
                RepairOrigin::Manual,
                [64, 0]
            )
            .is_err()
    );
    assert_eq!(loaded, before);
}

#[test]
fn saved_mask_and_donor_compatibility_depends_on_the_acquired_raster() {
    let (mut project, id) = with_repairs();
    let active = [0, 0, 864, 576].into();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("repairs.antitone");
    let repairs = &mut project.source_mut(id).unwrap().repairs;
    repairs.require_area(active).unwrap();
    repairs.set_offset(RepairId(1), [900, 0]).unwrap();

    project.save(&path, Save::New).unwrap();
    let loaded = Project::load(&path).unwrap();
    assert_eq!(loaded, project);
    let repairs = &loaded.source(id).unwrap().repairs;
    assert!(matches!(
        repairs.require_area(active),
        Err(antitone::Error::InvalidParameter("donor outside source"))
    ));
    assert!(matches!(
        repairs.require_area([100, 100, 400, 400].into()),
        Err(antitone::Error::InvalidParameter(
            "repair mask is outside the source"
        ))
    ));
}

#[test]
fn stored_offset_reproduces_donors_and_f32_bits() {
    let (project, id) = with_repairs();
    let source = project.source(id).unwrap();
    let base = |[x, y]: [u32; 2]| Ok([x as f32 * 0.001 - 0.2, y as f32 * 0.002, 2.]);
    let offset = source.repairs.repairs()[0].offset;
    let before = evaluate(
        &source.repairs.repairs()[0],
        [12, 12, 864, 576].into(),
        base,
    )
    .unwrap();

    let wire = serde_json::to_vec(&project).unwrap();
    let loaded: Project = serde_json::from_slice(&wire).unwrap();
    serde_json::to_value(&loaded).unwrap();
    let source = loaded.source(id).unwrap();
    assert_eq!(source.repairs.repairs()[0].offset, offset);
    let after = evaluate(
        &source.repairs.repairs()[0],
        [12, 12, 864, 576].into(),
        base,
    )
    .unwrap();
    assert_eq!(before.donors, after.donors);
    assert_eq!(
        before
            .pixels()
            .map(|(p, v)| (p, v.map(f32::to_bits)))
            .collect::<Vec<_>>(),
        after
            .pixels()
            .map(|(p, v)| (p, v.map(f32::to_bits)))
            .collect::<Vec<_>>()
    );
}

#[test]
fn uneven_36_photo_roll_with_fragmented_masks_saves_beyond_the_former_eight_mib_limit() {
    let (mut project, id) = fixture();
    let template = project.source(id).unwrap().clone();
    for index in 1..36 {
        let mut source = template.clone();
        source.path = format!("photo-{index}.ARW").into();
        project.add_source(source).unwrap();
    }
    for source in project.sources.iter_mut().take(3) {
        for index in 0..6 {
            let bits = (0..128 * 128)
                .map(|i| (i % 128 + i / 128) % 2 == 0)
                .collect();
            let support = RepairMask::new(
                [20 + (index % 3) * 140, 20 + (index / 3) * 140],
                [128, 128],
                bits,
            )
            .unwrap();
            let active: antitone::geometry::SourceRegion = [12, 12, 864, 576].into();
            let offset = nearest_offset(&support, active).unwrap();
            source
                .repairs
                .insert(support, RepairOrigin::Manual, offset)
                .unwrap();
        }
    }

    let heavily_repaired = &mut project.sources[3];
    for index in 0..3000 {
        let support = RepairMask::new(
            [20 + (index % 80) * 10, 20 + (index / 80) * 10],
            [1, 1],
            vec![true],
        )
        .unwrap();
        let active: antitone::geometry::SourceRegion = [12, 12, 864, 576].into();
        let offset = nearest_offset(&support, active).unwrap();
        heavily_repaired
            .repairs
            .insert(support, RepairOrigin::Manual, offset)
            .unwrap();
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    project.save(&path, Save::New).unwrap();
    assert!(std::fs::metadata(&path).unwrap().len() > 8 * 1024 * 1024);
    assert_eq!(Project::load(&path).unwrap(), project);
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
}
