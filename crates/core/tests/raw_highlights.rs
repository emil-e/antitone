#![cfg(all(feature = "raw", feature = "gpu"))]

use antitone::{
    evaluation::{CachePolicy, Context},
    gpu::{submission::Queue, test_device},
    scan::{CameraReference, CapturedSource},
};
use glam::DVec3;
use std::sync::OnceLock;

#[cfg(feature = "dng-sdk")]
#[path = "../../../tests/support/dng_fixture.rs"]
mod dng_fixture;
#[path = "../../../tests/support/raw_fixture.rs"]
mod fixture;
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;

fn camera(file: &fixture::FixturePath) -> CameraReference<'static> {
    static GPU: OnceLock<(Context, Queue)> = OnceLock::new();
    let (context, queue) = GPU.get_or_init(|| {
        let (device, queue) = test_device();
        (
            Context::new(&device, CachePolicy { generated_bytes: 0 }),
            queue,
        )
    });
    let scan = CapturedSource::open(file.path()).unwrap();
    CameraReference::new(&scan, context, queue).unwrap()
}

fn normalized(signal: [u16; 3]) -> DVec3 {
    DVec3::from_array(signal.map(f64::from)) / 65535.
}

#[test]
fn clipped_colour_recovers_floating_headroom_without_lowering_the_stronger_channel() {
    let file = fixture::bayer_dng_with_as_shot([58982, 65535, 65535], [2, 1, 2]);
    // Red and blue have equal capture gains, but only blue and green clip.
    // The stronger blue cannot be lowered to red; green takes the opposed
    // estimate from the surviving red and the recorded blue.
    let red = 58982. / 65535.;
    let green = ((f64::cbrt(2. * red) + 2_f64.cbrt()) / 2.).powi(3);
    let expected = DVec3::new(red, green, 1.);
    let value = camera(&file).sample([32, 32]).unwrap();
    // Allow f32 summation and cube root error, not another quantization to sensor codes.
    assert!(
        (value - expected).abs().max_element() < 5e-6,
        "{value:?} vs {expected:?}"
    );
    assert_eq!(camera(&file).sample([32, 32]).unwrap(), value);
}

#[test]
fn metadata_white_admits_repair_below_nominal_without_rescaling_the_source() {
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
    let image = camera(&file);
    let settled = image.sample([48, 48]).unwrap();
    let expected = DVec3::new(3904., 7904., 11904.) / 61439.;
    assert!(
        (settled - expected).abs().max_element() < 2e-6,
        "{settled:?}"
    );
    let lamp = image.sample([12, 12]).unwrap() * DVec3::new(2., 1., 2.);
    let anchor = 2. * (54000. - 4096.) / 61439.;
    assert!(
        (lamp - DVec3::splat(anchor)).abs().max_element() < 5e-6,
        "{lamp:?}"
    );
}

#[test]
fn metadata_white_comparison_uses_black_subtracted_codes_without_a_nominal_margin() {
    // black + 0.75 * (white - black) = 50175.25. Even a small shortfall
    // must not be interpreted as clipping when a measured limit is available.
    for black in [&[4096][..], &[4096; 4][..]] {
        for (signal, repair) in [
            (50000, false),
            (50160, false),
            // The SDK exposes the fraction; LibRaw reports an integer code.
            #[cfg(feature = "dng-sdk")]
            (50175, false),
            (50176, true),
            (50500, true),
        ] {
            let file = fixture::bayer_dng_with_linearity_limit(|_, _| [signal; 3], black);
            let actual = camera(&file).sample([32, 32]).unwrap();
            let level = f64::from(signal - 4096) / 61439.;
            let expected = if repair {
                DVec3::new(level, 2. * level, level)
            } else {
                DVec3::splat(level)
            };
            assert!(
                (actual - expected).abs().max_element() < 5e-6,
                "RAW code {signal}, black {black:?}: {actual:?}"
            );
        }
    }
}

#[cfg(feature = "dng-sdk")]
#[test]
fn fractional_response_limit_follows_the_black_at_each_site_without_changing_gain() {
    // All sites contain 64 + 3168. Each of the two pedestal steps raises the
    // 75% threshold by 64 codes, so only their intersection remains unclipped.
    let deltas = || {
        (0..56)
            .flat_map(|i| [if i < 28 { 0 } else { 256 }, 1])
            .flat_map(i32::to_le_bytes)
            .collect()
    };
    let file = dng_fixture::Fixture {
        signal: [3168; 3],
        neutral: [(1, 2), (1, 1), (1, 2)],
        extra: vec![
            (50715, 10, deltas()),
            (50716, 10, deltas()),
            (
                50734,
                5,
                [3_u32.to_le_bytes(), 4_u32.to_le_bytes()].concat(),
            ),
        ],
        ..Default::default()
    }
    .write();
    let image = camera(&file);
    for (point, pedestal) in [
        ([16, 16], 0.),
        ([16, 40], 256.),
        ([40, 16], 256.),
        ([40, 40], 512.),
    ] {
        let light = (3168. - pedestal) / (4096. - 512.);
        let green = if pedestal == 512. { light } else { 2. * light };
        let expected = DVec3::new(light, green, light);
        let actual = image.sample(point).unwrap();
        assert!(
            (actual - expected).abs().max_element() < 5e-6,
            "{point:?}: {actual:?} vs {expected:?}"
        );
    }
}

#[test]
fn nominal_white_uses_the_decoder_specific_clipping_margin() {
    let file = fixture::bayer_dng_with_as_shot([65505; 3], [2, 1, 2]);
    let value = camera(&file).sample([32, 32]).unwrap();
    // LibRaw's fallback permits camera clipping just below white; the SDK
    // supplies the full declared range unless a linearity limit is present.
    let gain = if cfg!(feature = "dng-sdk") { 1. } else { 2. };
    assert!((value.y - gain * 65505. / 65535.).abs() < 5e-6, "{value:?}");
}

#[test]
fn tied_capture_whites_anchor_on_red_despite_a_weaker_clipped_blue() {
    let file = fixture::bayer_dng_with_linearity_limit(|_, _| [60000, 60000, 51000], &[4096]);
    let expected = 2. * (60000. - 4096.) / (65535. - 4096.);
    let green = camera(&file).sample([32, 32]).unwrap().y;
    assert!((green - expected).abs() < 5e-6, "{green} vs {expected}");
}

#[cfg(not(feature = "dng-sdk"))]
#[test]
fn rejected_libraw_capture_balance_does_not_drive_repair() {
    let file = fixture::bayer_dng_with_as_shot([65535; 3], [256, 1, 2]);
    let header = antitone::raw::capture::inspect(file.path()).unwrap();
    assert!(header.colour.capture_balance().is_none());
    assert_eq!(camera(&file).sample([32, 32]).unwrap(), DVec3::ONE);
}

#[test]
fn unclipped_colours_remain_at_the_declared_sensor_levels() {
    let ordinary = fixture::bayer_dng();
    let actual = camera(&ordinary).sample([32, 32]).unwrap();
    assert!(
        (actual - normalized([8000, 16000, 24000]))
            .abs()
            .max_element()
            < 2e-6
    );
    for signal in [[58982, 63569, 52428], [58982, 65207, 52428]] {
        let file = fixture::bayer_dng_with_as_shot(signal, [2, 1, 2]);
        let actual = camera(&file).sample([32, 32]).unwrap();
        assert!(
            (actual - normalized(signal)).abs().max_element() < 2e-6,
            "{actual:?}"
        );
    }
}

#[test]
fn distant_clipping_does_not_change_colour_below_the_common_balanced_white() {
    let signal = [32702, 65207, 32112];
    let file = fixture::bayer_dng_with_as_shot_and_clipped_corner(signal, [2, 1, 2]);
    let image = camera(&file);
    assert!(image.sample([6, 6]).unwrap().y > 1.99);
    let value = image.sample([48, 48]).unwrap();
    assert!((value - normalized(signal)).abs().max_element() < 2e-6);
}

#[test]
fn isolated_green_clipping_does_not_change_distant_bright_red() {
    let file = fixture::bayer_dng_with_as_shot_samples([2, 1, 2], |x, _| {
        let red = if x >= 40 { 55000 } else { 16000 };
        let green = if x < 12 { 65535 } else { 40000 };
        [red, green, 16000]
    });
    let image = camera(&file);
    assert!((image.sample([6, 32]).unwrap().y - 1.).abs() < 2e-6);
    assert!((image.sample([52, 32]).unwrap().x - 55000. / 65535.).abs() < 2e-6);
}

#[test]
fn local_repair_reaches_dht_clipping_deficits() {
    let file = fixture::bayer_dng_with_as_shot_samples([2, 1, 2], |x, y| {
        [if x == 32 && y == 32 { 56600 } else { 60000 }, 65535, 60000]
    });
    let sensor = camera(&file).sample([32, 32]).unwrap();
    assert!(
        sensor.y > 1.1,
        "local repair must reach the DHT hole: {sensor:?}"
    );
}

#[test]
fn bright_unclipped_primaries_do_not_acquire_pale_cores_in_a_clipped_frame() {
    for dominant in 0..3 {
        let mut signal = [0; 3];
        signal[dominant] = 58982;
        let file = fixture::bayer_dng_with_as_shot_and_clipped_corner(signal, [2, 1, 2]);
        let colour = camera(&file).sample([48, 48]).unwrap();
        // DHT's half-code floor protects dark interpolated channels. A full
        // code would already be larger than that floor plus f32 rounding.
        assert!(
            (colour - normalized(signal)).abs().max_element() < 1. / 65535.,
            "clipping elsewhere cannot turn a saturated primary pale: {colour:?}"
        );
    }
}
