use crate::project::{Project, Source};
use crate::recipe_fixture::RecipeFixture;
use crate::{
    exposure_reference::ReferenceExposure,
    processing::InputSettings,
    project::{Photo, Save},
};

fn fixture(path: &std::path::Path) -> Project {
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    project
        .add_photo(Photo {
            adjustment_layers: None,
            orientation: Some(Default::default()),
            ..Photo::from_capture(path.to_owned())
        })
        .unwrap();
    project
}

#[test]
fn starting_ev_round_trips_as_one_optional_number_on_its_capture() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let mut project = fixture(&directory.path().join("source.raw"));
    let id = project.photos[0].id;
    for expected in [None, Some(1.3), Some(0.)] {
        project.photos[0].source.set_starting_ev(expected);
        project.save(&path, Save::Replace).unwrap();
        let encoded: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(encoded.get("exposure_metadata").is_none());
        assert_eq!(
            encoded["photos"][0]["source"]
                .get("starting_ev")
                .and_then(|v| v.as_f64()),
            expected
        );
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.photos[0].source.starting_ev(), expected);
        let reference = loaded
            .fixture_recipe(id, [0, 0, 64, 64].into())
            .unwrap()
            .neutral
            .starting_exposure()
            .cloned();
        assert_eq!(reference, expected.map(ReferenceExposure::Recorded));
    }
}

#[test]
fn recorded_extreme_ev_round_trips_and_only_digital_processing_requires_a_supported_gain() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let mut project = fixture(&directory.path().join("source.raw"));
    let id = project.photos[0].id;
    let area = [0, 0, 64, 64].into();
    for ev in [-1000., 1000.] {
        project
            .photo_mut(id)
            .unwrap()
            .source
            .set_starting_ev(Some(ev));
        for input in [InputSettings::default(), InputSettings::Digital {}] {
            project.input = input;
            project.save(&path, Save::Replace).unwrap();
            let loaded = Project::load(&path).unwrap();
            assert_eq!(loaded, project);
            let recipe = loaded.fixture_recipe(id, area).unwrap();
            assert_eq!(
                recipe.neutral.starting_exposure().cloned(),
                (!loaded.input.is_negative()).then_some(ReferenceExposure::Recorded(ev))
            );
            let transform = recipe.neutral.processing_transform();
            if loaded.input.is_negative() {
                assert_eq!(
                    transform.unwrap(),
                    (loaded.input.interpretation(), glam::DMat3::IDENTITY.into())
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
fn rgb_source_uses_zero_baseline_without_rewriting_constituent_exposures() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("rgb.antitone");
    let mut project = fixture(&directory.path().join("placeholder.raw"));
    let source = Source::Rgb {
        inputs: Box::new([
            Source::capture("red.raw".into()),
            Source::capture("green.raw".into()),
            Source::capture("blue.raw".into()),
        ]),
    };
    project.photos[0].source = source;
    for (capture, ev) in project.photos[0]
        .source
        .captures_mut()
        .zip([Some(1.25), None, Some(-2.)])
    {
        capture.starting_ev = ev;
    }

    assert_eq!(project.photos[0].source.starting_ev(), Some(0.));
    assert_eq!(project.photos[0].source.take_starting_ev(), None);
    project.photos[0].source.set_starting_ev(Some(9.));
    project.save(&path, Save::Replace).unwrap();
    let encoded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        encoded["photos"][0]["source"]["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|source| source
                .get("starting_ev")
                .and_then(serde_json::Value::as_f64))
            .collect::<Vec<_>>(),
        [Some(1.25), None, Some(-2.)]
    );
    let loaded = Project::load(&path).unwrap();
    assert_eq!(loaded.photos[0].source.starting_ev(), Some(0.));
    assert_eq!(
        loaded
            .fixture_recipe(loaded.photos[0].id, [0, 0, 64, 64].into())
            .unwrap()
            .neutral
            .starting_exposure(),
        Some(&ReferenceExposure::Recorded(0.))
    );
    assert_eq!(loaded.photos[0].source, project.photos[0].source);
}

#[test]
fn nonnumeric_starting_ev_rejects_the_project() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("malformed.antitone");
    let project = fixture(&directory.path().join("source.raw"));
    let mut invalid = serde_json::to_value(project).unwrap();
    invalid["photos"][0]["source"]["starting_ev"] = "bad EV".into();
    std::fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
}

#[test]
fn save_omits_nonfinite_starting_ev_so_it_reopens_unresolved() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let mut project = fixture(&directory.path().join("source.raw"));
    let unchanged = project
        .add_photo(Photo::from_capture(directory.path().join("other.raw")))
        .unwrap();
    project
        .photo_mut(unchanged)
        .unwrap()
        .source
        .set_starting_ev(Some(0.));

    for ev in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        project.photos[0].source.set_starting_ev(Some(ev));
        project.save(&path, Save::Replace).unwrap();
        let encoded: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(encoded["photos"][0]["source"].get("starting_ev").is_none());
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.photos[0].source.starting_ev(), None);
        assert_eq!(
            loaded.photo(unchanged).unwrap().source.starting_ev(),
            Some(0.)
        );
    }
}
