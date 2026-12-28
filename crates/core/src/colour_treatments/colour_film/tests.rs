use super::*;
use crate::photographic::stages::look::decode;
use serde::Deserialize;
#[cfg(feature = "ocio-reference")]
mod calibration;
#[cfg(feature = "gpu")]
mod gpu;

#[derive(Deserialize)]
struct BakeProbes {
    linear_ap1: Vec<DVec3>,
    papers: std::collections::BTreeMap<String, PaperProbes>,
}

#[derive(Deserialize)]
struct PaperProbes {
    paper_log_h: Vec<DVec3>,
    encoded_ap1: Vec<DVec3>,
    #[cfg(all(feature = "gpu", feature = "render"))]
    display_p3_lab: Vec<DVec3>,
}

fn bake_probes() -> BakeProbes {
    serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/spektrafilm/paper-bake.json"
    ))
    .unwrap()
}

#[test]
fn production_cube_matches_the_independently_sampled_paper_look() {
    use crate::photographic::stages::look::encode;

    let probes = bake_probes();
    let cancel = AtomicBool::new(false);
    assert_eq!(probes.papers.len(), Paper::all().len());
    assert!(!probes.linear_ap1.is_empty());
    for paper in Paper::all() {
        let expected = &probes.papers[paper.id()];
        let model = Model::new(
            Selection {
                negative: None,
                paper,
            },
            &cancel,
        )
        .unwrap();
        let asset = model
            .bake(crate::colour_treatments::authoring::DEFAULT_GRID, &cancel)
            .unwrap();
        assert_eq!(expected.paper_log_h.len(), probes.linear_ap1.len());
        assert_eq!(expected.encoded_ap1.len(), probes.linear_ap1.len());
        for (i, rgb) in probes.linear_ap1.iter().enumerate() {
            let input = rgb.as_vec3().as_dvec3();
            let h = model.paper_exposure(input);
            assert!(
                (h - expected.paper_log_h[i]).abs().max_element() < 1e-12,
                "{} {rgb:?}: log exposure {h:?}",
                paper.id(),
            );
            let actual = asset.lut().sample_encoded(input.map(encode)).unwrap();
            let expected = expected.encoded_ap1[i];
            // Numerical agreement of independent implementations of the same cube.
            assert!(
                (actual - expected).abs().max_element() < 2e-6,
                "{} {rgb:?}: expected {expected:?}, got {actual:?}",
                paper.id(),
            );
        }
    }
}

#[derive(Deserialize)]
struct Fixtures {
    revision: String,
    cases: Vec<Case>,
}
#[derive(Deserialize)]
struct Case {
    negative: String,
    paper: String,
    input: Vec<DVec3>,
    film_h: Vec<DVec3>,
    film_density: Vec<DVec3>,
    paper_h: Vec<DVec3>,
    paper_density: Vec<DVec3>,
    reference_rgb: Vec<DVec3>,
}
fn fixtures() -> Fixtures {
    serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/spektrafilm/conformance.json"
    ))
    .unwrap()
}

fn chart_stock(id: &str) -> bool {
    matches!(id, "kodak_gold_200" | "kodak_portra_400")
}

#[test]
fn print_controls_cover_every_selectable_pair_and_preserve_identity() {
    let f = fixtures();
    let manifest: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../assets/formation/provenance.json"
    ))
    .unwrap();
    assert_eq!(manifest["sources"]["spektrafilm"]["revision"], f.revision);
    assert_eq!(manifest["revision"], data::catalog().revision);
    let expected: std::collections::BTreeSet<_> = Negative::all()
        .flat_map(|n| Paper::all().map(move |p| (n.id().to_owned(), p.id().to_owned())))
        .collect();
    let actual = f
        .cases
        .iter()
        .map(|v| (v.negative.clone(), v.paper.clone()))
        .collect();
    assert_eq!(expected, actual);
    for case in &f.cases {
        assert_eq!(case.reference_rgb.len(), case.input.len());
        assert!(case.reference_rgb.iter().all(|v| v.is_finite()));
    }
    for n in Negative::all() {
        assert_eq!(Negative::from_id(n.id()), Some(n));
    }
    for paper in Paper::all() {
        for negative in [None, Some(Negative::from_id("kodak_portra_400").unwrap())] {
            let s = Selection { negative, paper };
            assert_eq!(s.provenance().recorded_selection(), Some(s.into()));
        }
    }
}

#[test]
fn credits_distinguish_adapted_profiles_from_independent_reconstructions() {
    let selection = Selection {
        negative: Some(Negative::from_id("kodak_exr_50d_5245").unwrap()),
        paper: Paper::default(),
    };
    let Provenance::Photochemical {
        attribution,
        generator,
        revision,
        ..
    } = selection.provenance()
    else {
        panic!("expected a colour print");
    };
    assert_eq!(revision, data::catalog().revision);
    assert!(generator.starts_with("antitone-colour-print-s4-v1:"));
    assert!(attribution.contains("H-1-5245t"));
    assert!(attribution.contains(&format!(
        "{}: profile adapted from spektrafilm",
        selection.paper.name()
    )));
    assert!(attribution.contains("Copyright (c) 2026 Andrea Volpato"));
    assert!(attribution.contains("Paulo Cunha Martins"));

    let mixed = Selection {
        negative: Negative::from_id("kodak_portra_400"),
        paper: Paper::from_id("fujifilm_crystal_archive_typeii").unwrap(),
    };
    let Provenance::Photochemical { attribution, .. } = mixed.provenance() else {
        panic!("expected a colour print");
    };
    assert!(attribution.contains("E-4050"));
    assert!(attribution.contains("Effective dye spectra from the spektrafilm profile"));
    let gold = Negative::from_id("kodak_gold_200").unwrap().attribution();
    assert!(gold.contains("E-7022") && gold.contains("H-1-5203t"));
    assert!(attribution.contains("Supra Endura"));
    assert!(attribution.contains("profile adapted from spektrafilm"));

    let timed = Selection {
        paper: Paper::from_id("kodak_2393").unwrap(),
        ..mixed
    };
    let Provenance::Photochemical { attribution, .. } = timed.provenance() else {
        panic!("expected a colour print");
    };
    assert!(attribution.contains("H-1-2393t"));

    let direct = Selection {
        negative: None,
        paper: Paper::from_id("fujifilm_fujiflex").unwrap(),
    };
    let Provenance::Photochemical { attribution, .. } = direct.provenance() else {
        panic!("expected a direct colour print");
    };
    assert!(attribution.contains("AF3-0172U6"));
    assert!(attribution.contains("Athanor"));
    assert!(attribution.contains("reference negative"));
}

#[test]
fn calibrated_prints_reach_grey_and_follow_relative_transmission() {
    let cases = fixtures().cases;
    let cancel = AtomicBool::new(false);
    let catalog = data::catalog();
    for n in Negative::all() {
        let formation = Formation::new(n, &cancel).unwrap();
        let grey = formation.density(DVec3::splat(0.18));
        for paper in &catalog.paper {
            let pair = catalog
                .pairs
                .iter()
                .find(|p| p.negative.as_deref() == Some(n.id()) && p.paper == paper.id)
                .unwrap();
            let pivot = film_cmy_to_print_log_raw(formation.profile, pair, grey);
            assert!(
                (pivot - paper.positive_gray_log_h).abs().max_element() < 1e-8,
                "{} / {}: {pivot:?}",
                n.id(),
                paper.id
            );

            // Predict the exposure from the change in transmission, not the fitted time.
            let case = cases
                .iter()
                .find(|case| case.negative == n.id() && case.paper == paper.id)
                .unwrap();
            let bands: Vec<_> = formation
                .spectrum()
                .map(|(i, dyes, base)| {
                    let light = pair.weights[i] * 10_f64.powf(-base - dyes.dot(grey));
                    (dyes, light)
                })
                .collect();
            let white: DVec3 = bands.iter().map(|(_, light)| *light).sum();
            let target = paper.positive_gray_log_h.map(|v| 10_f64.powf(v));
            let floors = DVec3::splat(EPSILON * (1. + pair.print_exposure));
            assert_eq!(case.film_density.len(), case.input.len());
            for (i, &d) in case.film_density.iter().enumerate() {
                let ratio: DVec3 = bands
                    .iter()
                    .map(|(dyes, light)| *light / white * 10_f64.powf(dyes.dot(grey - d)))
                    .sum();
                let expected = ((target - floors) * ratio + floors).map(f64::log10);
                let actual = film_cmy_to_print_log_raw(formation.profile, pair, d);
                assert!(
                    (actual - expected).abs().max_element() < 1e-10,
                    "{} / {}: sample {i}, {actual:?} vs {expected:?}",
                    n.id(),
                    paper.id
                );
                // The independent source wedge has its own printer balance.
                let density = develop_print_morph(paper, case.paper_h[i]);
                assert!((density - case.paper_density[i]).abs().max_element() < 1e-10);
            }
        }
    }
}

#[test]
fn equal_record_exposures_follow_every_neutral_knot_without_added_inhibition() {
    for negative in Negative::all() {
        let film = Formation::new(negative, &AtomicBool::new(false)).unwrap();
        let profile = film.profile;
        for (&h, &d) in profile.log_exposure.iter().zip(&profile.density_curves) {
            assert_eq!(film.develop(DVec3::splat(h)), d, "{} at {h}", negative.id());
        }
        let case = fixtures()
            .cases
            .into_iter()
            .find(|c| c.negative == negative.id())
            .unwrap();
        for (&input, &expected) in case.input.iter().zip(&case.film_h) {
            if input.min_element() == input.max_element() {
                let expected = if chart_stock(negative.id()) {
                    DVec3::splat((input.x / 0.18 + EPSILON).log10())
                } else {
                    expected
                };
                let actual = film.expose(input);
                assert!(
                    (actual - expected).abs().max_element() < 1e-7,
                    "{}: {input:?} {actual:?} {expected:?}",
                    negative.id()
                );
            }
        }
    }
}

#[test]
fn exr_preserves_the_datasheet_grey_placement() {
    let stock = Negative::from_id("kodak_exr_50d_5245").unwrap();
    let formation = Formation::new(stock, &AtomicBool::new(false)).unwrap();
    let profile = formation.profile;
    for (&log_exposure, &fitted) in profile.log_exposure.iter().zip(&profile.density_curves) {
        let gray = DVec3::splat(0.18 * 10_f64.powf(log_exposure));
        let formed = formation.density(gray);
        assert!(
            (formed - fitted).abs().max_element() < 0.005,
            "EXR 50D neutral at log H {log_exposure}: {formed:?} vs {fitted:?}"
        );
    }
}

#[test]
fn exr_formation_separates_highlights_then_rolls_off_before_the_table_ends() {
    let cancel = AtomicBool::new(false);
    let stock = Negative::from_id("kodak_exr_50d_5245").unwrap();
    let formation = Formation::new(stock, &cancel).unwrap();
    let neutral = |ev: f64| formation.density(DVec3::splat(0.18 * ev.exp2()));
    let scene_highlights = neutral(5.) - neutral(4.);
    let extreme_highlights = neutral(12.) - neutral(11.);
    assert!(
        scene_highlights.min_element() > 0.02,
        "{scene_highlights:?}"
    );
    assert!(
        extreme_highlights.max_element() < 0.1 * scene_highlights.min_element(),
        "{extreme_highlights:?}"
    );
}

#[test]
fn equal_luminance_inputs_can_have_different_printed_brightness() {
    for paper in Paper::all() {
        let model = Model::new(
            Selection {
                negative: None,
                paper,
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        let luminance = crate::color::AP1_TO_XYZ.row(1);
        for colour in [DVec3::new(0.32, 0.16, 0.10), DVec3::new(0.05, 0.18, 0.30)] {
            let neutral_input = DVec3::splat(luminance.dot(colour));
            let neutral = model.paper_exposure(neutral_input);
            let actual = model.paper_exposure(colour);
            let rendered = model.encoded(colour).unwrap().map(decode);
            let rendered_neutral = model.encoded(neutral_input).unwrap().map(decode);
            assert!(
                luminance.dot(rendered - rendered_neutral).abs() > 1e-6,
                "{}",
                paper.id()
            );
            let difference = actual - neutral;
            assert!(
                (difference - DVec3::splat(difference.x))
                    .abs()
                    .max_element()
                    > 1e-6,
                "{}",
                paper.id()
            );
        }
    }
}

#[test]
fn every_media_record_requires_its_fixed_gray_exposure_target() {
    let mut value: serde_json::Value =
        serde_json::from_slice(&data::decompress("catalog.json.z").unwrap()).unwrap();
    for i in 0..value["paper"].as_array().unwrap().len() {
        let driver = value["paper"][i]
            .as_object_mut()
            .unwrap()
            .remove("positive_gray_logH")
            .unwrap();
        assert!(serde_json::from_value::<data::Catalog>(value.clone()).is_err());
        value["paper"][i]["positive_gray_logH"] = driver;
    }
}

#[test]
fn cubic_sampler_preserves_cross_terms_and_nonfinite_input_rejects() {
    let size = 5;
    let mut values = Vec::new();
    for i in 0..size {
        for j in 0..size {
            for k in 0..size {
                let x = i as f64 / 4.;
                let y = j as f64 / 4.;
                let z = k as f64 / 4.;
                values.push(DVec3::new(x * y, x * y * z, x * x * x + z));
            }
        }
    }
    let grid = CubicGrid {
        size,
        min: DVec3::ZERO,
        max: DVec3::ONE,
        values,
    };
    let result = grid.sample(DVec3::new(0.3, 0.7, 0.2));
    assert!(
        (result - DVec3::new(0.21, 0.042, 0.227))
            .abs()
            .max_element()
            < 1e-14
    );
    let model = Model::new(
        Selection {
            negative: None,
            paper: Paper::default(),
        },
        &AtomicBool::new(false),
    )
    .unwrap();
    assert!(model.encoded(DVec3::splat(f64::NAN)).is_err());
    assert!(model.encoded(DVec3::splat(f64::INFINITY)).is_err());
}

#[test]
fn cancellation_and_baked_sample_order_are_explicit() {
    let cancel = AtomicBool::new(false);
    let model = Model::new(
        Selection {
            negative: None,
            paper: Paper::default(),
        },
        &cancel,
    )
    .unwrap();
    let asset = model.bake(5, &cancel).unwrap();
    let lut = asset.lut();
    for (r, g, b) in [(0, 0, 0), (4, 0, 0), (0, 4, 0), (0, 0, 4), (2, 3, 1)] {
        let input =
            crate::colour_treatments::smooth::scene(DVec3::new(r as f64, g as f64, b as f64) / 4.)
                .unwrap();
        let expected = model.encoded(input).unwrap();
        let actual = DVec3::from_array(lut.nodes()[(b * 5 + g) * 5 + r].map(f64::from));
        assert!((actual - expected).abs().max_element() < 2e-6);
    }
    cancel.store(true, Ordering::Relaxed);
    assert!(model.bake(5, &cancel).is_err());
    assert!(
        Model::new(
            Selection {
                negative: Some(Negative::all().next().unwrap()),
                paper: Paper::default()
            },
            &cancel
        )
        .is_err()
    );
}
