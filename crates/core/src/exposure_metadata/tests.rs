use super::*;
use crate::recipe_fixture::RecipeFixture;
use crate::{
    exposure_reference::{ReferenceExposure, StartingExposure},
    processing::InputSettings,
    project::{Save, Source},
};

fn fixture(path: &std::path::Path) -> (Project, Metadata) {
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    let id = project
        .add_source(Source {
            starting_ev: None,

            id: SourceId(0),
            path: path.to_owned(),

            adjustment_layers: None,
            repairs: Default::default(),
            orientation: Some(Default::default()),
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
            .fixture_recipe(id, [0, 0, 64, 64].into())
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
fn recorded_extreme_ev_round_trips_and_only_digital_processing_requires_a_supported_gain() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let (mut project, _) = fixture(&directory.path().join("source.raw"));
    let id = project.sources[0].id;
    let area = [0, 0, 64, 64].into();
    for ev in [-1000., 1000.] {
        project.source_mut(id).unwrap().starting_ev = Some(ev);
        for input in [InputSettings::default(), InputSettings::Digital {}] {
            project.input = input;
            project.save(&path, Save::Replace).unwrap();
            let loaded = Project::load(&path).unwrap();
            assert_eq!(loaded, project);
            let recipe = loaded.fixture_recipe(id, area).unwrap();
            assert_eq!(
                recipe.neutral.reference,
                Some(ReferenceExposure::Recorded(ev))
            );
            let transform = recipe.neutral.processing_transform();
            if loaded.input.is_negative() {
                assert_eq!(
                    transform.unwrap(),
                    (loaded.input.interpretation(), glam::DMat3::IDENTITY)
                );
            } else {
                assert!(matches!(
                    transform,
                    Err(crate::Error::InvalidParameter(
                        "Digital starting exposure is outside the supported range"
                    ))
                ));
            }
        }
    }
}

#[test]
fn nonnumeric_starting_ev_rejects_the_project() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("malformed.antitone");
    let (project, _) = fixture(&directory.path().join("source.raw"));
    let mut invalid = serde_json::to_value(project).unwrap();
    invalid["sources"][0]["starting_ev"] = "bad EV".into();
    std::fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
}

#[test]
fn save_omits_nonfinite_starting_ev_so_it_reopens_unresolved() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let (mut project, _) = fixture(&directory.path().join("source.raw"));
    let unchanged = project
        .add_source(Source::new(directory.path().join("other.raw")))
        .unwrap();
    project.source_mut(unchanged).unwrap().starting_ev = Some(0.);

    for ev in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        project.sources[0].starting_ev = Some(ev);
        project.save(&path, Save::Replace).unwrap();
        let encoded: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(encoded["sources"][0].get("starting_ev").is_none());
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.sources[0].starting_ev, None);
        assert_eq!(loaded.source(unchanged).unwrap().starting_ev, Some(0.));
    }
}

#[test]
fn the_digital_baseline_follows_the_photo_across_development_and_input_changes() {
    let (mut project, metadata) = fixture(std::path::Path::new("source.raw"));
    let id = project.sources[0].id;
    metadata.apply_to_project(&mut project);
    project.input = InputSettings::default();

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
