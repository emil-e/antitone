use super::*;

#[test]
fn compression_matches_independent_chart_drives_and_keeps_the_neutral_axis() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../../tests/fixtures/frontier/positive-controls.json"
    ))
    .unwrap();
    let chart: Vec<DVec3> = serde_json::from_value(fixture["normal_inputs"].clone()).unwrap();
    assert_eq!(chart.len(), 144);
    let mixed_controls: Vec<DVec3> =
        serde_json::from_value(fixture["normal_mixed_drives"].clone()).unwrap();
    let compressed_controls: Vec<DVec3> =
        serde_json::from_value(fixture["normal_compressed_drives"].clone()).unwrap();
    let active: Vec<bool> =
        serde_json::from_value(fixture["normal_compression_active"].clone()).unwrap();
    assert_eq!(chart.len(), mixed_controls.len());
    assert_eq!(chart.len(), compressed_controls.len());
    assert_eq!(chart.len(), active.len());
    for (((x, expected_mixed), expected_compressed), active) in chart
        .into_iter()
        .zip(mixed_controls)
        .zip(compressed_controls)
        .zip(active)
    {
        let compressed = records::scanner(x);
        assert!((compressed - expected_compressed).abs().max_element() < 1e-12);
        assert_eq!(
            (compressed - expected_mixed).abs().max_element() > 1e-12,
            active
        );
    }
    for n in [-1000., -1., 0., 0.18, 356.] {
        let x = DVec3::splat(n);
        assert!(
            (records::scanner(x) - x.max(DVec3::ZERO))
                .abs()
                .max_element()
                < 1e-12
        );
    }
}

#[test]
fn neutral_readout_matches_independently_sampled_bank_controls() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../../../tests/fixtures/frontier/positive-controls.json"
    ))
    .unwrap();
    let inputs: Vec<DVec3> = serde_json::from_value(fixture["neutral_inputs"].clone()).unwrap();
    assert_eq!(inputs.len(), 193);
    for variant in Variant::all() {
        let entry = Entry::new(variant).unwrap();
        let expected: Vec<DVec3> =
            serde_json::from_value(fixture["outputs"][variant.id()]["neutral_codes"].clone())
                .unwrap();
        assert_eq!(inputs.len(), expected.len());
        for (&input, expected) in inputs.iter().zip(expected) {
            assert!(
                (entry.coordinates(input).unwrap() - expected)
                    .abs()
                    .max_element()
                    < 1e-10
            );
        }
    }
}

#[test]
fn both_banks_place_scene_grey_and_read_the_same_reference_density_above_black() {
    use std::f64::consts::{FRAC_PI_4, SQRT_2};

    let definition = Definition::get().unwrap();
    for variant in Variant::all() {
        let readout = Readout::get(variant).unwrap();
        let entry = Entry::new(variant).unwrap();
        let at = |x| entry.coordinates(DVec3::splat(x)).unwrap();
        assert!((at(0.18) - readout.grey_codes).abs().max_element() < 1e-12);
        assert_eq!(at(-1.), at(0.));

        // At the colour speed point the negative adds 0.15 OD over base.
        let speed = 0.18 * SQRT_2 / (12.5 * FRAC_PI_4);
        let scale = definition.codes_per_od * readout.gains * *definition.neutral_rows.get(variant);
        let density = (at(speed) - at(0.)) / scale;
        assert!((density - DVec3::splat(0.15)).abs().max_element() < 1e-12);

        // A stop well above the knee and below native code compression.
        let expected = 0.6 * 2_f64.log10() * scale;
        assert!(
            ((at(4.) - at(2.)) / expected - DVec3::ONE)
                .abs()
                .max_element()
                < 1e-4
        );
    }
}
