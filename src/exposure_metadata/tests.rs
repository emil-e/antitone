use super::*;
use crate::{
    exposure_reference::{ReferenceExposure, StartingExposure},
    processing::InputSettings,
    project::{DevelopmentWhiteBalance, Save, Source},
};

fn fixture(path: &std::path::Path) -> (Project, Metadata) {
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    let id = project
        .add_source(Source {
            capture_time: None,
            starting_ev: None,

            id: SourceId(0),
            path: path.to_owned(),
            white_balance: Some(crate::project::RecordedWhiteBalance {
                mode: DevelopmentWhiteBalance::AsShot,
                gains: [1.; 4],
            }),

            adjustment_layers: None,
            repairs: Default::default(),
            orientation: Default::default(),
            crop: None,
        })
        .unwrap();
    let metadata = Metadata {
        entries: vec![Entry {
            source: id,
            reference: ReferenceExposure::Matched(StartingExposure {
                ev: 1.3,
                samples: 1024,
                spread: 0.2,
            }),
        }],
    };
    (project, metadata)
}

#[test]
fn starting_ev_round_trips_as_one_optional_number_on_its_source() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let (mut project, mut metadata) = fixture(&directory.path().join("source.raw"));
    let id = project.sources[0].id;
    for expected in [None, Some(1.3), Some(0.)] {
        if expected == Some(0.) {
            metadata.entries[0].reference = ReferenceExposure::Unavailable(
                crate::exposure_reference::UnavailableReference::NoUsablePreview,
            );
        }
        if expected.is_some() {
            metadata.apply_to_project(&mut project);
        }
        project.save(&path, Save::Replace).unwrap();
        let encoded: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(encoded.get("exposure_metadata").is_none());
        assert_eq!(
            encoded["sources"][0]
                .get("starting_ev")
                .and_then(|v| v.as_f64()),
            expected
        );
        let mut loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.sources[0].starting_ev, expected);
        let reference = loaded
            .image_recipe(id, [0, 0, 64, 64].into())
            .unwrap()
            .neutral
            .reference;
        assert_eq!(reference, expected.map(ReferenceExposure::Recorded));
        let facts = Metadata::take_from_project(&mut loaded);
        assert!(loaded.sources[0].starting_ev.is_none());
        assert_eq!(
            facts.entries.first().map(|entry| entry.reference.ev()),
            expected
        );
    }
}

#[test]
fn invalid_optional_starting_ev_does_not_discard_accepted_controls() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let (mut project, _) = fixture(&directory.path().join("source.raw"));
    project.roll.exposure = 0.5;
    let value = serde_json::to_value(&project).unwrap();
    for invalid in [serde_json::json!(1000.), serde_json::json!("bad EV")] {
        let mut changed = value.clone();
        changed["sources"][0]["starting_ev"] = invalid;
        std::fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
        assert_eq!(Project::load(&path).unwrap(), project);
    }
}

#[test]
fn the_digital_baseline_follows_the_photo_across_development_and_input_changes() {
    let (mut project, metadata) = fixture(std::path::Path::new("source.raw"));
    let id = project.sources[0].id;
    metadata.apply_to_project(&mut project);
    project.input = InputSettings::default();
    project.sources[0].white_balance.as_mut().unwrap().gains[0] = 1.1;
    assert_eq!(
        Metadata::take_from_project(&mut project).entries[0]
            .reference
            .ev(),
        1.3
    );
    project.remove_from_filmstrip(id).unwrap();
    metadata.apply_to_project(&mut project);
    assert!(project.sources.is_empty());
    assert!(metadata.for_project(&project).entries.is_empty());
}

#[cfg(feature = "raw")]
#[test]
fn undo_branch_reusing_a_numeric_photo_id_does_not_inherit_another_photos_initialization() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.raw");
    let second = directory.path().join("second.raw");
    let (project, metadata) = fixture(&first);
    let id = project.sources[0].id;
    let store = Store::restored(&metadata, |_| Some(first.clone()));
    assert!(store.memo(id, &second).get().is_none());
    assert!(
        store
            .snapshot(&project, |_| Some(second.clone()))
            .entries
            .is_empty()
    );
    assert_eq!(
        store.get(id, &first),
        Some(metadata.entries[0].reference.clone())
    );
}
