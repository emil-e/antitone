use antitone::{
    color::Balance,
    processing::{Calibration, Characteristic, FilmInterpretation, InputSettings, Material},
    project::{Project, Save},
};
use glam::DVec3;

fn project() -> Project {
    Project {
        input: InputSettings::negative(Calibration {
            dmin: DVec3::new(0.1685663501546697, 0.13359162596075455, 0.11715123642832656),
        }),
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
    assert_eq!(wire["input"]["scan"]["orientation"]["turns"], "one");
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
    for field in ["baseline", "scan"] {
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

#[test]
fn film_characteristic_roundtrips_and_rejects_missing_or_unknown_shape() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("film.antitone.json");
    let mut film = project();
    assert_eq!(
        film.input.negative_input().unwrap().characteristic,
        Characteristic::colour()
    );
    for shape in [
        Characteristic::colour(),
        Characteristic {
            gamma: 0.61,
            toe: 2.543210987654321,
            shoulder: 0.003210987654321,
        },
    ] {
        let FilmInterpretation::Negative { characteristic, .. } =
            film.input.film_interpretation_mut().unwrap();
        *characteristic = shape;
        film.save(&path, Save::Replace).unwrap();
        assert_eq!(Project::load(&path).unwrap(), film);
        let mut missing = serde_json::to_value(&film).unwrap();
        missing["input"]["interpretation"]
            .as_object_mut()
            .unwrap()
            .remove("characteristic");
        assert!(serde_json::from_value::<Project>(missing).is_err());
        let mut unknown = serde_json::to_value(&film).unwrap();
        unknown["input"]["interpretation"]["characteristic"]["unexpected"] = true.into();
        assert!(serde_json::from_value::<Project>(unknown).is_err());
    }
}

#[test]
fn capture_setup_and_material_roundtrip_without_cross_variant_fields() {
    use antitone::processing::CaptureSetup;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("negative.antitone");
    let mut film = project();
    let dmin = film.input.calibration();
    assert_eq!(
        film.input.capture_setup(),
        Some(CaptureSetup::CameraWhite { temperature: 6500 })
    );
    film.input.film_baseline_mut().unwrap().wb.tint = -0.3;
    film.input.film_baseline_mut().unwrap().exposure = 0.75;
    film.input.set_material(Material::BlackAndWhite {});
    assert_eq!(film.input.calibration(), dmin);
    assert_eq!(film.input.film_baseline().wb, Balance::default());
    assert_eq!(film.input.film_baseline().exposure, 0.75);
    for light in [
        CaptureSetup::CameraWhite { temperature: 9430 },
        CaptureSetup::CameraRgb {},
        CaptureSetup::ScannerWhite {},
        CaptureSetup::ScannerRgb {},
    ] {
        film.input.scan_mut().unwrap().capture_setup = light;
        film.save(&path, Save::Replace).unwrap();
        let mut restored = Project::load(&path).unwrap();
        assert_eq!(restored, film);
        assert_eq!(
            restored.input.negative_input().unwrap().capture_setup(),
            None
        );
        restored.input.set_material(Material::default());
        assert_eq!(restored.input.capture_setup(), Some(light));
        assert_eq!(restored.input.film_baseline().wb.tint, -0.3);
    }
    let wire = serde_json::to_value(&film).unwrap();
    assert_eq!(
        wire["input"]["interpretation"]["material"],
        serde_json::json!({"kind": "black_and_white"})
    );
    assert_eq!(
        wire["input"]["scan"]["capture_setup"],
        serde_json::json!({"kind": "scanner_rgb"})
    );
    let mut stale = wire.clone();
    stale["input"]["interpretation"]["material"]["gamma_balance"] =
        serde_json::json!({"warmth":0., "tint":0.});
    assert!(serde_json::from_value::<Project>(stale).is_err());
    let mut stale = wire;
    stale["input"]["scan"]["capture_setup"]["temperature"] = 6500.into();
    assert!(serde_json::from_value::<Project>(stale).is_err());

    film.input.scan_mut().unwrap().capture_setup = CaptureSetup::CameraWhite { temperature: 11001 };
    assert!(film.save(&path, Save::Replace).is_err());
    assert_eq!(
        Project::load(&path).unwrap().input.capture_setup(),
        Some(CaptureSetup::ScannerRgb {})
    );
}

#[test]
fn inactive_noise_reduction_retains_its_scale_until_an_amount_is_nonzero() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("noise-reduction.antitone");
    let mut film = project();
    let InputSettings::Film {
        noise_reduction, ..
    } = &mut film.input
    else {
        unreachable!("film fixture");
    };
    noise_reduction.scale = 8.;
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
    wire["input"]["noise_reduction"]["scale"] = serde_json::Value::Null;
    std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());

    let InputSettings::Film {
        noise_reduction, ..
    } = &mut film.input
    else {
        unreachable!("film fixture");
    };
    noise_reduction.scale = f64::NAN;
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
        material: Material::Colour {
            gamma_balance: stored,
        },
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
    let negative = wire["input"]["interpretation"]["material"]
        .as_object_mut()
        .unwrap();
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
    let set = |p: &mut Project, shape, balance| {
        let FilmInterpretation::Negative {
            characteristic,
            material,
            ..
        } = p.input.film_interpretation_mut().unwrap();
        *characteristic = shape;
        *material = Material::Colour {
            gamma_balance: balance,
        };
    };
    set(
        &mut p,
        Characteristic {
            toe: 4.1,
            ..Default::default()
        },
        Balance::default(),
    );
    assert!(p.save(&path, Save::Replace).is_err());
    let shape = Characteristic {
        gamma: 0.1,
        toe: 2.5,
        shoulder: 0.02,
    };
    set(
        &mut p,
        shape,
        Balance {
            warmth: -1.,
            tint: 1.,
        },
    );
    p.save(&path, Save::New).unwrap();
    set(
        &mut p,
        Characteristic {
            gamma: 0.65,
            ..shape
        },
        Balance::default(),
    );
    p.save(&path, Save::Replace).unwrap();
}
