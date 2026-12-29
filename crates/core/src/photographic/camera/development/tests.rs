use super::*;
use crate::{
    dng_fixture::{Fixture, Opcode},
    evaluation::{CachePolicy, Context, Region},
};
use antitone_raw::capture::decode;

fn render(fixture: &Fixture, unit: [u32; 2]) -> Vec<[f32; 4]> {
    let file = fixture.write();
    let capture = Arc::new(decode(file.path()).unwrap());
    let mut op = Development::new(&capture).unwrap();
    // Sensor checks exercise all the way to the active edges, outside the
    // normal photographic frame of these fixtures.
    op.frame = op.active.finite().unwrap();
    op.unit = unit;
    read(op.image(sensor::source(FileKey::new(file.path()), capture).unwrap()))
}

fn read(value: Value) -> Vec<[f32; 4]> {
    let domain = value.domain();
    let bounds = domain.finite().unwrap();
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, CachePolicy::default());
    let query = context
        .request(
            value,
            Region {
                bounds,
                grid: domain.grid,
            },
            Tiling { tile: [83, 67] },
        )
        .unwrap();
    let mut pixels = vec![[f32::NAN; 4]; (bounds.width * bounds.height) as usize];
    context
        .read(
            &queue,
            &query,
            || false,
            |part, block| {
                for (row, values) in block.chunks_exact(part.width as usize).enumerate() {
                    let at = bounds.index([part.x, part.y + row as i32]);
                    pixels[at..at + values.len()].copy_from_slice(values);
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert!(pixels.iter().flatten().all(|v| v.is_finite()));
    pixels
}

fn develop_fixture(fixture: &Fixture, unit: [u32; 2]) -> (CellRegion, Vec<[f32; 4]>) {
    let file = fixture.write();
    let capture = Arc::new(decode(file.path()).unwrap());
    let mut op = Development::new(&capture).unwrap();
    op.unit = unit;
    let value = op.image(sensor::source(FileKey::new(file.path()), capture).unwrap());
    (value.domain().finite().unwrap(), read(value))
}

#[test]
fn bayer_ratio_guards_do_not_redefine_black_or_sub_floor_light() {
    // All codes are 64. A fractional black pedestal puts the positive case
    // below DHT's half-code guard even after scaling to nominal white.
    for numerator in [4096_u32, 4095, 4160] {
        let pedestal = numerator as f32 / 64.;
        let expected = (64. - pedestal) / (4160. - pedestal);
        let fixture = Fixture {
            signal: [0; 3],
            extra: vec![(
                50714,
                5,
                [numerator, 64]
                    .into_iter()
                    .flat_map(u32::to_le_bytes)
                    .collect(),
            )],
            ..Fixture::default()
        };
        let pixels = render(&fixture, [23, 19]);
        for (i, p) in pixels.iter().enumerate() {
            for &channel in &p[..3] {
                assert!(
                    (channel - expected).abs() <= expected.abs() * 1e-6,
                    "site {i}, pedestal {pedestal}: {p:?}, expected {expected}"
                );
            }
        }
    }
}

#[test]
fn odd_mosaic_windows_preserve_measurements_and_directions_across_unit_cuts() {
    let fixture = Fixture {
        side: 117,
        ramp: true,
        marker: Some((42, 38, 12)),
        clipped_corner: true,
        pattern: [2, 1, 1, 0],
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Fixture::default()
    };
    let frame = render(&fixture, [128; 2]);
    let tiled = render(&fixture, [37, 31]);
    for (i, (a, b)) in frame.iter().zip(tiled).enumerate() {
        let x = i % 109 + 6;
        let y = i / 109 + 4;
        assert_eq!(*a, b, "partition changed reconstruction at {x},{y}");
        if x < 18 && y < 18 {
            continue;
        }
        let c = fixture.pattern[2 * (y % 2) + x % 2] as usize;
        let signal = if (x, y) == (42, 38) {
            -52.
        } else {
            f32::from(fixture.signal[c]) + (4 * x + 2 * y) as f32
        };
        assert_eq!(a[c], signal / 4096., "measured channel at {x},{y}");
    }
}

#[cfg(feature = "project")]
fn sony(tags: Vec<crate::raw::sony_fixture::Entry>) -> Value {
    use crate::raw::sony_fixture::{self, Order};
    let file = sony_fixture::source(Order::Little, tags, false, false);
    let capture = Arc::new(decode(file.path()).unwrap());
    develop(FileKey::new(file.path()), capture).unwrap()
}

#[cfg(feature = "project")]
#[test]
fn shading_alone_preserves_sites_and_lateral_ca_moves_only_the_affected_channels() {
    use crate::raw::sony_fixture::Order::Little;
    let original = read(sony(vec![]));
    let shaded = read(sony(vec![(0x7032, 8, Little.signed(&[2, 8192, 8192]))]));
    for (p, q) in original.iter().zip(shaded) {
        for c in 0..3 {
            assert!((p[c] * 2_f32.sqrt() - q[c]).abs() < 3e-7);
        }
    }

    // Only blue contracts. At the left of the increasing ramp it must
    // sample brighter light; at the right it must sample darker light.
    let ca = read(sony(vec![(
        0x7035,
        8,
        Little.signed(&[4, 0, 0, -32768, -32768]),
    )]));
    let left = 8 * 64 + 8;
    let right = 55 * 64 + 55;
    assert_eq!(ca[left][..2], original[left][..2]);
    assert!(ca[left][2] > original[left][2]);
    assert!(ca[right][2] < original[right][2]);
}

#[cfg(feature = "project")]
#[test]
fn sony_shades_original_samples_before_cubic_reconstruction_inside_the_valid_frame() {
    let order = crate::raw::sony_fixture::Order::Little;
    let original = read(sony(vec![]));
    let corrected = sony(vec![
        (0x7032, 8, order.signed(&[2, 0, 8192])),
        (0x7037, 8, order.signed(&[2, 16384, 16384])),
    ]);
    let frame = corrected.domain().finite().unwrap();
    assert_eq!(frame, CellRegion::new([16, 16], [32, 32]));
    let pixels = read(corrected);
    // Doubling the distance to (31.5,31.5) gives half-integer sample
    // positions. Catmull-Rom then has the same four weights on both axes.
    let taps = |x: i32| {
        [-1., 9., 9., -1.]
            .into_iter()
            .enumerate()
            .map(move |(i, weight)| ((2 * x - 33 + i as i32).clamp(0, 63), weight / 16.))
    };
    for [x, y] in [[16, 16], [21, 17], [32, 32], [47, 47]] {
        let mut expected = glam::DVec3::ZERO;
        for (u, a) in taps(x) {
            for (v, b) in taps(y) {
                let r = (f64::from(u) - 31.5).hypot(f64::from(v) - 31.5) / 32_f64.hypot(32.);
                let attenuation = 1. + (r - 0.5).max(0.) * (0.5_f64.sqrt() - 1.);
                let [r, g, b_light, _] = original[(64 * v + u) as usize];
                expected +=
                    glam::DVec3::from_array([r, g, b_light].map(f64::from)) * (a * b / attenuation);
            }
        }
        let [r, g, b, _] = pixels[frame.index([x, y])];
        let got = glam::DVec3::from_array([r, g, b].map(f64::from));
        assert!(
            (got - expected).abs().max_element() < 5e-7,
            "{x},{y}: {got} vs {expected}"
        );
    }
}

#[test]
fn rectilinear_maps_each_channel_about_the_active_center_before_framing() {
    let mut fixture = Fixture {
        linear_rgb: true,
        ramp: true,
        // Raise black by 512 codes but keep the same 4096-code range.
        // The entire red ramp is below black and blue is above nominal white.
        signal: [0, 1536, 4608],
        extra: vec![
            (50714, 4, 576_u32.to_le_bytes().repeat(3)),
            (50717, 4, 4672_u32.to_le_bytes().repeat(3)),
        ],
        ..Fixture::default()
    };
    fixture.lists[2].push(Opcode::warp(
        &[
            [1., 0.02, 0., 0., 0.002, -0.003],
            [1., 0., 0., 0., 0., 0.],
            [1., -0.02, 0., 0., 0., 0.],
        ],
        [0.35, 0.65],
    ));
    let (frame, pixels) = develop_fixture(&fixture, [11, 13]);
    assert_eq!(frame, CellRegion::new([3, 5], [48, 46]));
    let (cx, cy) = (0.35 * 56., 0.65 * 56.);
    let radius = 0.65 * 56. * 2_f64.sqrt();
    for y in frame.y..frame.bottom() {
        for x in frame.x..frame.right() {
            let dx = (f64::from(x) - cx) / radius;
            let dy = (f64::from(y) - cy) / radius;
            let r2 = dx * dx + dy * dy;
            let red_x = 0.02 * r2 * dx - 0.003 * (r2 + 2. * dx * dx) + 0.004 * dx * dy;
            let red_y = 0.02 * r2 * dy + 0.002 * (r2 + 2. * dy * dy) - 0.006 * dx * dy;
            let shifts = [(red_x, red_y), (0., 0.), (-0.02 * r2 * dx, -0.02 * r2 * dy)];
            let pixel = pixels[frame.index([x, y])];
            for (c, (sx, sy)) in shifts.into_iter().enumerate() {
                // A cubic must reproduce this affine signal, including when its
                // support crosses the default crop and the result is above one.
                let ramp =
                    4. * (f64::from(x + 6) + radius * sx) + 2. * (f64::from(y + 4) + radius * sy);
                let expected = (f64::from(fixture.signal[c]) - 512. + ramp) / 4096.;
                assert!(
                    (f64::from(pixel[c]) - expected).abs() < 3e-7,
                    "{x},{y}: {pixel:?}"
                );
            }
        }
    }
}

#[test]
fn successive_warps_read_the_preceding_raster_in_list_order() {
    let mut fixture = Fixture {
        linear_rgb: true,
        ramp: true,
        ..Fixture::default()
    };
    fixture.lists[2] = vec![
        Opcode::warp(&[[0.5, 0., 0., 0., 0., 0.]], [0.25, 0.5]),
        Opcode::warp(&[[0.75, 0., 0., 0., 0., 0.]], [0.75, 0.5]),
    ];
    let (frame, pixels) = develop_fixture(&fixture, [17, 15]);
    // The second warp maps (10,28) to (18,28); the first then reads
    // (16,28), corresponding to the stored sample (22,32).
    let expected = fixture
        .signal
        .map(|v| (f32::from(v) + 4. * 22. + 2. * 32.) / 4096.);
    assert_eq!(pixels[frame.index([10, 28])][..3], expected);
}

#[test]
fn optical_support_includes_repair_and_demosaicing_across_odd_cuts() {
    let mut fixture = Fixture {
        side: 171,
        ramp: true,
        clipped_corner: true,
        marker: Some((85, 77, 5000)),
        ..Fixture::default()
    };
    fixture.lists[2].push(Opcode::warp(
        &[[1., -0.16, 0.02, 0., 0.003, -0.002]],
        [0.4, 0.45],
    ));
    let (_, whole) = develop_fixture(&fixture, [256; 2]);
    let (_, tiled) = develop_fixture(&fixture, [37, 39]);
    assert_eq!(whole, tiled);
    fixture.lists[2].clear();
    let (_, uncorrected) = develop_fixture(&fixture, [256; 2]);
    assert_ne!(whole[0], uncorrected[0]);
}

#[test]
fn linear_rgb_looks_up_response_and_skips_interpolation_and_repair() {
    let mut fixture = Fixture::lossless_linear_rgb();
    fixture.lists[1].push(Opcode::gain(2., 1));
    let frame = render(&fixture, [27, 21]);
    // The map targets R only. The table maps the stored codes to 1024, 2304 and 4096.
    for p in frame {
        assert_eq!(p, [1920. / 4096., 2240. / 4096., 4032. / 4096., 0.]);
    }
}

#[test]
fn corrections_use_stored_codes_then_active_light_and_preserve_headroom() {
    let mut fixture = Fixture {
        marker: Some((30, 28, 2000)),
        omit_neutral: true,
        ..Fixture::default()
    };
    fixture.lists[0] = vec![
        Opcode::gain(2., 0),
        Opcode::bad_pixels(4000, 1),
        Opcode::unknown(true),
    ];
    fixture.lists[1] = vec![Opcode::gain(2., 1), Opcode::gain(0.75, 1)];
    let frame = render(&fixture, [23, 19]);
    // Integer gain precedes marker comparison and black subtraction. The second
    // linear gain must see the first one's headroom, not a clamp to nominal white.
    for (i, p) in frame.iter().enumerate() {
        let c = fixture.pattern[(i / 56 % 2) * 2 + i % 2] as usize;
        let raw = f32::from(fixture.signal[c]) + 64.;
        assert_eq!(p[c], (2. * raw - 64.) * 1.5 / 4096.);
    }
}

#[test]
fn listed_cluster_excludes_defective_donors_across_unit_cuts() {
    let mut fixture = Fixture {
        marker: Some((30, 28, 2000)),
        ramp: true,
        ..Fixture::default()
    };
    fixture.lists[0].push(Opcode {
        id: 5,
        version: 0x01030000,
        flags: 0,
        data: [2_u32, 1, 1, 28, 30, 26, 28, 31, 35]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect(),
    });
    let pixels = render(&fixture, [24, 24]);
    // The point overlaps a 7×5 rectangle. Red donors four sites away
    // are eligible above, below and left, but not right: round(-16/3).
    let signal = 1024. + 4. * 30. + 2. * 28. - 5.;
    assert_eq!(pixels[24 * 56 + 24][0], signal / 4096.);
}

#[test]
fn recorded_gains_saturate_and_round_at_each_byte_operation() {
    let mut fixture = Fixture {
        bits: 8,
        signal: [66, 65, 16],
        extra: vec![(50717, 4, 192_u32.to_le_bytes().to_vec())],
        ..Fixture::default()
    };
    fixture.lists[0] = vec![Opcode::gain(2., 0), Opcode::gain(0.5, 0)];
    let pixels = render(&fixture, [56; 2]);
    // Red and green saturate at 255 (not white), then 127.5 rounds up.
    for (i, p) in pixels.iter().enumerate() {
        let c = fixture.pattern[(i / 56 % 2) * 2 + i % 2] as usize;
        assert_eq!(p[c], [0.5, 0.5, 0.125][c]);
    }
}

#[test]
fn additive_black_deltas_do_not_change_the_gain_from_site_to_site() {
    let mut columns = [0_i32; 56];
    columns[1] = -12;
    columns[12] = 24;
    let fixture = Fixture {
        extra: vec![
            (
                50713,
                3,
                [1_u16.to_le_bytes(), 2_u16.to_le_bytes()].concat(),
            ),
            (
                50714,
                3,
                [64_u16.to_le_bytes(), 96_u16.to_le_bytes()].concat(),
            ),
            (
                50715,
                10,
                columns
                    .into_iter()
                    .flat_map(|v| [v, 1])
                    .flat_map(i32::to_le_bytes)
                    .collect(),
            ),
        ],
        ..Fixture::default()
    };
    let pixels = render(&fixture, [23, 19]);
    // Peak black is 96, not 96 + 24: the positive offset is on an even column.
    for (i, p) in pixels.iter().enumerate() {
        let x = i % 56;
        let c = fixture.pattern[(i / 56 % 2) * 2 + x % 2] as usize;
        let light = f32::from(fixture.signal[c]) - (x % 2 * 32) as f32 - columns[x] as f32;
        assert!((p[c] - light / 4064.).abs() < 1e-7);
    }
}

#[test]
fn repair_distinguishes_recorded_saturation_from_bright_calibrated_light() {
    let mut fixture = Fixture {
        signal: [3072, 4096, 3072],
        neutral: [(1, 2), (1, 1), (1, 2)],
        ..Fixture::default()
    };
    fixture.lists[1].push(Opcode::gain(0.5, 1));
    let frame = render(&fixture, [25, 23]);
    // R/B at 3/8 imply 3/4 green in capture balance. Green actually
    // saturated before being attenuated, so the opposed estimate lifts it.
    for p in frame {
        assert!((p[1] - 0.75).abs() < 2e-5, "{p:?}");
        assert!((p[0] - 0.375).abs() < 2e-5 && (p[2] - 0.375).abs() < 2e-5);
    }
    fixture.signal[1] = 3500;
    fixture.lists[1] = vec![Opcode::gain(1.5, 1)];
    let frame = render(&fixture, [25, 23]);
    for p in frame {
        assert!((p[1] - 5250. / 4096.).abs() < 2e-5, "{p:?}");
    }
}
