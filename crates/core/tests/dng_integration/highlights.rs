use super::*;

const NEUTRAL: [(u32, u32); 3] = [(1, 2), (1, 1), (2, 3)];
const BALANCE: DVec3 = DVec3::new(2., 1., 1.5);

fn warp() -> Opcode {
    Opcode::warp(&[[0.98, 0.015, 0., 0., 0., 0.]], [0.5, 0.5])
}

fn develop(fixture: &Fixture, context: &Context, queue: &Queue) -> Vec<DVec3> {
    let file = fixture.write();
    let source = CapturedSource::open(file.path()).unwrap();
    assert_eq!(
        source.capture().header().corrections.reconstructed.len(),
        fixture.lists[2].len()
    );
    let pixels = originals(&source, context, queue);
    assert_eq!(
        pixels.len(),
        (source.area().width * source.area().height) as usize
    );
    pixels
        .into_iter()
        .map(|[r, g, b, _]| DVec3::new(r.into(), g.into(), b.into()))
        .collect()
}

#[test]
fn surviving_red_anchors_both_clipped_channels_through_warp_in_unbalanced_light() {
    let (context, queue) = gpu();
    let mut fixture = Fixture {
        signal: [3686, 4096, 4096],
        neutral: NEUTRAL,
        ..Default::default()
    };
    let expected = DVec3::splat(2. * 3686. / 4096.) / BALANCE;
    for warped in [false, true] {
        if warped {
            fixture.lists[2].push(warp());
        }
        for pixel in develop(&fixture, &context, &queue) {
            assert!(
                (pixel - expected).abs().max_element() < 2e-6,
                "warped={warped}: {pixel} vs {expected}"
            );
            assert!(pixel.y > 1. && pixel.z > 1.);
        }
    }
}

#[test]
fn blue_anchors_neutral_light_when_red_and_green_clip_first() {
    let (context, queue) = gpu();
    // At 2x neutral exposure blue is still measured. If it also clips,
    // the neutral floor retains its balanced level without extrapolating.
    for blue in [3277, 4096] {
        let fixture = Fixture {
            neutral: [(2, 3), (1, 1), (2, 5)],
            signal: [4096, 4096, blue],
            ..Default::default()
        };
        let expected = DVec3::splat(2.5 * f64::from(blue) / 4096.);
        for pixel in develop(&fixture, &context, &queue) {
            let balanced = pixel * DVec3::new(1.5, 1., 2.5);
            assert!((balanced - expected).abs().max_element() < 2e-6, "{pixel}");
        }
    }
}

#[test]
fn unclipped_nearwhite_colour_stays_measured_despite_distant_clipping() {
    let (context, queue) = gpu();
    for signal in [[1638, 2662, 1024], [3686, 3973, 3277], [3686, 4076, 3277]] {
        let expected = DVec3::from_array(signal.map(f64::from)) / 4096.;
        let mut fixture = Fixture {
            signal,
            neutral: NEUTRAL,
            ..Default::default()
        };
        for warped in [false, true] {
            if warped {
                fixture.lists[2].push(warp());
            }
            fixture.clipped_corner = false;
            for pixel in develop(&fixture, &context, &queue) {
                assert!(
                    (pixel - expected).abs().max_element() < 2e-6,
                    "unclipped colour must not be desaturated: {pixel}"
                );
            }
            fixture.clipped_corner = true;
            let file = fixture.write();
            let source = CapturedSource::open(file.path()).unwrap();
            let light = CameraReference::new(&source, &context, &queue).unwrap();
            let centre = light.sample([28, 28]).unwrap();
            assert!((centre - expected).abs().max_element() < 2e-6, "{centre}");
            let corner = light.sample([3, 5]).unwrap();
            assert!(corner.y > 1.5, "clipped corner was not repaired: {corner}");
        }
    }
}

#[test]
fn single_clipped_green_site_lifts_nearby_green_but_not_distant_green() {
    let (context, queue) = gpu();
    // The marker is at (26,27) relative to the active origin. Check measured
    // green sites on a diagonal through it, not interpolated green estimates.
    let file = Fixture {
        signal: [3072, 4080, 3840],
        neutral: NEUTRAL,
        marker: Some((32, 31, 4160)),
        ..Default::default()
    }
    .write();
    let source = CapturedSource::open(file.path()).unwrap();
    let light = CameraReference::new(&source, &context, &queue).unwrap();
    let peak = light.sample([26, 27]).unwrap().y;
    let adjacent = light.sample([27, 28]).unwrap().y;
    let distant = light.sample([28, 29]).unwrap().y;
    // In capture balance both surviving channels exceed 1.4; their opposed
    // estimate should lift a fully lost green above white, with a local taper.
    assert!((1.4..1.5).contains(&peak), "{peak}");
    assert!(1. < adjacent && adjacent < peak, "{adjacent} vs {peak}");
    assert_eq!(distant, 4080. / 4096.);
    assert_eq!(light.sample([26, 26]).unwrap().x, 3072. / 4096.);
    assert_eq!(light.sample([27, 27]).unwrap().z, 3840. / 4096.);
}

#[test]
fn gain_that_lowers_clipped_sites_below_nominal_white_does_not_hide_saturation() {
    let (context, queue) = gpu();
    let mut fixture = Fixture {
        signal: [3686, 4096, 4096],
        neutral: NEUTRAL,
        ..Default::default()
    };
    // Top half is unaffected. Below the step even the repaired values are below one.
    let mut gain = Opcode::gain(0.5, 1);
    gain.data[..4].copy_from_slice(&28u32.to_be_bytes());
    fixture.lists[1].push(gain);
    fixture.lists[2].push(warp());
    let file = fixture.write();
    let source = CapturedSource::open(file.path()).unwrap();
    let light = CameraReference::new(&source, &context, &queue).unwrap();
    let expected = DVec3::splat(2. * 3686. / 4096.) / BALANCE;
    for (y, gain) in [(12, 1.), (44, 0.5)] {
        let actual = light.sample([24, y]).unwrap();
        assert!(
            (actual - expected * gain).abs().max_element() < 2e-6,
            "{actual}"
        );
    }
}

#[test]
fn missing_capture_balance_leaves_clipped_colour_untreated() {
    let (context, queue) = gpu();
    let fixture = Fixture {
        signal: [3686, 4096, 4096],
        omit_neutral: true,
        ..Default::default()
    };
    let file = fixture.write();
    let header = capture::inspect(file.path()).unwrap();
    assert_eq!(header.colour.capture_balance(), None);
    let source = CapturedSource::open(file.path()).unwrap();
    assert!(source.info().transforms.as_shot.is_none());
    for pixel in originals(&source, &context, &queue) {
        let [r, g, b, _] = pixel.map(f64::from);
        let expected = DVec3::new(3686. / 4096., 1., 1.);
        assert!((DVec3::new(r, g, b) - expected).abs().max_element() < 2e-6);
    }
}

#[test]
fn spatial_white_evidence_is_corrected_before_interpolation_and_survives_two_warps() {
    let (context, queue) = gpu();
    // Only the red ramp stays below white throughout the sensor. Its balanced
    // level exceeds both other channels even where they record above nominal white.
    let mut fixture = Fixture {
        ramp: true,
        signal: [3686, 4096, 4096],
        neutral: NEUTRAL,
        ..Default::default()
    };
    fixture.lists[2] = vec![
        warp(),
        Opcode::warp(&[[0.99, 0.008, 0., 0., 0., 0.]], [0.45, 0.55]),
    ];
    let pixels = develop(&fixture, &context, &queue);
    let mut minimum = f64::INFINITY;
    let mut maximum = f64::NEG_INFINITY;
    for pixel in pixels {
        let balanced = pixel * BALANCE;
        minimum = minimum.min(balanced.x);
        maximum = maximum.max(balanced.x);
        assert!(balanced.min_element() > 1.5);
        assert!(
            balanced.max_element() - balanced.min_element() < 0.01,
            "coloured hole in the reconstructed highlight: {balanced}"
        );
    }
    assert!(
        maximum - minimum > 0.02,
        "the red ramp must survive reconstruction"
    );
}
