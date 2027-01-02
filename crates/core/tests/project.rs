#![cfg(feature = "project")]

#[path = "project/camera.rs"]
mod camera;
#[path = "../../../tests/support/recipe.rs"]
mod recipe_fixture;
use recipe_fixture::RecipeFixture;
#[path = "project/film.rs"]
mod film;

use antitone::grade::GradeSettings;
use antitone::{
    color::Balance,
    processing::{Calibration, Characteristic, DEFAULT_GAMMA, InputSettings, Material},
    project::*,
};
use glam::DVec3;

fn fixture(directory: &std::path::Path) -> (Project, PhotoId, PhotoId) {
    let mut project = Project {
        input: InputSettings::negative(Calibration {
            dmin: DVec3::new(
                0.16512039312008006,
                0.13295850981449217,
                0.11888115148085542,
            ),
        }),
        ..Default::default()
    };
    let photo = |name: &str| {
        let path = directory.join(name);
        std::fs::write(&path, b"test photo bytes").unwrap();
        Photo {
            orientation: Some(Default::default()),
            ..Photo::from_capture(name.into())
        }
    };
    let dmin_photo_id = project.add_photo(photo("dmin.ARW")).unwrap();
    let photo_id = project.add_photo(photo("photo.ARW")).unwrap();
    if let InputSettings::Film {
        interpretation:
            antitone::processing::FilmInterpretation::Negative {
                material:
                    Material::Colour {
                        gamma_balance: balance,
                    },
                ..
            },
        ..
    } = &mut project.input
    {
        *balance = Balance {
            warmth: 0.12345678901234567,
            tint: -0.23456789012345678,
        };
    }
    let layers = project
        .photo_mut(dmin_photo_id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| {
            layer.grade = GradeSettings {
                exposure: 0.5,
                wb: Balance {
                    warmth: 0.1,
                    tint: -0.05,
                },
                ..GradeSettings::default()
            }
        })
        .unwrap();
    (project, dmin_photo_id, photo_id)
}

#[test]
fn incomplete_calibration_still_validates_its_curve_controls() {
    let directory = tempfile::tempdir().unwrap();
    let (mut project, _, _) = fixture(directory.path());
    let path = directory.path().join("incomplete.antitone");
    for (gamma, supported) in [(DEFAULT_GAMMA, true), (0., false)] {
        if let InputSettings::Film {
            interpretation:
                antitone::processing::FilmInterpretation::Negative {
                    dmin,
                    characteristic: Characteristic { gamma: value, .. },
                    ..
                },
            ..
        } = &mut project.input
        {
            *dmin = None;
            *value = gamma;
        }
        assert_eq!(project.save(&path, Save::Replace).is_ok(), supported);
    }
}

#[test]
fn source_does_not_save_decoder_facts() {
    let directory = tempfile::tempdir().unwrap();
    let (project, _, _) = fixture(directory.path());
    let current = serde_json::to_value(&project).unwrap();
    let source = &current["photos"][0]["source"];

    assert!(source.get("active_area").is_none());
    assert!(source.get("layout").is_none());
    assert!(source.get("development").is_none());
    assert!(current.get("development_metadata").is_none());
    assert_eq!(
        serde_json::from_value::<Project>(current.clone()).unwrap(),
        project
    );

    for field in [
        "white_balance",
        "camera_to_ap1",
        "layout",
        "dimensions",
        "development",
        "decode",
    ] {
        let mut obsolete = current.clone();
        obsolete["photos"][0]["source"][field] = serde_json::json!({});
        assert!(
            serde_json::from_value::<Project>(obsolete).is_err(),
            "{field}"
        );
    }
}

#[test]
fn analysis_support_is_not_part_of_the_project_format() {
    let directory = tempfile::tempdir().unwrap();
    let (project, _, _) = fixture(directory.path());
    let path = directory.path().join("roll.antitone");
    project.save(&path, Save::New).unwrap();
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for field in ["analysis_area", "analysis_regions"] {
        assert!(json.get(field).is_none());
        let mut obsolete = json.clone();
        obsolete[field] = serde_json::json!([]);
        std::fs::write(&path, serde_json::to_vec(&obsolete).unwrap()).unwrap();
        assert!(Project::load(&path).is_err(), "{field}");
    }
}

#[test]
fn reorder_requires_a_complete_permutation_without_mutating_photos_on_failure() {
    let directory = tempfile::tempdir().unwrap();
    let (mut project, first, second) = fixture(directory.path());
    let original = project.clone();
    for invalid in [vec![first], vec![first, first], vec![first, PhotoId(999)]] {
        assert!(project.reorder_photos(&invalid).is_err());
        assert_eq!(project, original);
    }
    project.reorder_photos(&[second, first]).unwrap();
    assert!(project.photo_ids().eq([second, first]));
    assert_eq!(
        project.photo(first).unwrap(),
        original.photo(first).unwrap()
    );
    assert_eq!(
        project.photo(second).unwrap(),
        original.photo(second).unwrap()
    );
}

#[test]
fn input_stage_roundtrips() {
    let directory = tempfile::tempdir().unwrap();
    let (mut project, _id, _other) = fixture(directory.path());
    // The active stage persists and round-trips exactly.
    assert!(project.input.is_negative());
    let roundtrip: Project =
        serde_json::from_value(serde_json::to_value(&project).unwrap()).unwrap();
    assert_eq!(roundtrip.input, project.input);
    project.input = InputSettings::Digital {};
    let roundtrip: Project =
        serde_json::from_value(serde_json::to_value(&project).unwrap()).unwrap();
    assert_eq!(roundtrip.input, InputSettings::Digital {});
}

#[test]
fn layer_and_project_grades_roundtrip_independently() {
    let directory = tempfile::tempdir().unwrap();
    let (mut project, id, _) = fixture(directory.path());
    let before = project
        .photo(id)
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
        .records()[0]
        .adjustment
        .grade;
    let photo = GradeSettings {
        dynamic_range: antitone::grade::DynamicRange {
            shadows: 1.,
            highlights: -0.40625,
        },
        contrast: antitone::grade::ContrastSettings {
            amount: 1.923456789012345,
            pivot: 0.23456789012345,
            toe: -0.1575,
            shoulder: 1.,
            preserve_colour: 0.3456789012345,
        },
        saturation: antitone::grade::SaturationSettings {
            amount: 1.23456789012345,
            vibrance: 0.456789012345,
        },
        ..before
    };
    let layers = project
        .photo_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade = photo)
        .unwrap();
    let path = directory.path().join("grade.antitone.json");
    project.save(&path, Save::New).unwrap();
    assert_eq!(
        Project::load(&path)
            .unwrap()
            .photo(id)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment
            .grade,
        photo
    );
    let json = serde_json::to_value(&project).unwrap();
    assert!(json.get("grade").is_none());
    let saved = &json["photos"][0]["adjustment_layers"][0]["adjustment"]["grade"];
    assert_eq!(saved, &serde_json::to_value(photo).unwrap());
    assert!(saved.get("tone").is_none());
    assert_eq!(saved["contrast"]["amount"], photo.contrast.amount);
    assert_eq!(saved["dynamic_range"]["shadows"], 1.);
    assert_eq!(saved["dynamic_range"]["highlights"], -0.40625);

    project.grade.contrast.pivot = 0.3;
    let pivot_only = serde_json::to_value(&project).unwrap();
    assert_eq!(pivot_only["grade"]["contrast"]["pivot"], 0.3);
    assert!(pivot_only["grade"].get("dynamic_range").is_none());
    assert!(pivot_only["grade"]["contrast"].get("toe").is_none());
    assert!(pivot_only["grade"]["contrast"].get("shoulder").is_none());
    assert_eq!(
        serde_json::from_value::<Project>(pivot_only).unwrap().grade,
        project.grade
    );
    project.grade.dynamic_range = antitone::grade::DynamicRange {
        shadows: -0.21875,
        highlights: 0.5625,
    };
    project.grade.contrast.toe = 0.375;
    project.grade.contrast.shoulder = -1.;
    project.grade.saturation.vibrance = -0.75;
    project.grade.exposure = 0.125;
    let graded = directory.path().join("project-grade.antitone");
    project.save(&graded, Save::New).unwrap();
    assert_eq!(Project::load(&graded).unwrap(), project);
    let mut malformed = serde_json::to_value(&project).unwrap();
    assert_eq!(malformed["grade"]["dynamic_range"]["shadows"], -0.21875);
    assert_eq!(malformed["grade"]["dynamic_range"]["highlights"], 0.5625);
    malformed["grade"]["dynamic_range"]["highlights"] = 1_f64.next_up().into();
    std::fs::write(&graded, serde_json::to_vec(&malformed).unwrap()).unwrap();
    assert!(Project::load(&graded).is_err());
    let mut malformed = serde_json::to_value(&project).unwrap();
    malformed["grade"]["contrast"]["amount"] = 2.1.into();
    std::fs::write(&graded, serde_json::to_vec(&malformed).unwrap()).unwrap();
    assert!(Project::load(&graded).is_err());
    let mut unknown = serde_json::to_value(&project).unwrap();
    unknown["grade"]["contrast"]["shadows"] = 1.into();
    assert!(serde_json::from_value::<Project>(unknown).is_err());
    let layers = project
        .photo_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    assert!(
        layers
            .edit(layers.records()[0].id, |layer| {
                layer.grade.contrast.amount = 2_f64.next_up();
            })
            .is_err()
    );
}

mod grain {
    use antitone::{
        grain::{GrainPreset, GrainSettings},
        project::{Project, Save},
    };

    #[test]
    fn projects_without_film_settings_keep_the_clean_plate_and_custom_disabled_values_survive_save_as()
     {
        let legacy = serde_json::to_value(Project::default()).unwrap();
        assert!(legacy["rendering"].get("grain").is_none());
        let restored: Project = serde_json::from_value(legacy).unwrap();
        assert_eq!(restored.rendering.grain, GrainSettings::default());
        let directory = tempfile::tempdir().unwrap();
        for enabled in [false, true] {
            let mut project = Project::default();
            project.rendering.grain = GrainSettings {
                enabled,
                amount: 0.083,
                size: 0.083,
                image_sigma: 0.027,
                colour: 0.73,
            };
            // Digital-only visibility must not become a saved/processing-stage restriction.
            assert!(project.input.is_negative());
            serde_json::to_value(&project).unwrap();
            let original = directory
                .path()
                .join(format!("original-{enabled}.antitone"));
            project.save(&original, Save::New).unwrap();
            let restored = Project::load(&original).unwrap();
            assert_eq!(restored, project);
            let copied = directory.path().join(format!("copy-{enabled}.antitone"));
            restored.save(&copied, Save::New).unwrap();
            std::fs::remove_file(original).unwrap();
            assert_eq!(Project::load(&copied).unwrap(), project);
        }
    }

    #[test]
    fn inactive_grain_retains_out_of_range_sizes_until_enabled() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("grain.antitone");
        let project = Project::default();
        for (key, value) in [
            ("image_sigma", serde_json::json!(0.)),
            ("size", serde_json::json!(0.)),
        ] {
            let mut wire = serde_json::to_value(&project).unwrap();
            wire["rendering"]["grain"] = serde_json::to_value(GrainSettings::default()).unwrap();
            wire["rendering"]["grain"][key] = value.clone();
            std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();

            let restored = Project::load(&path).unwrap();
            restored.save(&path, Save::Replace).unwrap();
            let saved: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved["rendering"]["grain"][key], value);
            assert_eq!(Project::load(&path).unwrap(), restored);

            wire["rendering"]["grain"]["enabled"] = true.into();
            std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
            assert!(Project::load(&path).is_err(), "{key}");
        }
    }

    #[test]
    fn grain_amount_and_colour_roundtrip_beyond_their_rendering_ranges() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("grain.antitone");
        for enabled in [false, true] {
            for (amount, colour) in [(-0.1, 1.25), (0.25, -0.5)] {
                let mut project = Project::default();
                project.rendering.grain = GrainSettings {
                    enabled,
                    amount,
                    colour,
                    ..Default::default()
                };
                project.save(&path, Save::Replace).unwrap();
                assert_eq!(Project::load(&path).unwrap(), project);
            }
        }
    }

    #[test]
    fn malformed_grain_fields_reject_even_when_disabled() {
        let mut project = Project::default();
        project.rendering.grain = GrainPreset::ThirtyFiveMm.settings();
        let value = serde_json::to_value(&project).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("invalid-grain.antitone");
        for (key, bad_value) in [
            ("extra", serde_json::json!(1)),
            ("amount", serde_json::json!("strong")),
        ] {
            let mut bad = value.clone();
            bad["rendering"]["grain"]["enabled"] = false.into();
            bad["rendering"]["grain"][key] = bad_value;
            std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(Project::load(&path).is_err(), "{key}");
        }
        for missing in ["amount", "size", "image_sigma", "colour", "enabled"] {
            let mut bad = value.clone();
            bad["rendering"]["grain"]
                .as_object_mut()
                .unwrap()
                .remove(missing);
            assert!(
                serde_json::from_value::<Project>(bad).is_err(),
                "missing {missing}"
            );
        }
        project.rendering.grain.enabled = false;
        project.rendering.grain.image_sigma = f64::NAN;
        assert!(project.save(&path, Save::Replace).is_err());
    }
}

mod halation {
    use antitone::{
        halation::HalationSettings,
        project::{Project, Save},
    };

    #[test]
    fn absent_settings_keep_old_output_and_custom_disabled_values_survive_save_open() {
        let legacy = serde_json::to_value(Project::default()).unwrap();
        assert!(legacy["rendering"].get("halation").is_none());
        let restored: Project = serde_json::from_value(legacy).unwrap();
        assert!(!restored.rendering.halation.enabled);
        assert!(
            restored
                .rendering
                .halation
                .parameters([4000, 6000])
                .unwrap()
                .is_none()
        );
        let directory = tempfile::tempdir().unwrap();
        for (enabled, size) in [false, true]
            .into_iter()
            .flat_map(|enabled| [0.103, 0.4, 0.5].map(|size| (enabled, size)))
        {
            let mut project = Project::default();
            project.rendering.halation = HalationSettings {
                enabled,
                size,
                strength: 0.37,
            };
            assert!(project.input.is_negative());
            assert!(!project.rendering.grain.enabled);
            serde_json::to_value(&project).unwrap();
            let path = directory
                .path()
                .join(format!("halo-{enabled}-{size}.antitone"));
            project.save(&path, Save::New).unwrap();
            assert_eq!(Project::load(&path).unwrap(), project);
        }
    }

    #[test]
    fn inactive_halation_retains_out_of_range_sizes_until_active() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("halation.antitone");
        for (enabled, strength) in [(false, 1.1), (true, -0.1), (true, 0.)] {
            let mut project = Project::default();
            let settings = HalationSettings {
                enabled,
                size: 0.,
                strength,
            };
            project.rendering.halation = settings;
            project.save(&path, Save::Replace).unwrap();
            assert_eq!(Project::load(&path).unwrap().rendering.halation, settings);

            let mut wire = serde_json::to_value(&project).unwrap();
            wire["rendering"]["halation"]["enabled"] = true.into();
            wire["rendering"]["halation"]["strength"] = 0.25.into();
            std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
            assert!(Project::load(&path).is_err(), "{settings:?}");
        }
    }

    #[test]
    fn malformed_halation_fields_reject_even_when_disabled() {
        let mut project = Project::default();
        project.rendering.halation = HalationSettings {
            enabled: true,
            ..Default::default()
        };
        let value = serde_json::to_value(&project).unwrap();
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("invalid-halo.antitone");
        for (key, invalid) in [
            ("extra", serde_json::json!(1)),
            ("strength", serde_json::json!("strong")),
        ] {
            let mut bad = value.clone();
            bad["rendering"]["halation"]["enabled"] = false.into();
            bad["rendering"]["halation"][key] = invalid;
            std::fs::write(&path, serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(Project::load(&path).is_err(), "{key}");
        }
        for key in ["enabled", "size", "strength"] {
            let mut bad = value.clone();
            bad["rendering"]["halation"]
                .as_object_mut()
                .unwrap()
                .remove(key);
            assert!(
                serde_json::from_value::<Project>(bad).is_err(),
                "missing {key}"
            );
        }
        project.rendering.halation.enabled = false;
        project.rendering.halation.size = f64::NAN;
        assert!(project.save(&path, Save::Replace).is_err());
    }
}

#[test]
fn shared_orientation_roundtrips_independent_edits_in_scan_then_photo_order() {
    use antitone::geometry::{Orientation, QuarterTurns};
    let dir = tempfile::tempdir().unwrap();
    let (mut project, one, two) = fixture(dir.path());
    let path = dir.path().join("geometry.antitone.json");
    project.photo_mut(two).unwrap().orientation = None;
    project.save(&path, Save::New).unwrap();
    let wire: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(wire["input"]["scan"].get("orientation").is_none());
    assert!(wire.get("orientation").is_none());
    let rows = wire["photos"].as_array().unwrap();
    assert_eq!(
        rows[0]["orientation"],
        serde_json::json!(Orientation::default())
    );
    assert!(rows[1].get("orientation").is_none());
    assert!(rows.iter().all(|row| row.get("crop").is_none()));
    assert_eq!(Project::load(&path).unwrap(), project);
    let calibration = project.calibration().unwrap().unwrap();
    let numerical = (
        project.input.film_baseline(),
        calibration.dmin.to_array(),
        project
            .photo(one)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()[0]
            .adjustment
            .grade,
    );
    *project.input.scan_orientation_mut().unwrap() = Orientation {
        turns: QuarterTurns::One,
        flip_horizontal: true,
        flip_vertical: false,
    };
    let photo = Orientation {
        turns: QuarterTurns::Three,
        ..Default::default()
    };
    project.photo_mut(one).unwrap().orientation = Some(photo);
    project.photos.reverse();
    project.save(&path, Save::Replace).unwrap();
    let restored = Project::load(&path).unwrap();
    assert_eq!(restored, project);
    assert_eq!(restored.photo(one).unwrap().orientation, Some(photo));
    assert_eq!(restored.photo(two).unwrap().orientation, None);
    assert_eq!(
        (
            restored.input.film_baseline(),
            restored.calibration().unwrap().unwrap().dmin.to_array(),
            restored
                .photo(one)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade
        ),
        numerical
    );
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        value["input"]["scan"]["orientation"],
        serde_json::json!({"turns":"one","flip_horizontal":true,"flip_vertical":false})
    );
    let photo = value["photos"]
        .as_array()
        .unwrap()
        .iter()
        .find(|photo| photo["id"] == one.0)
        .unwrap();
    assert_eq!(
        photo["orientation"],
        serde_json::json!({"turns":"three","flip_horizontal":false,"flip_vertical":false})
    );

    let [x, y, _, height] = [12, 12, 864, 576];
    let composition = restored
        .fixture_recipe(one, [12, 12, 864, 576].into())
        .unwrap()
        .composition;
    // Roll transposes, then Photo turns counterclockwise: a vertical reflection.
    // Reversing the operations would reflect horizontally instead.
    assert_eq!(
        composition.source_pixel([0, 0]).unwrap(),
        [x, y + height - 1]
    );
}

#[test]
fn both_orientation_records_reject_old_and_invalid_shapes() {
    let dir = tempfile::tempdir().unwrap();
    let (project, _, _) = fixture(dir.path());
    let original = serde_json::to_value(&project).unwrap();
    let path = dir.path().join("invalid-orientation.antitone");
    for bad in [
        serde_json::json!({"turns":"one","horizontal":true,"vertical":false}),
        serde_json::json!({"turns":"one","flips":{"horizontal":false,"vertical":true}}),
        serde_json::json!({"turns":"four","flip_horizontal":false,"flip_vertical":false}),
        serde_json::json!({"turns":90,"flip_horizontal":false,"flip_vertical":false}),
        serde_json::json!({"turns":"one","flip_horizontal":false,"flip_vertical":false,"extra":0}),
        serde_json::json!({"flip_horizontal":true,"flip_vertical":false}),
    ] {
        for photo in [false, true] {
            let mut value = original.clone();
            if photo {
                value["photos"][0]["orientation"] = bad.clone();
            } else {
                value["input"]["scan"]["orientation"] = bad.clone();
            }
            std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
            assert!(Project::load(&path).is_err(), "photo={photo}, {bad}");
        }
    }
}

#[test]
fn crops_roundtrip_by_photo_id_and_reject_outside_fractional_or_empty_coverage() {
    use antitone::{crop::Crop, geometry::SourceRegion};
    let dir = tempfile::tempdir().unwrap();
    let (mut project, one, two) = fixture(dir.path());
    let crop = Crop::from_region(SourceRegion {
        x: 123,
        y: 77,
        width: 321,
        height: 213,
    });
    let photo = project.photo(one).unwrap().clone();
    project.photo_mut(one).unwrap().crop = Some(crop);
    project.photos.reverse();
    let path = dir.path().join("crop.json");
    project.save(&path, Save::New).unwrap();
    let restored = Project::load(&path).unwrap();
    assert_eq!(restored, project);
    assert_eq!(restored.photo(one).unwrap().crop, Some(crop));
    assert!(restored.photo(two).unwrap().crop.is_none());
    let mut without_crop = restored.photo(one).unwrap().clone();
    without_crop.crop = None;
    assert_eq!(without_crop, photo);
    for invalid in [
        Crop {
            center: [0., 0.],
            ..crop
        },
        Crop {
            size: [0, 10],
            ..crop
        },
        Crop {
            center: [f64::INFINITY, 77.],
            ..crop
        },
        Crop {
            center: [123.25, 77.],
            size: [10, 10],
            angle: 0.,
        },
    ] {
        project.photo_mut(one).unwrap().crop = Some(invalid);
        assert!(project.save(&path, Save::Replace).is_err());
    }
    assert_eq!(Project::load(&path).unwrap(), restored);
    let crop_index = restored.photo_ids().position(|id| id == one).unwrap();
    let mut value = serde_json::to_value(&restored).unwrap();
    let saved_crop = value["photos"][crop_index]["crop"].as_object_mut().unwrap();
    assert!(!saved_crop.contains_key("angle"));
    saved_crop.insert("basis".into(), serde_json::json!(1.));
    assert!(serde_json::from_value::<Project>(value).is_err());
    let active: SourceRegion = [12, 12, 864, 576].into();
    let rotated = Crop::from_region(active)
        .straightened(active, 0.231)
        .unwrap();
    let mut rotated_project = restored.clone();
    rotated_project.photo_mut(one).unwrap().crop = Some(rotated);
    rotated_project
        .save(&dir.path().join("rotated.json"), Save::New)
        .unwrap();
    let loaded_rotated = Project::load(&dir.path().join("rotated.json")).unwrap();
    assert_eq!(loaded_rotated.photo(one).unwrap().crop, Some(rotated));
    for invalid in [
        Crop {
            angle: f64::NAN,
            ..rotated
        },
        Crop {
            angle: 4.,
            ..rotated
        },
        Crop {
            size: [0, 0],
            ..rotated
        },
    ] {
        rotated_project.photo_mut(one).unwrap().crop = Some(invalid);
        assert!(
            rotated_project
                .save(&dir.path().join("rotated.json"), Save::Replace)
                .is_err()
        );
    }
    let replacement = restored.clone();
    let before = replacement.photo(one).unwrap().clone();
    assert!(
        replacement
            .fixture_recipe(one, [0, 0, 64, 64].into())
            .is_err()
    );
    replacement.save(&path, Save::Replace).unwrap();
    assert_eq!(restored.photo(one).unwrap(), &before);
}

#[test]
fn rec2020_peak_presets_roundtrip_as_project_rendering_intent() {
    use antitone::color::OutputTarget;

    let directory = tempfile::tempdir().unwrap();
    let mut project = Project::default();
    assert_eq!(project.rendering.display_target, OutputTarget::DisplayP3);
    for target in OutputTarget::HDR {
        project.rendering.display_target = target;
        let path = directory
            .path()
            .join(format!("{}.antitone", target.peak_nits()));
        project.save(&path, Save::New).unwrap();
        assert_eq!(Project::load(&path).unwrap(), project);
    }
}

#[test]
fn atomic_roundtrip_preserves_calibration_and_output_after_removal_and_missing_sources() {
    let dir = tempfile::tempdir().unwrap();
    let (mut project, dmin_photo_id, photo_id) = fixture(dir.path());
    let calibration = project.calibration().unwrap().unwrap();
    let before = antitone::grade::GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(
            project
                .photo(photo_id)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade,
        ),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            &project.input,
            project.input.film_baseline(),
            layers,
            glam::DMat3::IDENTITY,
        )
    })
    .unwrap()
    .apply(DVec3::new(0.08, 0.04, 0.015), [0, 0])
    .unwrap();
    project.remove_from_filmstrip(dmin_photo_id).unwrap();
    assert!(project.photo(dmin_photo_id).is_err());
    project.photos.reverse();
    let path = dir.path().join("roll.antitone.json");
    project.save(&path, Save::New).unwrap();
    std::fs::remove_file(dir.path().join("dmin.ARW")).unwrap();
    std::fs::remove_file(dir.path().join("photo.ARW")).unwrap();
    let restored = Project::load(&path).unwrap();
    assert_eq!(restored, project);
    assert_eq!(restored.calibration().unwrap().unwrap(), calibration);
    let after = antitone::grade::GradingSnapshot::new(vec![
        antitone::adjustment_layers::AdjustmentLayer::global(
            restored
                .photo(photo_id)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade,
        ),
    ])
    .and_then(|layers| {
        antitone::adjustment_layers::AdjustmentLayerPipeline::new(
            &restored.input,
            restored.input.film_baseline(),
            layers,
            glam::DMat3::IDENTITY,
        )
    })
    .unwrap()
    .apply(DVec3::new(0.08, 0.04, 0.015), [0, 0])
    .unwrap();
    assert_eq!(after, before);
    assert_eq!(restored.photo_ids().collect::<Vec<_>>(), vec![photo_id]);
    assert!(serde_json::to_value(&restored).is_ok());
}

#[test]
fn dmin_is_rgb_only_and_survives_removal_of_all_source_records() {
    let dir = tempfile::tempdir().unwrap();
    let (mut project, _, _) = fixture(dir.path());
    let calibration = project.calibration().unwrap().unwrap();
    let dmin = calibration.dmin.to_array();
    let mut value = serde_json::to_value(&project).unwrap();
    assert_eq!(value["schema"], 58);
    assert!(value["photos"][0].get("fingerprint").is_none());
    assert_eq!(
        value["input"]["interpretation"]["dmin"],
        serde_json::json!(dmin)
    );
    assert!(value["input"]["interpretation"].get("dmax").is_none());

    value["input"]["interpretation"]["dmin"] =
        serde_json::json!({"value": dmin, "source": 1, "region": [0, 0, 32, 32]});
    assert!(serde_json::from_value::<Project>(value).is_err());

    project.photos.clear();
    let path = dir.path().join("without-sources.antitone.json");
    project.save(&path, Save::New).unwrap();
    let reopened = Project::load(&path).unwrap();
    assert_eq!(reopened, project);
    assert_eq!(reopened.calibration().unwrap(), Some(calibration));
}

#[test]
fn project_persists_display_target_without_codec_settings() {
    let dir = tempfile::tempdir().unwrap();
    let (mut project, _, _) = fixture(dir.path());
    project.rendering.display_target = antitone::color::OutputTarget::Srgb;

    let value = serde_json::to_value(&project).unwrap();
    let rendering = value["rendering"].as_object().unwrap();
    assert_eq!(rendering["display_target"], "srgb");
    assert!(!rendering.contains_key("tiff"));
    assert!(!rendering.contains_key("exr"));
    let restored: Project = serde_json::from_value(value).unwrap();
    assert_eq!(restored, project);
}

#[test]
fn unsupported_display_targets_and_old_schemas_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (project, _, _) = fixture(dir.path());
    assert_eq!(
        project.rendering.display_target,
        antitone::color::OutputTarget::DisplayP3
    );
    let mut value = serde_json::to_value(&project).unwrap();
    assert_eq!(value["rendering"]["display_target"], "display_p3");
    value["rendering"]["display_target"] = "pro_photo".into();
    assert!(serde_json::from_value::<Project>(value).is_err());
    let path = dir.path().join("legacy.antitone.json");
    for schema in 1..antitone::project::SCHEMA_VERSION {
        let mut legacy = serde_json::to_value(&project).unwrap();
        legacy["schema"] = schema.into();
        assert!(serde_json::from_value::<Project>(legacy.clone()).is_err());
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        assert!(Project::load(&path).is_err());
    }
}

#[test]
fn project_round_trips_photo_order_without_capture_time() {
    let dir = tempfile::tempdir().unwrap();
    let (mut project, first, second) = fixture(dir.path());
    project.reorder_photos(&[second, first]).unwrap();

    let path = dir.path().join("reordered.antitone");
    project.save(&path, Save::New).unwrap();
    let mut stored: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(stored.get("order").is_none());
    assert_eq!(stored["photos"][0]["id"], second.0);
    assert_eq!(stored["photos"][1]["id"], first.0);
    assert_eq!(Project::load(&path).unwrap(), project);

    assert!(stored["photos"][1].get("capture_time").is_none());
    stored["photos"][1]["capture_time"] = 20250228144433u64.into();
    std::fs::write(&path, serde_json::to_vec(&stored).unwrap()).unwrap();
    assert!(
        Project::load(&path)
            .unwrap_err()
            .to_string()
            .contains("unknown field `capture_time`")
    );
}

#[test]
fn changed_photo_bytes_do_not_change_saved_state_or_invalidate_calibration() {
    let dir = tempfile::tempdir().unwrap();
    let (project, _, _) = fixture(dir.path());
    let calibration = project.calibration().unwrap();
    let path = dir.path().join("roll.antitone.json");
    project.save(&path, Save::New).unwrap();
    std::fs::write(dir.path().join("dmin.ARW"), b"changed file data").unwrap();
    let restored = Project::load(&path).unwrap();
    assert_eq!(restored, project);
    assert_eq!(restored.calibration().unwrap(), calibration);
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("fingerprint")
    );
}

#[test]
fn source_locator_changes_preserve_calibration() {
    let dir = tempfile::tempdir().unwrap();
    let (mut project, dmin_photo_id, _) = fixture(dir.path());
    let calibration = project.calibration().unwrap();
    let moved = dir.path().join("renamed.ARW");
    std::fs::rename(dir.path().join("dmin.ARW"), &moved).unwrap();
    project.photo_mut(dmin_photo_id).unwrap().source = Source::capture(moved.clone());
    assert_eq!(
        project.photo(dmin_photo_id).unwrap().source,
        Source::capture(moved)
    );
    assert_eq!(project.calibration().unwrap(), calibration);
}

#[test]
fn the_schema_is_the_only_project_version() {
    let dir = tempfile::tempdir().unwrap();
    let (project, _, _) = fixture(dir.path());
    let path = dir.path().join("roll.antitone");
    project.save(&path, Save::New).unwrap();
    let mut encoded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(encoded["schema"], antitone::project::SCHEMA_VERSION);
    assert!(encoded.get("processing_model").is_none());
    assert_eq!(Project::load(&path).unwrap(), project);

    encoded["processing_model"] = 8.into();
    std::fs::write(&path, serde_json::to_vec(&encoded).unwrap()).unwrap();
    let error = Project::load(&path).unwrap_err().to_string();
    assert!(
        error.contains("unknown field `processing_model`"),
        "{error}"
    );
}

#[test]
fn failed_save_and_unknown_schema_never_damage_the_previous_document() {
    let dir = tempfile::tempdir().unwrap();
    let (mut project, _, _) = fixture(dir.path());
    let path = dir.path().join("roll.antitone.json");
    project.save(&path, Save::New).unwrap();
    let original = std::fs::read(&path).unwrap();
    project.input.film_baseline_mut().unwrap().exposure = 1.;
    assert!(project.save(&path, Save::New).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    if let InputSettings::Film {
        interpretation: antitone::processing::FilmInterpretation::Negative { characteristic, .. },
        ..
    } = &mut project.input
    {
        characteristic.gamma = f64::NAN;
    }
    assert!(project.save(&path, Save::Replace).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), original);
    if let InputSettings::Film {
        interpretation: antitone::processing::FilmInterpretation::Negative { characteristic, .. },
        ..
    } = &mut project.input
    {
        characteristic.gamma = 0.75;
    }
    project.save(&path, Save::Replace).unwrap();
    assert_eq!(Project::load(&path).unwrap(), project);
    let mut unsupported = serde_json::to_value(&project).unwrap();
    unsupported["schema"] = (antitone::project::SCHEMA_VERSION + 1).into();
    assert!(serde_json::from_value::<Project>(unsupported.clone()).is_err());
    std::fs::write(&path, serde_json::to_vec(&unsupported).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
}

#[test]
fn extended_white_balance_roundtrips_only_for_the_film_baseline() {
    let dir = tempfile::tempdir().unwrap();
    let (mut project, photo, _) = fixture(dir.path());
    let extended = Balance {
        warmth: -1.25,
        tint: 1.5,
    };
    project.input.film_baseline_mut().unwrap().wb = extended;
    let saved = serde_json::to_value(&project).unwrap();
    assert_eq!(
        serde_json::from_value::<Project>(saved.clone()).unwrap(),
        project
    );

    let mut invalid = saved;
    invalid["input"]["baseline"]["wb"]["warmth"] = serde_json::json!("warm");
    let path = dir.path().join("invalid-wb.antitone");
    std::fs::write(&path, serde_json::to_vec(&invalid).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
    let layers = project
        .photo_mut(photo)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    assert!(
        layers
            .edit(layers.records()[0].id, |layer| layer.grade.wb = extended)
            .is_err()
    );
    let InputSettings::Film {
        interpretation:
            antitone::processing::FilmInterpretation::Negative {
                material:
                    Material::Colour {
                        gamma_balance: balance,
                    },
                ..
            },
        ..
    } = &mut project.input
    else {
        panic!("negative fixture")
    };
    *balance = extended;
    assert!(project.save(&path, Save::Replace).is_err());
}

#[test]
fn malformed_source_records_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (project, photo_id, _) = fixture(dir.path());
    let mut identity = serde_json::to_value(&project).unwrap();
    identity["photos"][0]["fingerprint"] =
        serde_json::json!({"bytes": 1, "blake3": "a".repeat(64)});
    assert!(serde_json::from_value::<Project>(identity).is_err());
    let mut numeric = project.clone();
    let layers = numeric
        .photo_mut(photo_id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    assert!(
        layers
            .edit(layers.records()[0].id, |layer| layer.grade.wb.warmth =
                f64::INFINITY)
            .is_err()
    );
}

#[test]
fn film_base_is_checked_when_used_without_blocking_open_or_save() {
    use antitone::processing::Calibration;

    let dir = tempfile::tempdir().unwrap();
    let (mut project, _, _) = fixture(dir.path());
    let path = dir.path().join("film-base.antitone");
    for light in [0., -0.125] {
        let dmin = DVec3::new(light, 0.125, 0.25);
        project.input = InputSettings::negative(Calibration { dmin });
        project.save(&path, Save::Replace).unwrap();
        let reopened = Project::load(&path).unwrap();
        assert_eq!(reopened.input.calibration(), Some(Calibration { dmin }));
        assert!(reopened.calibration().is_err());
    }
    for light in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        project.input = InputSettings::negative(Calibration {
            dmin: DVec3::new(light, 0.125, 0.25),
        });
        project.save(&path, Save::Replace).unwrap();
        let reopened = Project::load(&path).unwrap();
        assert!(reopened.calibration().unwrap().is_none());
        assert!(!reopened.input.ready());
    }
}

#[test]
fn schema_50_and_the_removed_dmax_field_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (project, _, _) = fixture(dir.path());
    let path = dir.path().join("old-negative.antitone");

    let mut value = serde_json::to_value(&project).unwrap();
    value["input"]["interpretation"]["dmax"] = serde_json::json!([0.01, 0.01, 0.01]);
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let error = Project::load(&path).unwrap_err().to_string();
    assert!(error.contains("unknown field `dmax`"), "{error}");

    value["input"]["interpretation"]
        .as_object_mut()
        .unwrap()
        .remove("dmax");
    value["schema"] = 50.into();
    std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
    let error = Project::load(&path).unwrap_err().to_string();
    assert!(error.contains("unsupported project schema"), "{error}");
}

fn mixed_photo(path: &str) -> Photo {
    let path = std::path::PathBuf::from(path);
    std::fs::write(&path, b"mixed source bytes").unwrap();
    Photo {
        orientation: Some(Default::default()),
        ..Photo::from_capture(path)
    }
}

#[test]
fn binding_supplied_development_does_not_change_or_require_project_sources() {
    let directory = tempfile::tempdir().unwrap();
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Default::default()
    };
    let first = project
        .add_photo(mixed_photo(
            directory.path().join("camera-a.ARW").to_str().unwrap(),
        ))
        .unwrap();
    let second = project
        .add_photo(mixed_photo(
            directory.path().join("camera-b.ARW").to_str().unwrap(),
        ))
        .unwrap();

    let recipe = project
        .fixture_recipe(second, [0, 0, 900, 600].into())
        .unwrap();
    assert_eq!(recipe.composition.area(), [0, 0, 900, 600].into());
    assert_eq!(
        recipe.neutral.input(),
        InputSettings::Digital {}.interpretation()
    );

    let baselines = project.photos.clone();
    project.input = InputSettings::default();
    serde_json::to_value(&project).unwrap();
    for id in [first, second] {
        let recipe = project.fixture_recipe(id, [0, 0, 900, 600].into()).unwrap();
        assert!(recipe.neutral.input().is_negative());
        assert_eq!(recipe.composition.area(), [0, 0, 900, 600].into());
    }
    assert_eq!(project.photos, baselines);
    let path = directory.path().join("unresolved.antitone");
    project.save(&path, Save::New).unwrap();
    let reopened = Project::load(&path).unwrap();
    assert_eq!(reopened, project);
    assert_eq!(reopened.photos, baselines);
}

#[test]
fn adding_photos_preserves_the_default_input() {
    let directory = tempfile::tempdir().unwrap();
    let mut project = Project::default();
    assert!(matches!(project.input, InputSettings::Film { .. }));
    assert!(project.input.flat_field().is_none());

    project
        .add_photo(mixed_photo(
            directory.path().join("roll-a.ARW").to_str().unwrap(),
        ))
        .unwrap();

    project
        .add_photo(mixed_photo(
            directory.path().join("roll-b.ARW").to_str().unwrap(),
        ))
        .unwrap();

    let input = project.input.clone();
    let third = project
        .add_photo(mixed_photo(
            directory.path().join("camera-b.ARW").to_str().unwrap(),
        ))
        .unwrap();
    assert_eq!(project.input, input);
    assert!(project.contains_photo(third));
}
