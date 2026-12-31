#![cfg(feature = "project")]
#[path = "../../../tests/support/recipe.rs"]
mod recipe_fixture;
use antitone::{
    flat_field::{FlatField, FlatFieldSettings},
    processing::InputSettings,
    project::{Photo, PhotoId, Project, Save},
    repair::{RepairMask, RepairOrigin},
};
use recipe_fixture::RecipeFixture;
use std::sync::Arc;

fn project() -> (Project, PhotoId) {
    let mut project = Project {
        input: InputSettings::negative(antitone::processing::Calibration {
            dmin: glam::DVec3::splat(0.8),
        }),
        ..Default::default()
    };
    let id = project
        .add_photo(Photo {
            orientation: Some(Default::default()),
            ..Photo::from_capture("negative.ARW".into())
        })
        .unwrap();
    (project, id)
}

#[test]
fn saved_negative_noise_reduction_is_roll_wide_and_leaves_the_neutral_prefix_unchanged() {
    let (mut project, first) = project();
    let off = serde_json::to_value(&project).unwrap();
    let saved_input = &off["input"];
    assert_eq!(saved_input["kind"], "film");
    assert_eq!(saved_input["interpretation"]["kind"], "negative");
    assert!(saved_input.get("noise_reduction").is_none());
    // A non-default scale remains an authored choice even when both amounts are zero.
    let mut explicit = off.clone();
    explicit["input"]["noise_reduction"] = serde_json::json!({
        "scale": 0.5, "luminance": 0., "chroma": 0.
    });
    let restored: Project = serde_json::from_value(explicit).unwrap();
    assert_eq!(
        serde_json::to_value(restored).unwrap()["input"]["noise_reduction"]["scale"],
        0.5
    );
    let reopened_off: Project = serde_json::from_value(off).unwrap();
    let inactive = reopened_off.input.noise_reduction().unwrap();
    assert_eq!(inactive.scale, 1.);
    assert!(!inactive.enabled());
    assert_eq!(
        reopened_off
            .fixture_recipe(first, [12, 12, 864, 576].into())
            .unwrap()
            .noise_reduction(),
        Some(Default::default())
    );

    let mut second = project.photo(first).unwrap().clone();
    second.source = antitone::project::Source::capture("other.ARW".into());
    let second = project.add_photo(second).unwrap();
    let unfiltered = project
        .fixture_recipe(first, [12, 12, 864, 576].into())
        .unwrap();
    let settings = antitone::processing::FilmNoiseReduction {
        scale: 1.85,
        luminance: 0.15,
        chroma: 0.65,
    };
    let InputSettings::Film {
        noise_reduction, ..
    } = &mut project.input
    else {
        unreachable!("negative fixture");
    };
    *noise_reduction = settings;
    assert_eq!(unfiltered.noise_reduction(), Some(Default::default()));
    let mut encoded = serde_json::to_value(&project).unwrap();
    assert_eq!(
        encoded["input"]["noise_reduction"],
        serde_json::json!({"scale": 1.85, "luminance": 0.15, "chroma": 0.65})
    );
    let mut reopened: Project = serde_json::from_value(encoded.clone()).unwrap();
    for source in [first, second] {
        assert_eq!(
            reopened
                .fixture_recipe(source, [12, 12, 864, 576].into())
                .unwrap()
                .noise_reduction(),
            Some(settings)
        );
    }
    assert_eq!(
        reopened
            .fixture_recipe(first, [12, 12, 864, 576].into())
            .unwrap()
            .neutral,
        unfiltered.neutral
    );
    reopened.input = InputSettings::Digital {};
    for source in [first, second] {
        assert!(
            reopened
                .fixture_recipe(source, [12, 12, 864, 576].into())
                .unwrap()
                .noise_reduction()
                .is_none()
        );
    }
    let digital = serde_json::to_value(&reopened).unwrap();
    assert_eq!(digital["input"], serde_json::json!({ "kind": "digital" }));

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("invalid-noise-reduction.antitone");
    let mut obsolete = encoded.clone();
    obsolete["schema"] = 48.into();
    obsolete["input"]["noise_reduction"]["scale"] = 4.into();
    std::fs::write(&path, serde_json::to_vec(&obsolete).unwrap()).unwrap();
    assert!(
        Project::load(&path).is_err(),
        "schema 48 used a different scale"
    );

    encoded["input"]["noise_reduction"]["scale"] = 0.into();
    std::fs::write(&path, serde_json::to_vec(&encoded).unwrap()).unwrap();
    assert!(Project::load(&path).is_err());
    let InputSettings::Film {
        noise_reduction, ..
    } = &mut project.input
    else {
        unreachable!("negative fixture");
    };
    noise_reduction.scale = f64::NAN;
    assert!(project.save(&path, Save::Replace).is_err());
}

#[test]
fn changing_interpretation_preserves_the_resolved_source() {
    use antitone::processing::{Illumination, Material};

    let (mut project, id) = project();
    let capture = |project: &Project| {
        project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap()
    };
    let white = capture(&project);
    project.input.scan_mut().unwrap().illumination = Illumination::NarrowbandRgb {};
    let rgb = capture(&project);
    assert_eq!(white.neutral.source, rgb.neutral.source);
    assert_ne!(white.neutral.interpretation, rgb.neutral.interpretation);
    project.input.film_baseline_mut().unwrap().exposure = -1.5;
    project.input.film_baseline_mut().unwrap().wb.tint = 0.45;
    let InputSettings::Film {
        noise_reduction, ..
    } = &mut project.input
    else {
        unreachable!()
    };
    noise_reduction.chroma = 0.75;
    noise_reduction.luminance = 0.2;
    let graded = capture(&project);
    assert_eq!(rgb.neutral, graded.neutral);
    assert_ne!(rgb.baseline, graded.baseline);
    project.input.set_material(Material::BlackAndWhite {});
    let silver = capture(&project);
    assert_eq!(rgb.neutral.source, silver.neutral.source);
    assert_ne!(rgb.neutral.interpretation, silver.neutral.interpretation);
    assert_eq!(silver.baseline.exposure, -1.5);
    assert_eq!(silver.baseline.wb, Default::default());
    assert_eq!(silver.denoise.unwrap().chroma, 0.);
    assert_eq!(silver.denoise.unwrap().luminance, 0.2);
    let antitone::project::Source::Capture(input) = &mut project.photo_mut(id).unwrap().source;
    input.starting_ev = Some(2.);
    project.input.scan_mut().unwrap().illumination = Illumination::default();
    project.input.film_baseline_mut().unwrap().wb.tint = -0.5;
    assert_eq!(silver, capture(&project));
    project.input.set_material(Material::default());
    let colour = capture(&project);
    assert_eq!(white.neutral, colour.neutral);
    assert_eq!(colour.denoise.unwrap().chroma, 0.75);
    assert_eq!(colour.baseline.wb.tint, -0.5);
    project.input = InputSettings::Digital {};
    let digital = capture(&project);
    assert_eq!(digital.neutral.source, white.neutral.source);
    assert_eq!(digital.neutral.starting_exposure().unwrap().ev(), 2.);
    assert!(digital.neutral.source.correction().is_none());
    assert_eq!(digital.baseline, Default::default());
}

#[test]
fn uncalibrated_intent_can_be_captured_without_claiming_a_positive_is_ready() {
    let (mut project, id) = project();
    project.input = InputSettings::default();
    assert!(!project.input.ready());
    let recipe = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    assert_eq!(recipe.neutral.input(), project.input.interpretation());
    assert!(recipe.neutral.input().calibration().is_none());

    let captured = recipe.neutral.clone();
    project.input = InputSettings::Digital {};
    assert_ne!(
        captured,
        project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap()
            .neutral
    );
    assert!(
        !captured.input().ready(),
        "later calibration cannot change captured intent"
    );
}

#[test]
fn accepted_recipes_capture_grades_composition_and_repair_metadata() {
    let (mut project, id) = project();
    let empty = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    let repair = project
        .photo_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([120, 100], [1, 1], vec![true]).unwrap(),
            RepairOrigin::Manual,
            [64, 0],
        )
        .unwrap();
    let repaired = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    assert_ne!(empty, repaired);
    assert!(empty.neutral == repaired.neutral);
    let layers = project
        .photo_mut(id)
        .unwrap()
        .adjustment_layers
        .as_mut()
        .unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 1.)
        .unwrap();
    project.input.film_baseline_mut().unwrap().exposure = 0.5;
    project
        .input
        .scan_orientation_mut()
        .unwrap()
        .turn_clockwise();
    let graded = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    assert_ne!(repaired, graded);
    assert_eq!(repaired.neutral, graded.neutral);
    assert_eq!(repaired.repairs, graded.repairs);
    assert_eq!(
        repaired.grade.layers()[0].grade.exposure,
        0.,
        "captured recipe is immutable"
    );
    let original_gamma = project.input.clone();
    if let InputSettings::Film {
        interpretation:
            antitone::processing::FilmInterpretation::Negative {
                characteristic: antitone::processing::Characteristic { gamma, .. },
                ..
            },
        ..
    } = &mut project.input
    {
        *gamma = 0.7;
    }
    assert_ne!(
        graded.neutral,
        project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap()
            .neutral
    );
    project.input = original_gamma;
    let mut metadata = serde_json::to_value(&project).unwrap();
    metadata["photos"][0]["repairs"][0]["id"] = 4.into();
    metadata["photos"][0]["repairs"][0]["origin"] = "detected".into();
    let metadata: Project = serde_json::from_value(metadata).unwrap();
    let captured_metadata = metadata
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    assert_ne!(graded, captured_metadata);
    assert_eq!(captured_metadata.repairs[0].id.0, 4);
    assert_eq!(captured_metadata.repairs[0].origin, RepairOrigin::Detected);
    project
        .photo_mut(id)
        .unwrap()
        .repairs
        .remove(repair)
        .unwrap();
    assert!(
        project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap()
            .repairs
            .is_empty()
    );
    assert_eq!(repaired.repairs[0].id, repair);
}

#[test]
fn recipe_capture_uses_the_requested_photo_and_deleted_photos_leave_only_correction_provenance() {
    let (mut project, first) = project();
    let mut second = project.photo(first).unwrap().clone();
    second.source = antitone::project::Source::capture("other.ARW".into());
    let layers = second.adjustment_layers.as_mut().unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 2.)
        .unwrap();
    let second = project.add_photo(second).unwrap();
    let map = Arc::new(
        FlatField::from_nodes([12, 12, 864, 576], [2, 2], vec![glam::DVec3::ONE; 4]).unwrap(),
    );
    let field = FlatFieldSettings::new("other.ARW", map);
    *project.input.flat_field_mut().unwrap() = Some(field.clone());
    assert!(project.contains_photo(first) && project.contains_photo(second));
    let a = project
        .fixture_recipe(first, [12, 12, 864, 576].into())
        .unwrap();
    let b = project
        .fixture_recipe(second, [12, 12, 864, 576].into())
        .unwrap();
    assert_eq!(
        a.neutral, b.neutral,
        "supplied camera data does not depend on photo IDs"
    );
    assert_ne!(a.grain_seed, b.grain_seed);
    assert_eq!(a.grade.layers()[0].grade.exposure, 0.);
    assert_eq!(b.grade.layers()[0].grade.exposure, 2.);
    project.remove_from_filmstrip(second).unwrap();
    assert!(
        project
            .fixture_recipe(second, [12, 12, 864, 576].into())
            .is_err()
    );
    assert_eq!(project.input.flat_field(), Some(&field));
    serde_json::to_value(&project).unwrap();
}

#[test]
fn halation_is_captured_without_repair_invalidation_or_grain_enablement() {
    let (mut project, id) = project();
    let clean = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    project.rendering.halation = antitone::photographic::stages::halation::HalationSettings {
        enabled: true,
        size: 0.125,
        strength: 0.3,
    };
    let captured = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    assert_ne!(clean, captured);
    assert_eq!(clean.neutral, captured.neutral);
    assert!(!captured.grain.enabled);
    assert!(
        captured
            .halation
            .parameters(captured.composition.crop().size)
            .unwrap()
            .is_some()
    );
    project.rendering.halation.strength = 0.4;
    assert_eq!(
        captured.halation.strength, 0.3,
        "captured recipe stays immutable"
    );
    assert_ne!(
        captured,
        project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap()
    );
    project.rendering.halation.enabled = false;
    assert_ne!(
        clean,
        project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap()
    );
    assert!(
        !project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap()
            .halation
            .enabled
    );
}

#[test]
fn grain_is_captured_immutably_without_changing_neutral_repair_identity() {
    let (mut project, id) = project();
    let clean = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    let film = antitone::photographic::stages::grain::GrainPreset::ThirtyFiveMm.settings();
    project.rendering.grain = film;
    let captured = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    assert_eq!(captured.grain, film);
    assert_ne!(clean, captured);
    assert_eq!(clean.neutral, captured.neutral);
    project.rendering.grain.image_sigma *= 1.5;
    assert_ne!(
        captured,
        project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap(),
        "independently authored image sigma is rendering identity"
    );
    project.rendering.grain.image_sigma = film.image_sigma;
    project.rendering.grain.amount *= 2.;
    let edited = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    assert_ne!(captured, edited);
    assert_eq!(captured.grain, film);
    assert_eq!(captured.grain_seed, id.0);
    project.rendering.grain.enabled = false;
    assert!(captured.grain.enabled);
}

#[test]
fn emulation_resolves_from_the_captured_crop_not_its_source_bounds_or_orientation() {
    use antitone::photographic::stages::grain::GrainSettings;
    let (mut project, id) = project();
    project.rendering.grain = GrainSettings {
        enabled: true,
        size: 0.040,
        image_sigma: 0.040,
        ..Default::default()
    };
    let full = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    project.photo_mut(id).unwrap().crop = Some(antitone::crop::Crop {
        center: [444., 300.],
        size: [432, 288],
        angle: 0.21,
    });
    let cropped = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    assert_eq!(
        full.neutral, cropped.neutral,
        "crop scale does not alter captured input interpretation"
    );
    let check = |recipe: &antitone::image_recipe::ImageRecipe, expected: f64| {
        let parameters = recipe
            .grain
            .parameters(recipe.composition.crop().size)
            .unwrap()
            .unwrap();
        assert!((parameters.image_mtf_sigma - expected).abs() < 1e-12);
        assert!((parameters.grain_size - expected * 1.375).abs() < 1e-12);
    };
    check(&full, 0.2304);
    check(&cropped, 0.1152);
    project
        .input
        .scan_orientation_mut()
        .unwrap()
        .turn_clockwise();
    check(
        &project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap(),
        0.1152,
    );
    check(
        &project
            .fixture_recipe(id, [12, 12, 864, 588].into())
            .unwrap(),
        0.1152,
    );
    project.photo_mut(id).unwrap().crop = None;
    check(&cropped, 0.1152); // An in-flight recipe retains its accepted crop.
}

#[test]
fn accepted_look_identity_is_numeric_immutable_and_downstream_of_neutral_repairs() {
    use antitone::colour_treatments::{Lut3D, LutAsset};
    use std::sync::Arc;
    let (mut project, id) = project();
    project
        .photo_mut(id)
        .unwrap()
        .repairs
        .insert(
            RepairMask::new([120, 100], [1, 1], vec![true]).unwrap(),
            RepairOrigin::Manual,
            [64, 0],
        )
        .unwrap();
    let none = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    let lut = Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4, 0.3, 0.2]; 8]).unwrap());
    project.rendering.lut = Some(Arc::new(LutAsset::new("First".into(), lut.clone())));
    let looked = project
        .fixture_recipe(id, [12, 12, 864, 576].into())
        .unwrap();
    assert_ne!(none, looked);
    assert_eq!(none.neutral, looked.neutral);
    assert_eq!(none.repairs, looked.repairs);
    assert!(Arc::ptr_eq(
        looked.treatments.lut.as_ref().unwrap().lut(),
        &lut
    ));
    project.rendering.lut = Some(Arc::new(LutAsset::new("Renamed".into(), lut.clone())));
    assert_eq!(
        looked,
        project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap()
    );
    project.rendering.lut = None;
    assert_eq!(
        none,
        project
            .fixture_recipe(id, [12, 12, 864, 576].into())
            .unwrap()
    );
    assert_eq!(looked.treatments.lut.as_ref().unwrap().id(), lut.id());
}
