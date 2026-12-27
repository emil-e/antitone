#![cfg(feature = "raw")]
use antitone::raw::RawFile;
use glam::DVec3;

#[path = "../../../tests/support/raw_fixture.rs"]
mod fixture;
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;

#[test]
fn libraw_clipped_colour_keeps_floating_headroom_and_repeats_in_both_output_balances() {
    let file = fixture::bayer_dng_with_as_shot([58982, 65535, 65535], [2, 1, 2]);
    // Diagnostic uncorrected opening selects LibRaw even in SDK-enabled builds.
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    assert_eq!(raw.metadata().as_shot_wb(), [2., 1., 2., 1.]);
    // Red and blue have equal capture gains, but only blue and green clip.
    // The stronger blue cannot be lowered to red; green takes the opposed
    // estimate from the surviving red and the recorded blue.
    let red = 2. * 58982. / 65535.;
    let green = ((f64::cbrt(red) + 2_f64.cbrt()) / 2.).powi(3);
    let mut previous = None;
    for wb in [[2., 1., 2., 1.], [1.; 4], [2., 1., 2., 1.]] {
        let developed = raw.develop_fixture(wb).unwrap();
        let value = developed.pixel(32, 32).unwrap();
        let scale = wb[..3].iter().copied().fold(0., f64::max) / wb[1];
        assert!(
            developed.is_continuous(),
            "changed pixels must not be rounded/clipped back to RGB16"
        );
        let expected = DVec3::new(red * wb[0] / 2., green * wb[1], wb[2]);
        // LibRaw truncates WB-scaled codes before DHT. Allow a few code
        // values of interpolation and scaling error in the uniform patch.
        let error = (value * scale - expected).abs();
        assert!(
            error.x < 4. / 65535. && error.y < 8. / 65535. && error.z < 4. / 65535.,
            "{value:?} vs {expected:?}"
        );
        if wb == [1.; 4] {
            assert!(
                value.y > 1.,
                "unity development must retain reconstructed sensor overrange"
            );
        }
        if wb == [2., 1., 2., 1.] {
            if let Some(previous) = previous {
                assert_eq!(
                    value, previous,
                    "repeat development cannot compound repair or retain stale floats"
                );
            }
            previous = Some(value);
        }
    }
}

#[test]
fn metadata_white_admits_repair_below_nominal_without_rescaling_the_source() {
    // Code 54,000 exceeds black + 0.75 * (white - black), but not nominal white.
    let file = fixture::bayer_dng_with_linearity_limit(
        |x, y| {
            if x < 24 && y < 24 {
                [54000; 3]
            } else {
                [8000, 12000, 16000]
            }
        },
        &[4096],
    );
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    assert_eq!(raw.metadata().linear_max[..3], [50175; 3]);
    for wb in [[2., 1., 2., 1.], [1.; 4]] {
        let image = raw.develop_fixture(wb).unwrap();
        assert!(image.is_continuous());
        let gain = DVec3::new(wb[0], wb[1], wb[2]) / wb[0];
        let settled = image.pixel(48, 48).unwrap();
        let expected = DVec3::new(3904., 7904., 11904.) / 61439. * gain;
        assert!((settled - expected).abs().max_element() < 3. / 65535.);
        let lamp = image.pixel(12, 12).unwrap() / gain * DVec3::new(2., 1., 2.);
        assert!(
            lamp.min_element() > 0.9,
            "reconstruction must lift the weak channel: {lamp:?}"
        );
        assert!(lamp.max_element() - lamp.min_element() < 0.002, "{lamp:?}");
    }
}

#[test]
fn metadata_white_comparison_uses_black_subtracted_codes() {
    for black in [&[4096][..], &[4096; 4][..]] {
        for (signal, should_repair) in [(50000, false), (50500, true)] {
            let file = fixture::bayer_dng_with_linearity_limit(|_, _| [signal; 3], black);
            let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
            assert_eq!(raw.metadata().linear_max[..3], [50175; 3]);
            let image = raw.develop_fixture([2., 1., 2., 1.]).unwrap();
            assert_eq!(
                image.is_continuous(),
                should_repair,
                "RAW code {signal}, black {black:?}"
            );
        }
    }
}

#[test]
fn nominal_white_margin_only_applies_without_a_linearity_limit() {
    // A small shortfall from nominal can still be camera saturation. When
    // metadata gives a limit, even half that shortfall must stay unadmitted.
    let nominal = fixture::bayer_dng_with_as_shot([65505; 3], [2, 1, 2]);
    let limited = fixture::bayer_dng_with_linearity_limit(|_, _| [50160; 3], &[4096]);
    for (file, limit, repair) in [(nominal, 0, true), (limited, 50175, false)] {
        let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
        assert_eq!(raw.metadata().linear_max[..3], [limit; 3]);
        let image = raw.develop_fixture([1.; 4]).unwrap();
        assert_eq!(image.is_continuous(), repair);
        if repair {
            assert!(image.pixel(32, 32).unwrap().y > 1.99);
        }
    }
}

#[test]
fn tied_capture_whites_keep_the_same_anchor_with_asymmetric_output_gains() {
    // All channels exceed the declared linearity limit. Red and blue have
    // equal capture whites, so red anchors even when its output codes round down.
    let file = fixture::bayer_dng_with_linearity_limit(|_, _| [60000, 60000, 51000], &[4096]);
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    let expected = 2. * (60000. - 4096.) / (65535. - 4096.);
    for blue in [1., 3.] {
        let image = raw.develop_fixture([1., 1., blue, 1.]).unwrap();
        let green = image.pixel(32, 32).unwrap().y * blue;
        assert!((green - expected).abs() < 0.0002, "{green} vs {expected}");
    }
}

#[test]
fn rejected_capture_balance_is_not_replaced_by_output_gains() {
    // LibRaw rejects this extreme ratio and clears the red gain.
    let file = fixture::bayer_dng_with_as_shot([65535; 3], [256, 1, 2]);
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    assert_eq!(raw.metadata().as_shot_wb()[0], 0.);
    for wb in [[1.; 4], [2., 1., 2., 1.]] {
        let image = raw.develop_fixture(wb).unwrap();
        assert!(!image.is_continuous());
        assert_eq!(image.pixel_codes(32, 32).unwrap()[0], 65535);
    }
}

#[test]
fn ordinary_unity_source_keeps_its_declared_camera_codes() {
    let file = fixture::bayer_dng();
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    let image = raw.develop_fixture([1.; 4]).unwrap();
    assert!(!image.is_continuous());
    assert_eq!(
        image.pixel_codes(32, 32).unwrap()[..3],
        [8000, 16000, 24000]
    );
}

#[test]
fn libraw_unclipped_nearwhite_colour_remains_integer_and_unchanged() {
    for signal in [[58982, 63569, 52428], [58982, 65207, 52428]] {
        let file = fixture::bayer_dng_with_as_shot(signal, [2, 1, 2]);
        let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
        for wb in [[2., 1., 2., 1.], [1.; 4]] {
            let developed = raw.develop_fixture(wb).unwrap();
            assert!(
                !developed.is_continuous(),
                "a wholly unclipped frame must not allocate a repaired float source"
            );
            let scale = if wb == [1.; 4] { 1. } else { 2. };
            let expected = DVec3::from_array(signal.map(|v| f64::from(v) / 65535.))
                * DVec3::new(wb[0], wb[1], wb[2]);
            assert!(
                (developed.pixel(32, 32).unwrap() * scale - expected)
                    .abs()
                    .max_element()
                    < 2. / 65535.
            );
        }
    }
}

#[test]
fn distant_clipping_does_not_change_colour_below_the_common_balanced_white() {
    // Every capture-balanced component is below common white, despite .995 sensor green.
    let signal = [32702, 65207, 32112];
    let file = fixture::bayer_dng_with_as_shot_and_clipped_corner(signal, [2, 1, 2]);
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    for wb in [[2., 1., 2., 1.], [1.; 4]] {
        let developed = raw.develop_fixture(wb).unwrap();
        let scale = if wb == [1.; 4] { 1. } else { 2. };
        let expected = DVec3::from_array(signal.map(|v| f64::from(v) / 65535.))
            * DVec3::new(wb[0], wb[1], wb[2]);
        assert!(
            (developed.pixel(48, 48).unwrap() * scale - expected)
                .abs()
                .max_element()
                < 4. / 65535.
        );
    }
}

#[test]
fn isolated_green_clipping_neither_allocates_floats_nor_changes_distant_bright_red() {
    // Only green reaches sensor white, where both other channels remain below
    // common balanced white. Farther away only red exceeds balanced white.
    let file = fixture::bayer_dng_with_as_shot_samples([2, 1, 2], |x, _| {
        let red = if x >= 40 { 55000 } else { 16000 };
        let green = if x < 12 { 65535 } else { 40000 };
        [red, green, 16000]
    });
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    let image = raw.develop_fixture([1.; 4]).unwrap();
    assert!(!image.is_continuous());
    assert_eq!(image.pixel_codes(6, 32).unwrap()[1], 65535);
    assert_eq!(image.pixel_codes(52, 32).unwrap()[0], 55000);
}

#[test]
fn local_repair_reaches_dht_clipping_deficits_in_both_wb_bases() {
    let file = fixture::bayer_dng_with_as_shot_samples([2, 1, 2], |x, y| {
        [if x == 32 && y == 32 { 56600 } else { 60000 }, 65535, 60000]
    });
    let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
    for wb in [[2., 1., 2., 1.], [1.; 4]] {
        let image = raw.develop_fixture(wb).unwrap();
        let scale = if wb == [1.; 4] { 1. } else { 2. };
        let sensor = image.pixel(32, 32).unwrap() * scale / DVec3::new(wb[0], wb[1], wb[2]);
        assert!(image.is_continuous());
        assert!(
            sensor.y > 1.1,
            "local repair must reach the DHT hole: {sensor:?}"
        );
    }
}

#[test]
fn bright_unclipped_primaries_do_not_acquire_pale_cores_in_a_clipped_frame() {
    for dominant in 0..3 {
        let mut signal = [0; 3];
        signal[dominant] = 58982;
        let file = fixture::bayer_dng_with_as_shot_and_clipped_corner(signal, [2, 1, 2]);
        let mut raw = RawFile::open_uncorrected(file.path()).unwrap();
        for wb in [[2., 1., 2., 1.], [1.; 4]] {
            let image = raw.develop_fixture(wb).unwrap();
            let colour = image.pixel(48, 48).unwrap();
            assert!(
                colour[dominant] > 0.25,
                "a black result is not colour preservation"
            );
            for c in 0..3 {
                if c != dominant {
                    assert!(
                        colour[c].abs() < 2. / 65535.,
                        "clipping elsewhere cannot turn a saturated primary pale: {colour:?}"
                    );
                }
            }
        }
    }
}
