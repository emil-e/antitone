use super::*;
use antitone::dng::{Cancellation, Header, Options, Source as SdkSource};

fn develop(signal: [u16; 3], warp: bool, wb: [f64; 3]) -> SdkSource {
    let mut fixture = Fixture {
        signal,
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Default::default()
    };
    if warp {
        fixture.lists[2].push(Opcode::warp(&[[0.98, 0.015, 0., 0., 0., 0.]], [0.5, 0.5]));
    }
    let file = fixture.write();
    let source = SdkSource::develop(
        file.path(),
        Options {
            max_pixels: 4096,
            white_balance: Some(wb),
        },
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(
        source.opcode_counts().0,
        [0, 0, u32::from(warp)],
        "warp controls must execute, not silently skip"
    );
    source
}

fn assert_same_worker_result(serial: &SdkSource, parallel: &SdkSource) {
    assert_eq!(parallel.header(), serial.header());
    assert_eq!(parallel.opcode_counts(), serial.opcode_counts());
    assert!(
        parallel
            .camera_rgb()
            .iter()
            .flat_map(|pixel| pixel.map(f32::to_bits))
            .eq(serial
                .camera_rgb()
                .iter()
                .flat_map(|pixel| pixel.map(f32::to_bits))),
        "worker budgets must preserve every completed camera bit"
    );
}

#[test]
fn clipped_camera_colour_is_repaired_before_warp_without_losing_headroom_in_either_wb_basis() {
    // Only red survives. With capture gains (2,1,1.5) its measured value
    // anchors both clipped channels, independent of the requested output WB.
    let neutral = 2. * 3686. / 4096.;
    for warp in [false, true] {
        for wb in [[2., 1., 1.5], [1.; 3]] {
            let source = develop([3686, 4096, 4096], warp, wb);
            let expected = [neutral * wb[0] / 2., neutral * wb[1], neutral * wb[2] / 1.5];
            let [w, h] = source.dimensions();
            assert_eq!(source.camera_rgb().len(), w as usize * h as usize);
            for pixel in source.camera_rgb() {
                for c in 0..3 {
                    assert!(
                        (f64::from(pixel[c]) - expected[c]).abs() < 2e-6,
                        "warp={warp}, WB={wb:?}: {pixel:?} vs {expected:?}"
                    );
                }
            }
            assert!(
                source.camera_rgb()[0][1] > 1.,
                "reconstructed overrange cannot be clipped by the warp or final output"
            );
        }
    }
}

#[test]
fn blue_anchors_neutral_light_when_red_and_green_clip_first() {
    // At 2x neutral exposure blue is still measured. When blue also clips,
    // the neutral convention keeps its 2.5x balanced level without extrapolating.
    for blue in [3277, 4096] {
        let file = Fixture {
            neutral: [(2, 3), (1, 1), (2, 5)],
            signal: [4096, 4096, blue],
            ..Default::default()
        }
        .write();
        let source = SdkSource::develop(
            file.path(),
            Options {
                max_pixels: 4096,
                white_balance: None,
            },
            &Cancellation::default(),
        )
        .unwrap();
        let expected = 2.5 * f32::from(blue) / 4096.;
        for pixel in source.camera_rgb() {
            assert!(pixel.iter().all(|v| (v - expected).abs() < 2e-6));
        }
    }
}

#[test]
fn unclipped_nearwhite_colour_keeps_its_sensor_values_and_output_balance() {
    // Include bright .995 colour without an original-frame clipping anchor.
    for signal in [[1638, 2662, 1024], [3686, 3973, 3277], [3686, 4076, 3277]] {
        for warp in [false, true] {
            for wb in [[2., 1., 1.5], [1.; 3]] {
                let source = develop(signal, warp, wb);
                for pixel in source.camera_rgb() {
                    for c in 0..3 {
                        let expected = f64::from(signal[c]) / 4096. * wb[c];
                        assert!(
                            (f64::from(pixel[c]) - expected).abs() < 2e-6,
                            "unclipped colour must not be desaturated: {pixel:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn single_clipped_channel_uses_local_density_without_touching_surviving_colour() {
    // One green photosite at white, with a uniform near-white green background.
    // The active origin is (6,4); bilinear interpolation cannot create another hit.
    let fixture = Fixture {
        signal: [3072, 4080, 3840],
        neutral: [(1, 2), (1, 1), (2, 3)],
        marker: Some((32, 31, 4160)),
        ..Default::default()
    };
    let file = fixture.write();
    let red = 3072. / 4096. * 2.;
    let blue = 3840. / 4096. * 1.5;
    let opposed = ((f64::cbrt(red) + f64::cbrt(blue)) / 2.).powi(3);
    let background = 4080. / 4096.;
    // A diagonal green site shares exactly one hit among nine samples.
    let weight = 1. - (1. - background) / (0.06 / 9.);
    for wb in [[2., 1., 1.5], [1.; 3]] {
        let source = SdkSource::develop(
            file.path(),
            Options {
                max_pixels: 4096,
                white_balance: Some(wb),
            },
            &Cancellation::default(),
        )
        .unwrap();
        let width = source.dimensions()[0] as usize;
        for (offset, green) in [
            (0, opposed),
            (1, background + weight * (opposed - background)),
            (2, background),
        ] {
            let p = source.camera_rgb()[(27 + offset) * width + 26 + offset];
            let sensor = DVec3::from_array(p.map(f64::from)) / DVec3::from_array(wb);
            let expected = DVec3::new(red / 2., green, blue / 1.5);
            assert!(
                (sensor - expected).abs().max_element() < 2e-6,
                "{offset}: {sensor:?}"
            );
        }
    }
}

#[test]
fn distant_clipping_does_not_change_below_white_samples_even_after_gain_correction() {
    for signal in [[3686, 4096, 3277], [2044, 4076, 2728]] {
        for warp in [false, true] {
            let mut fixture = Fixture {
                signal,
                clipped_corner: true,
                neutral: [(1, 2), (1, 1), (2, 3)],
                ..Default::default()
            };
            let depressed = signal[1] == 4096;
            let gain = if depressed { f64::from(0.995f32) } else { 1. };
            if depressed {
                // Green clips at the sensor white; a real list-2 gain then lowers
                // the foreground codes, leaving the corner as an exact white anchor.
                let mut opcode = Opcode::gain(0.995, 1);
                opcode.data[..4].copy_from_slice(&16u32.to_be_bytes());
                fixture.lists[1].push(opcode);
            }
            if warp {
                fixture.lists[2].push(Opcode::warp(&[[0.98, 0.015, 0., 0., 0., 0.]], [0.5, 0.5]));
            }
            let file = fixture.write();
            for wb in [[2., 1., 1.5], [1.; 3]] {
                let source = SdkSource::develop(
                    file.path(),
                    Options {
                        max_pixels: 4096,
                        white_balance: Some(wb),
                    },
                    &Cancellation::default(),
                )
                .unwrap();
                assert_eq!(
                    source.opcode_counts().0,
                    [0, u32::from(depressed), u32::from(warp)]
                );
                let [w, h] = source.dimensions();
                let pixel = source.camera_rgb()[((h / 2) * w + w / 2) as usize];
                let actual = DVec3::from_array(pixel.map(f64::from));
                let expected = DVec3::from_array(signal.map(|v| f64::from(v) / 4096.))
                    * gain
                    * DVec3::from_array(wb);
                // The SDK exposes the corrected RGB, not the original saturation
                // mask. A hit in a distant corner is not evidence for a local lift.
                assert!((actual - expected).abs().max_element() < 2e-6);
                let corner = source.camera_rgb()[(3 * w + 3) as usize];
                assert!(f64::from(corner[1]) / wb[1] > 1.5);
            }
        }
    }
}

#[test]
fn local_repair_reads_across_worker_boundaries_without_spreading_down_a_gain_map() {
    for top in [64u32, 127] {
        let mut fixture = Fixture {
            side: 1024,
            signal: [3686, 4096, 3277],
            neutral: [(1, 2), (1, 1), (2, 3)],
            ..Default::default()
        };
        let mut opcode = Opcode::gain(0.995, 1);
        // Stage-2 rows above the gain retain the real sensor-clipped green.
        // Row 64 starts a new processing band; row 127 splits an eight-worker run.
        opcode.data[..4].copy_from_slice(&top.to_be_bytes());
        opcode.data[8..12].copy_from_slice(&1016u32.to_be_bytes());
        opcode.data[12..16].copy_from_slice(&1016u32.to_be_bytes());
        fixture.lists[1].push(opcode);
        let file = fixture.write();
        for wb in [[2., 1., 1.5], [1.; 3]] {
            let options = Options {
                max_pixels: 1024 * 1024,
                white_balance: Some(wb),
            };
            let serial =
                SdkSource::develop_with_threads(file.path(), options, &Cancellation::default(), 1)
                    .unwrap();
            let source =
                SdkSource::develop_with_threads(file.path(), options, &Cancellation::default(), 8)
                    .unwrap();
            assert_same_worker_result(&serial, &source);
            assert_eq!(source.opcode_counts().0, [0, 1, 0]);
            let [w, h] = source.dimensions();
            assert_eq!([w, h], [1016; 2]);
            let pixel = |y: u32| {
                DVec3::from_array(source.camera_rgb()[(y * w + w / 2) as usize].map(f64::from))
            };
            // Select a measured green in the first gain-depressed row. Only
            // the preceding row supplies evidence for the partial repair.
            let x = w / 2 + (top + 1) % 2;
            let boundary = source.camera_rgb()[(top * w + x) as usize];
            let green = f64::from(boundary[1]) / wb[1];
            assert!((1.2..1.4).contains(&green), "partial lift: {green}");
            let interior = pixel(top + 2);
            assert!(
                (interior.y / wb[1] - 0.995).abs() < 2e-6,
                "a below-white region without local hits cannot borrow distant clipping"
            );
            for y in [top + 16, top + 65] {
                assert!(
                    (pixel(y) - interior).abs().max_element() < 2e-6,
                    "uniform input must not gain a worker seam: y={y}"
                );
            }
        }
    }
}

#[test]
fn active_repair_and_warp_headroom_match_across_worker_budgets() {
    let mut fixture = Fixture {
        side: 1031,
        ramp: true,
        signal: [3686, 4096, 4096],
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Default::default()
    };
    fixture.lists[2] = vec![
        Opcode::warp(&[[0.98, 0.015, 0., 0., 0., 0.]], [0.5, 0.5]),
        Opcode::warp(&[[0.99, 0.008, 0., 0., 0., 0.]], [0.45, 0.55]),
    ];
    let file = fixture.write();
    for wb in [[2., 1., 1.5], [1.; 3]] {
        let options = Options {
            max_pixels: 2_000_000,
            white_balance: Some(wb),
        };
        let serial =
            SdkSource::develop_with_threads(file.path(), options, &Cancellation::default(), 1)
                .unwrap();
        let parallel =
            SdkSource::develop_with_threads(file.path(), options, &Cancellation::default(), 8)
                .unwrap();
        assert_same_worker_result(&serial, &parallel);
        assert_eq!(parallel.opcode_counts().0, [0, 0, 2]);
        assert!(
            parallel.timings().sdk_workers > 1,
            "the large warped control must actually use SDK workers"
        );
        let [w, h] = parallel.dimensions();
        let centre = parallel.camera_rgb()[((h / 2) * w + w / 2) as usize];
        let green = f64::from(centre[1]) / wb[1];
        assert!(
            green > 1.1,
            "a no-op or clipped warp is not active parallel headroom coverage"
        );
    }
}

#[test]
fn missing_capture_balance_leaves_colour_untreated_independently_of_requested_wb() {
    let fixture = Fixture {
        signal: [3686, 4096, 4096],
        omit_neutral: true,
        ..Default::default()
    };
    let file = fixture.write();
    for wb in [[1.; 3], [2., 1., 1.5]] {
        let options = Options {
            max_pixels: 4096,
            white_balance: Some(wb),
        };
        let header = Header::read(file.path(), options, &Cancellation::default()).unwrap();
        assert_eq!(
            header.as_shot_wb, [0.; 3],
            "fixture must actually omit source colour evidence"
        );
        let source = SdkSource::develop(file.path(), options, &Cancellation::default()).unwrap();
        for pixel in source.camera_rgb() {
            for c in 0..3 {
                let expected = [3686. / 4096., 1., 1.][c] * wb[c];
                assert!(
                    (f64::from(pixel[c]) - expected).abs() < 2e-6,
                    "unknown repair basis cannot be invented from output WB"
                );
            }
        }
    }
}

#[test]
fn admitted_extreme_output_balance_still_loads_when_repair_exceeds_the_source_domain() {
    let fixture = Fixture {
        signal: [3686, 4096, 4096],
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Default::default()
    };
    let file = fixture.write();
    let options = Options {
        max_pixels: 4096,
        white_balance: Some([1., 256., 1.]),
    };
    Header::read(file.path(), options, &Cancellation::default()).unwrap();
    let source = SdkSource::develop(file.path(), options, &Cancellation::default()).unwrap();
    for pixel in source.camera_rgb() {
        assert_eq!(
            *pixel,
            [3686. / 4096., 256., 1.],
            "unsupported repair headroom must preserve the valid baseline rather than reject loading"
        );
    }
}

#[test]
fn spatial_white_evidence_is_corrected_before_interpolation_and_survives_two_warps() {
    let mut fixture = Fixture {
        side: 512,
        ramp: true,
        signal: [3686, 4096, 4096],
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Default::default()
    };
    fixture.lists[2] = vec![
        Opcode::warp(&[[0.98, 0.015, 0., 0., 0., 0.]], [0.5, 0.5]),
        Opcode::warp(&[[0.99, 0.008, 0., 0., 0., 0.]], [0.45, 0.55]),
    ];
    let file = fixture.write();
    let source = SdkSource::develop(
        file.path(),
        Options {
            max_pixels: 512 * 512,
            white_balance: None,
        },
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(source.opcode_counts().0, [0, 0, 2]);
    let [w, h] = source.dimensions();
    let mut minimum = f32::INFINITY;
    let mut maximum = f32::NEG_INFINITY;
    let mut maximum_chroma = 0_f32;
    for y in 8..h - 8 {
        for x in 8..w - 8 {
            let p = source.camera_rgb()[(y * w + x) as usize];
            minimum = minimum.min(p[0]);
            maximum = maximum.max(p[0]);
            maximum_chroma = maximum_chroma.max(
                p.into_iter().fold(f32::NEG_INFINITY, f32::max)
                    - p.into_iter().fold(f32::INFINITY, f32::min),
            );
        }
    }
    assert!(
        maximum - minimum > 0.02,
        "surviving red variation must distinguish this fixture from a constant plateau"
    );
    assert!(
        maximum_chroma < 0.01,
        "early repair must keep a neutral highlight through both spatial interpolations; late exact-white detection leaves large coloured holes: {maximum_chroma}"
    );
}

#[test]
fn repaired_development_is_immutable_after_its_native_transaction_and_file_are_gone() {
    let source = develop([3686, 4096, 4096], true, [1.; 3]);
    let expected = source.camera_rgb().to_vec();
    let source = Arc::new(source);
    let lease = source.clone();
    drop(source);
    std::thread::spawn(move || {
        assert_eq!(
            lease.camera_rgb(),
            expected,
            "completed source owns repaired floats after SDK workers/negative are gone"
        );
    })
    .join()
    .unwrap();
}
