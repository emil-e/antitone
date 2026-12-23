use super::*;
use crate::colour_treatments::{reproduction, storage::StandaloneLook};
use crate::photographic::stages::look;
mod acceptance;

#[test]
fn positive_entry_matches_independent_controls() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/frontier/positive-controls.json"
    ))
    .unwrap();
    let inputs = fixture["inputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 151);
    for variant in Variant::all() {
        let key = variant.id();
        let model = Model::new(
            Selection {
                negative: None,
                variant,
            },
            &AtomicBool::new(false),
        )
        .unwrap();
        let outputs = &fixture["outputs"][key];
        assert_eq!(inputs.len(), outputs["codes"].as_array().unwrap().len());
        for (index, input) in inputs.iter().enumerate() {
            let rgb = DVec3::from_array(std::array::from_fn(|c| input[c].as_f64().unwrap()));
            let Input::Positive(entry) = &model.input else {
                unreachable!()
            };
            let codes = &outputs["codes"][index];
            let codes = DVec3::from_array(std::array::from_fn(|c| codes[c].as_f64().unwrap()));
            assert!(
                (entry.coordinates(rgb).unwrap() - codes)
                    .abs()
                    .max_element()
                    < 1e-10,
                "{key}/{index}/codes"
            );
            let reference: DVec3 = serde_json::from_value(outputs["AP1"][index].clone()).unwrap();
            assert!(
                (model.ap1(rgb).unwrap() - reference).abs().max_element() < 2e-13,
                "{key}/{index}"
            );
        }
    }
}

#[test]
fn preparation_uses_shared_grid_and_explicit_encoded_ap1_output() {
    let cancel = AtomicBool::new(false);
    for variant in Variant::all() {
        let selection = Selection {
            negative: None,
            variant,
        };
        let model = Model::new(selection, &cancel).unwrap();
        let small = super::super::reproduction::Selection::Frontier(selection)
            .bake(3, &cancel)
            .unwrap();
        assert_eq!(small.lut().size(), 3);
        super::super::sampling::assert_material_vertices(small.lut(), |rgb| {
            Ok(model.ap1(rgb)?.map(look::encode))
        });
        let default = selection.prepare(&cancel).unwrap();
        assert_eq!(default.lut().size(), baking::DEFAULT_GRID);
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/frontier/positive-controls.json"
        ))
        .unwrap();
        let key = variant.id();
        assert_eq!(
            default.id().to_string(),
            fixture["outputs"][key]["lut_identity"].as_str().unwrap()
        );
        for row in fixture["outputs"][key]["baked_black_controls"]
            .as_array()
            .unwrap()
        {
            let input: DVec3 = serde_json::from_value(row["input"].clone()).unwrap();
            let expected_encoded: DVec3 = serde_json::from_value(row["encoded"].clone()).unwrap();
            let encoded = default
                .lut()
                .sample_encoded(input.map(look::encode))
                .unwrap();
            assert!((encoded - expected_encoded).abs().max_element() < 2e-15);
            assert!(default.lut().apply(input).unwrap().min_element() > 0.);
        }
        super::super::sampling::assert_material_vertices(default.lut(), |rgb| {
            Ok(model.ap1(rgb)?.map(look::encode))
        });
        assert_ne!(small.id(), default.id());
        assert_eq!(small.name(), default.name());
        assert!(model.bake(1, &cancel).is_err());
        assert!(
            model
                .bake(65, &AtomicBool::new(true))
                .unwrap_err()
                .to_string()
                .contains("cancelled")
        );
    }
}

#[cfg(feature = "ocio-reference")]
#[test]
fn positive_banks_match_printed_neutrals_and_keep_distinct_midtone_contrast() {
    use crate::{ocio::CpuRenderer, rendering::OutputTarget};

    let assets = [Variant::Standard, Variant::Soft].map(|variant| {
        Selection {
            negative: None,
            variant,
        }
        .prepare(&AtomicBool::new(false))
        .unwrap()
    });
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../tests/fixtures/frontier/positive-controls.json"
    ))
    .unwrap();
    for (target, key) in [
        (OutputTarget::Srgb, "srgb"),
        (OutputTarget::DisplayP3, "display_p3"),
    ] {
        let renderer = CpuRenderer::new(target).unwrap();
        let [standard, soft] = assets.each_ref().map(|asset| {
            let inputs =
                [0., 0.09, 0.18, 0.36].map(|x| asset.lut().apply(DVec3::splat(x)).unwrap());
            let rendered = renderer.render(&inputs).unwrap();
            target.encode_u16(&rendered).unwrap()
        });
        for (bank, codes) in [(Variant::Standard, &standard), (Variant::Soft, &soft)] {
            let expected: [[u16; 3]; 4] =
                serde_json::from_value(fixture["outputs"][bank.id()][key].clone()).unwrap();
            for (&actual, reference) in codes.iter().flatten().zip(expected.into_iter().flatten()) {
                assert!(actual.abs_diff(reference) < 10, "{target:?}: {codes:?}");
            }
        }
        for channel in 0..3 {
            assert!(standard[1][channel] < soft[1][channel]);
            assert!(standard[3][channel] > soft[3][channel]);
        }
    }
}

#[cfg(feature = "ocio-reference")]
#[test]
fn frontier_standard_preserves_shadow_separation_on_positive_input() {
    use crate::{color::AP1_TO_XYZ, ocio::CpuRenderer, rendering::OutputTarget};

    let asset = Selection {
        negative: None,
        variant: Variant::Standard,
    }
    .prepare(&AtomicBool::new(false))
    .unwrap();
    let target = OutputTarget::DisplayP3;
    let renderer = CpuRenderer::new(target).unwrap();

    let render_codes = |inputs: &[DVec3]| {
        let ap1: Vec<_> = inputs
            .iter()
            .map(|&x| asset.lut().apply(x).unwrap())
            .collect();
        renderer
            .render(&ap1)
            .unwrap()
            .iter()
            .map(|rgb| {
                let y = (target.rgb_to_xyz() * rgb.as_dvec3()).y;
                255. * target.encode(y.clamp(0., 1.)).unwrap()
            })
            .collect::<Vec<_>>()
    };
    let peak_to_trough = |values: &[f64]| {
        let mut peak = f64::NEG_INFINITY;
        let mut drop = 0_f64;
        for &value in values {
            peak = peak.max(value);
            drop = drop.max(peak - value);
        }
        drop
    };

    const FIRST: i32 = -550;
    let fur = DVec3::new(0.01751902, 0.02497499, 0.02721024);
    // Independent sampled print response in Display P3, in 8-bit codes/stop.
    for (name, ray, reference_dip) in [
        ("neutral", DVec3::ONE, 4.29),
        ("cool", fur, 2.28),
        ("warm", DVec3::new(2.4, 1.05, 0.62), 3.65),
        ("saturated red", DVec3::new(3., 0.56, 0.23), 5.39),
    ] {
        let scale = 0.18 / (AP1_TO_XYZ * ray).y;
        let inputs: Vec<_> = (FIRST..=-110)
            .map(|step| ray * (scale * (f64::from(step) / 100.).exp2()))
            .collect();
        let codes = render_codes(&inputs);
        // A half-stop contrast window distinguishes a visible shelf from
        // interpolation-cell wiggles in the shadows.
        let contrast: Vec<_> = (-500..=-142)
            .map(|step| {
                let i = (step - FIRST) as usize;
                2. * (codes[i + 25] - codes[i - 25])
            })
            .collect();
        let dip = peak_to_trough(&contrast);
        assert!(
            (dip - reference_dip).abs() < 0.05,
            "{name}: {dip} grey codes per stop"
        );
        assert!(peak_to_trough(&codes) < 0.04, "{name}: brightness reversal");
        if ray == DVec3::ONE {
            let at = |step| codes[(step - FIRST) as usize];
            assert!((at(-250) - 10.47).abs() < 0.05, "shadow level at −2.5 EV");
            assert!((at(-350) - 2.19).abs() < 0.05, "shadow level at −3.5 EV");
            let black = render_codes(&[DVec3::ZERO])[0];
            assert!(at(-350) - black > 1., "keep a full code above black");
        }
    }
    let signed = DVec3::new(-0.010289, 0.01379815, 0.02189772);
    let transition: Vec<_> = (0..=500)
        .map(|i| signed.lerp(fur, f64::from(i) / 500.))
        .collect();
    assert!(peak_to_trough(&render_codes(&transition)) < 0.05);
}

#[test]
fn formation_selects_the_native_bank_without_an_output_black_override() {
    let cancel = AtomicBool::new(false);
    for negative in [None]
        .into_iter()
        .chain(spektrafilm::Negative::all().map(Some))
    {
        for variant in Variant::all() {
            let model = Model::new(Selection { negative, variant }, &cancel).unwrap();
            let codes = match &model.input {
                Input::Positive(entry) => entry.coordinates(DVec3::ZERO).unwrap(),
                Input::Negative(entry) => entry.coordinates(DVec3::ZERO).unwrap(),
            };
            let black = model.ap1(DVec3::ZERO).unwrap();
            assert_eq!(black, density::load(variant).unwrap().sample(codes));
            assert!(black.min_element() > 0.);
        }
    }
}

#[test]
fn density_source_interpolation_reproduces_nonseparable_affine_data() {
    let nodes = (0..density::NODES)
        .map(|i| {
            let r = (i % 65) as f32 / 64.;
            let g = ((i / 65) % 65) as f32 / 64.;
            let b = (i / 4225) as f32 / 64.;
            [
                0.125 + 0.5 * r + 0.25 * g,
                0.25 + 0.125 * g + 0.5 * b,
                -0.125 + 0.25 * r + 0.5 * b,
            ]
        })
        .collect();
    let response = density::Response::new(nodes).unwrap();
    for r in [0., 0.1, 0.5, 1.] {
        for g in [0., 0.17, 1.] {
            for b in [0., 0.73, 1.] {
                let expected = DVec3::new(
                    0.125 + 0.5 * r + 0.25 * g,
                    0.25 + 0.125 * g + 0.5 * b,
                    -0.125 + 0.25 * r + 0.5 * b,
                );
                assert!(
                    (response.sample(DVec3::new(r, g, b) * 1023.) - expected)
                        .abs()
                        .max_element()
                        < 2e-15
                );
            }
        }
    }
}

#[test]
fn both_input_adapters_use_the_same_native_response_revision() {
    let portra = spektrafilm::Negative::from_id("kodak_portra_400");
    for (variant, bytes) in [
        (
            Variant::Standard,
            include_bytes!("../../../../../assets/frontier/density-standard.f32.z").as_slice(),
        ),
        (
            Variant::Soft,
            include_bytes!("../../../../../assets/frontier/density-soft.f32.z").as_slice(),
        ),
    ] {
        for negative in [None, portra] {
            let Provenance::Renderer { revision, .. } =
                (Selection { negative, variant }).provenance()
            else {
                unreachable!()
            };
            assert_eq!(revision, blake3::hash(bytes).to_hex().to_string());
        }
    }
}

#[test]
fn captured_renderer_metadata_keeps_optional_negative_without_reinterpreting_unknown_stocks() {
    let cancel = AtomicBool::new(false);
    let selection = Selection {
        negative: None,
        variant: Variant::Standard,
    };
    let asset = Model::new(selection, &cancel)
        .unwrap()
        .bake(3, &cancel)
        .unwrap();
    let asset = StandaloneLook::new(asset, selection.provenance()).unwrap();
    let value = serde_json::to_value(&asset).unwrap();
    assert!(value["origin"].get("negative").is_none());
    let reopened: StandaloneLook = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(reopened, asset);
    assert_eq!(
        reopened.provenance().recorded_selection(),
        Some(reproduction::Selection::Frontier(selection))
    );

    let mut retired = value;
    retired["origin"]["negative"] = "retired_colour_stock".into();
    let captured: StandaloneLook = serde_json::from_value(retired.clone()).unwrap();
    assert_eq!(captured.look().id(), asset.look().id());
    assert_eq!(captured.look().lut().nodes(), asset.look().lut().nodes());
    assert_eq!(captured.provenance().recorded_selection(), None);
    retired["origin"]["negative"] = "bad/stock".into();
    assert!(serde_json::from_value::<StandaloneLook>(retired).is_err());
}
