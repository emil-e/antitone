use antitone::{
    color::Balance,
    processing::{DEFAULT_GAMMA, InputSettings, Response},
    project::{Project, Save},
};
use glam::DVec3;

fn project() -> Project {
    Project {
        input: InputSettings::Film {
            interpretation: antitone::processing::FilmInterpretation::Negative {
                dmin: Some(DVec3::new(
                    0.1685663501546697,
                    0.13359162596075455,
                    0.11715123642832656,
                )),
                response: Response::film(),
                gamma: DEFAULT_GAMMA,
                gamma_balance: Balance::default(),
            },
            noise_reduction: Default::default(),
            flat_field: None,
            baseline: Default::default(),
            scan_orientation: Default::default(),
        },
        ..Project::default()
    }
}

#[test]
fn film_baseline_and_scan_orientation_are_not_accepted_for_digital() {
    let mut film = project();
    film.input.film_baseline_mut().unwrap().exposure = 0.75;
    film.input.film_baseline_mut().unwrap().wb.tint = -0.3;
    film.input.scan_orientation_mut().unwrap().turn_clockwise();

    let wire = serde_json::to_value(&film).unwrap();
    assert_eq!(wire["input"]["baseline"]["exposure"], 0.75);
    assert_eq!(wire["input"]["scan_orientation"]["turns"], "one");
    assert!(wire.get("roll").is_none());
    assert!(wire.get("orientation").is_none());
    assert_eq!(
        serde_json::from_value::<Project>(wire.clone()).unwrap(),
        film
    );

    let mut digital = Project {
        input: InputSettings::Digital {},
        ..Project::default()
    };
    assert!(digital.input.film_baseline_mut().is_none());
    assert!(digital.input.scan_orientation_mut().is_none());
    let digital = serde_json::to_value(&digital).unwrap();
    assert_eq!(digital["input"], serde_json::json!({"kind": "digital"}));
    for field in ["baseline", "scan_orientation"] {
        let mut malformed = digital.clone();
        malformed["input"][field] = wire["input"][field].clone();
        assert!(
            serde_json::from_value::<Project>(malformed).is_err(),
            "{field}"
        );
    }
}

#[test]
fn either_film_baseline_control_or_scan_orientation_alone_counts_as_authored() {
    fn exposure(input: &mut InputSettings) {
        input.film_baseline_mut().unwrap().exposure = 0.25;
    }
    fn white_balance(input: &mut InputSettings) {
        input.film_baseline_mut().unwrap().wb.tint = -0.25;
    }
    fn orientation(input: &mut InputSettings) {
        input
            .scan_orientation_mut()
            .unwrap()
            .turn_counterclockwise();
    }

    for author in [
        exposure as fn(&mut InputSettings),
        white_balance,
        orientation,
    ] {
        let mut input = InputSettings::default();
        assert!(!input.has_stage_settings());
        author(&mut input);
        assert!(input.has_stage_settings());
    }
}

fn negative(project: &Project) -> &InputSettings {
    assert!(project.input.is_negative());
    &project.input
}

#[test]
fn camera_model_roundtrips_explicit_response_and_rejects_missing_or_unknown_shape() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.antitone.json");
    let mut film = project();
    assert_eq!(
        match negative(&film) {
            InputSettings::Film {
                interpretation: antitone::processing::FilmInterpretation::Negative { response, .. },
                ..
            } => *response,
            InputSettings::Digital {} => unreachable!(),
        },
        Response::film()
    );
    for response in [
        Response::film(),
        Response {
            toe: 2.543210987654321,
            shoulder: 0.003210987654321,
        },
    ] {
        if let InputSettings::Film {
            interpretation:
                antitone::processing::FilmInterpretation::Negative {
                    response: selected, ..
                },
            ..
        } = &mut film.input
        {
            *selected = response;
        }
        film.save(&path, Save::Replace).unwrap();
        assert_eq!(Project::load(&path).unwrap(), film);
        let mut missing = serde_json::to_value(&film).unwrap();
        missing["input"]["interpretation"]
            .as_object_mut()
            .unwrap()
            .remove("response");
        assert!(serde_json::from_value::<Project>(missing).is_err());
        let mut unknown = serde_json::to_value(&film).unwrap();
        unknown["input"]["interpretation"]["response"]["kind"] = "unknown".into();
        assert!(serde_json::from_value::<Project>(unknown).is_err());
        let mut unknown = serde_json::to_value(&film).unwrap();
        unknown["input"]["interpretation"]["response"]["unexpected"] = true.into();
        assert!(serde_json::from_value::<Project>(unknown).is_err());
    }
}

#[test]
fn inactive_noise_reduction_retains_its_grain_size_until_an_amount_is_nonzero() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("noise-reduction.antitone");
    let mut film = project();
    let InputSettings::Film {
        noise_reduction, ..
    } = &mut film.input
    else {
        unreachable!("film fixture");
    };
    noise_reduction.grain_size = 16.;
    let disabled = *noise_reduction;
    film.save(&path, Save::New).unwrap();
    let restored = Project::load(&path).unwrap();
    assert_eq!(restored.input.noise_reduction(), Some(disabled));

    let mut wire = serde_json::to_value(&restored).unwrap();
    for amount in ["luminance", "chroma"] {
        let mut active = wire.clone();
        active["input"]["noise_reduction"][amount] = 0.25.into();
        std::fs::write(&path, serde_json::to_vec(&active).unwrap()).unwrap();
        assert!(Project::load(&path).is_err(), "{amount}");
    }
    wire["input"]["noise_reduction"]["grain_size"] = serde_json::Value::Null;
    std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());

    let InputSettings::Film {
        noise_reduction, ..
    } = &mut film.input
    else {
        unreachable!("film fixture");
    };
    noise_reduction.grain_size = f64::NAN;
    let before = std::fs::read(&path).unwrap();
    assert!(film.save(&path, Save::Replace).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), before);
}

#[test]
fn film_gamma_balance_roundtrips_under_its_own_key() {
    let mut film = project();
    let gamma_balance = Balance {
        warmth: -0.375,
        tint: 0.625,
    };
    let Some(antitone::processing::FilmInterpretation::Negative {
        gamma_balance: stored,
        ..
    }) = film.input.film_interpretation_mut()
    else {
        panic!("expected a negative interpretation");
    };
    *stored = gamma_balance;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.antitone");
    film.save(&path, Save::New).unwrap();
    assert_eq!(
        Project::load(&path).unwrap().input.gamma_balance(),
        gamma_balance
    );

    let mut wire: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let negative = wire["input"]["interpretation"].as_object_mut().unwrap();
    let saved = negative.remove("gamma_balance").unwrap();
    assert_eq!(saved, serde_json::json!({"warmth": -0.375, "tint": 0.625}));
    negative.insert("balance".into(), saved);
    std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
}

#[test]
fn project_validation_checks_controls_without_rejecting_low_gamma_shoulder_combinations() {
    let mut p = project();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("controls.antitone");
    if let InputSettings::Film {
        interpretation:
            antitone::processing::FilmInterpretation::Negative {
                response,
                gamma,
                gamma_balance: balance,
                ..
            },
        ..
    } = &mut p.input
    {
        *response = Response {
            toe: 4.1,
            shoulder: 0.,
        };
        *gamma = DEFAULT_GAMMA;
        *balance = Balance::default();
    }
    assert!(p.save(&path, Save::Replace).is_err());
    if let InputSettings::Film {
        interpretation:
            antitone::processing::FilmInterpretation::Negative {
                response,
                gamma,
                gamma_balance: balance,
                ..
            },
        ..
    } = &mut p.input
    {
        *response = Response {
            toe: 2.5,
            shoulder: 0.02,
        };
        *gamma = 0.1;
        *balance = Balance {
            warmth: -1.,
            tint: 1.,
        };
    }
    p.save(&path, Save::New).unwrap();
    if let InputSettings::Film {
        interpretation:
            antitone::processing::FilmInterpretation::Negative {
                gamma,
                gamma_balance: balance,
                ..
            },
        ..
    } = &mut p.input
    {
        *gamma = 0.65;
        *balance = Balance::default();
    }
    p.save(&path, Save::Replace).unwrap();
}
