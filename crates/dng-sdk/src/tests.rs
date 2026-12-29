use super::*;
use std::sync::atomic::AtomicUsize;

use crate::Opcode as SensorOpcode;
use crate::dng_fixture as fixture;
use fixture::{Fixture, Opcode};

fn warp(plane: bool) -> Opcode {
    let mut coefficients = vec![[1., 0.02, 0., 0., 0.002, -0.003]];
    if plane {
        coefficients.extend([[1., 0., 0., 0., 0., 0.], [1., -0.02, 0., 0., 0., 0.]]);
    }
    Opcode::warp(&coefficients, [0.35, 0.65])
}

#[test]
fn packed_sensor_keeps_full_unrotated_mosaic_across_copy_strips() {
    let fixture = Fixture {
        side: 260,
        bits: 14,
        pattern: [2, 1, 1, 0],
        orientation: 6,
        marker: Some((0, 0, 16383)),
        ramp: true,
        ..Default::default()
    };
    let file = fixture.write();
    let cancel = Cancellation::default();
    let pixels = 260 * 260;
    assert!(matches!(
        decode(file.path(), pixels - 1, &cancel),
        Err(Error::Rejected(_))
    ));
    let decoded = decode(file.path(), pixels, &cancel).unwrap();
    drop(file);
    let header = decoded.header;
    assert_eq!(header.original_dimensions, [260, 260]);
    assert_eq!(header.active_origin, [6, 4]);
    assert_eq!(header.dimensions, [252, 252]);
    assert_eq!(header.default_crop, [3, 5, 244, 242]);
    assert_eq!(header.orientation, 6);
    assert_eq!(header.capture.cfa, [2, 1, 1, 0]);
    assert_eq!(header.capture.bits_per_sample, 14);
    let Samples::Mosaic(sites) = decoded.samples else {
        panic!("expected mosaic")
    };
    assert_eq!(sites.len(), pixels as usize);
    assert_eq!(sites[0], 16383);
    assert_eq!(sites[127 * 260 + 1], 64 + 1024 + 4 + 254);
    assert_eq!(sites[128 * 260], 64 + 2048 + 256);
    assert_eq!(sites[259 * 260 + 259], 64 + 1024 + 6 * 259);
}

#[test]
fn stored_linear_rgb_planes_are_not_linearized_or_clipped_to_declared_white() {
    let mut fixture = Fixture::lossless_linear_rgb();
    fixture.marker = Some((26, 24, 128));
    let mut gain = Opcode::gain(1., 1);
    // AreaSpec applies to G and B, but each point supplies a full RGB triplet.
    gain.data[16..24].copy_from_slice(&[1_u32.to_be_bytes(), 2_u32.to_be_bytes()].concat());
    gain.data.truncate(72);
    gain.data.extend(3_u32.to_be_bytes());
    gain.data
        .extend((1..=12).flat_map(|value| (value as f32).to_be_bytes()));
    fixture.lists[1].push(gain);
    fixture.extra.extend([
        (
            50714,
            3,
            [64_u16, 65, 66]
                .into_iter()
                .flat_map(u16::to_le_bytes)
                .collect(),
        ),
        (
            50717,
            4,
            [4150_u32, 4160, 4080]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect(),
        ),
    ]);
    let file = fixture.write();
    let cancel = Cancellation::default();
    let decoded = decode(file.path(), 4096, &cancel).unwrap();
    assert_eq!(decoded.header, inspect(file.path(), 4096, &cancel).unwrap());
    assert_eq!(decoded.header.capture.cfa, [0; 4]);
    let [SensorOpcode::GainMap(map)] = decoded.header.opcodes[1].as_slice() else {
        panic!("missing multi-plane gain map")
    };
    assert_eq!((map.plane, map.planes, map.map_planes), (1, 2, 3));
    assert_eq!(map.size, [2, 2]);
    assert_eq!(&map.values[6..9], &[7., 8., 9.]);
    let levels = decoded.header.levels;
    assert_eq!(levels.repeat, [1, 1]);
    assert_eq!(levels.black, [64., 65., 66.]);
    assert_eq!(levels.white, [4150., 4160., 4080.]);
    assert_eq!(levels.table.len(), 1024);
    assert_eq!(levels.table[128], 256);
    assert_eq!(levels.table[512], 4096);
    let Samples::CameraRgb(rgb) = decoded.samples else {
        panic!("expected interleaved LinearRaw")
    };
    assert_eq!(rgb.len(), 4096);
    assert_eq!(rgb[24 * 64 + 26], [128; 3]);
    assert_eq!(rgb[24 * 64 + 27], [256, 384, 512]);
}

#[test]
fn byte_samples_widen_without_stretching_or_applying_a_bayer_response_table() {
    let fixture = Fixture {
        bits: 8,
        signal: [0, 80, 191],
        extra: vec![(
            50712,
            3,
            (0..256_u16)
                .flat_map(|code| (code * 16).to_le_bytes())
                .collect(),
        )],
        ..Default::default()
    };
    let decoded = decode(fixture.write().path(), 4096, &Cancellation::default()).unwrap();
    let Samples::Mosaic(sites) = decoded.samples else {
        panic!("expected mosaic")
    };
    assert_eq!([sites[0], sites[1], sites[65]], [64, 144, 255]);
    assert_eq!(decoded.header.levels.table[255], 4080);
}

#[test]
fn linear_response_preserves_the_validated_fraction_without_changing_white() {
    let cancel = Cancellation::default();
    for (fraction, expected) in [
        (None, 1.),
        (Some((1_u32, 2_u32)), 0.5),
        (Some((3073, 4096)), 3073. / 4096.),
        (Some((1, 1)), 1.),
        (Some((1, 3)), 1.),
        (Some((5, 4)), 1.),
    ] {
        let mut fixture = Fixture::default();
        if let Some((n, d)) = fraction {
            fixture
                .extra
                .push((50734, 5, [n.to_le_bytes(), d.to_le_bytes()].concat()));
        }
        let file = fixture.write();
        let levels = inspect(file.path(), 4096, &cancel).unwrap().levels;
        assert_eq!(levels.linear_response_limit, expected, "{fraction:?}");
        assert_eq!(levels.white, [4160.]);
        assert_eq!(
            decode(file.path(), 4096, &cancel).unwrap().header.levels,
            levels
        );
    }
}

#[test]
fn signed_black_deltas_preserve_precision_and_validate_extrema_by_tile_phase() {
    let signed = |terms: &[(i32, i32)]| -> Vec<u8> {
        terms
            .iter()
            .flat_map(|&(n, d)| [n, d])
            .flat_map(i32::to_le_bytes)
            .collect()
    };
    let mut columns = [(0, 1); 56];
    columns[1] = (-250, 1);
    columns[12] = (4094, 1);
    let mut rows = [(0, 1); 56];
    rows[3] = (1, 3);
    rows[55] = (1, 1);
    let mut fixture = Fixture {
        extra: vec![
            (50713, 3, [2_u16.to_le_bytes(); 2].concat()),
            (
                50714,
                3,
                [63_u16, 200, 64, 201]
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect(),
            ),
            (50715, 10, signed(&columns)),
            (50716, 10, signed(&rows)),
        ],
        ..Default::default()
    };
    let cancel = Cancellation::default();
    let levels = decode(fixture.write().path(), 4096, &cancel)
        .unwrap()
        .header
        .levels;
    assert_eq!(levels.repeat, [2, 2]);
    assert_eq!(levels.black, [63., 200., 64., 201.]);
    assert_eq!(levels.delta_h[1], -250.);
    assert_eq!(levels.delta_h[12], 4094.);
    assert_eq!(levels.delta_v[3], 1. / 3.);
    assert_eq!(levels.delta_v[55], 1.);
    // The highest base level is in a different column phase. At (12, 55),
    // increasing only the column term makes effective black reach white.
    columns[12] = (4095, 1);
    fixture.extra[2].2 = signed(&columns);
    let file = fixture.write();
    assert!(matches!(
        inspect(file.path(), 4096, &cancel),
        Err(Error::Rejected(_))
    ));
    assert!(matches!(
        decode(file.path(), 4096, &cancel),
        Err(Error::Rejected(_))
    ));
}

#[test]
fn sensor_preserves_ordered_defects_gain_grids_and_warps_without_applying_them() {
    let mut fixture = Fixture {
        marker: Some((31, 27, 1000)),
        ..Default::default()
    };
    let bad_list = Opcode {
        id: 5,
        version: 0x01030000,
        flags: 0,
        data: [2_u32, 1, 1, 27, 31, 5, 4, 7, 8]
            .into_iter()
            .flat_map(u32::to_be_bytes)
            .collect(),
    };
    fixture.lists[0] = vec![Opcode::bad_pixels(1000, 2), Opcode::gain(2., 0), bad_list];
    let mut gain = Opcode::gain(1., 1);
    gain.data = [1_u32, 2, 51, 52, 0, 1, 2, 3, 2, 2]
        .into_iter()
        .flat_map(u32::to_be_bytes)
        .chain(
            [0.75_f64, 0.5, 0.125, 0.25]
                .into_iter()
                .flat_map(f64::to_be_bytes),
        )
        .chain(1_u32.to_be_bytes())
        .chain([1_f32, 2., 3., 4.].into_iter().flat_map(f32::to_be_bytes))
        .collect();
    fixture.lists[1] = vec![gain, Opcode::unknown(true), Opcode::gain(0.5, 1)];
    fixture.lists[2] = vec![warp(true), warp(false)];
    let file = fixture.write();
    let cancel = Cancellation::default();
    let decoded = decode(file.path(), 4096, &cancel).unwrap();
    assert_eq!(decoded.header, inspect(file.path(), 4096, &cancel).unwrap());
    let Samples::Mosaic(sites) = decoded.samples else {
        panic!("expected mosaic")
    };
    assert_eq!(sites[27 * 64 + 31], 1000);
    assert_eq!(sites[28 * 64 + 32], 1088);
    let [first, second, third] = decoded.header.opcodes;
    let [
        SensorOpcode::BadPixel {
            marker: 1000,
            phase: 2,
        },
        SensorOpcode::GainMap(recorded),
        list,
    ] = first.as_slice()
    else {
        panic!("missing recorded corrections: {first:?}")
    };
    assert_eq!(recorded.area, [0, 0, 64, 64]);
    assert_eq!(
        list,
        &SensorOpcode::BadPixels {
            phase: 2,
            points: vec![[31, 27]],
            rectangles: vec![[4, 5, 8, 7]],
        }
    );
    let [SensorOpcode::GainMap(grid), SensorOpcode::GainMap(last)] = second.as_slice() else {
        panic!("missing linear corrections: {second:?}")
    };
    assert_eq!(grid.area, [2, 1, 52, 51]);
    assert_eq!(grid.pitch, [3, 2]);
    assert_eq!(grid.spacing, [0.5, 0.75]);
    assert_eq!(grid.origin, [0.25, 0.125]);
    assert_eq!(grid.values, [1., 2., 3., 4.]);
    assert_eq!(last.values, [0.5; 4]);
    let [SensorOpcode::Warp(rgb), SensorOpcode::Warp(shared)] = third.as_slice() else {
        panic!("missing warps: {third:?}")
    };
    assert_eq!(rgb.center, [0.35, 0.65]);
    assert_eq!(rgb.coefficients[2], [1., -0.02, 0., 0., 0., 0.]);
    assert_eq!(shared.coefficients, [[1., 0.02, 0., 0., 0.002, -0.003]; 3]);

    // Extending the bad rectangle past the file raster must fail before publication.
    fixture.lists[0][2].data[32..].copy_from_slice(&65_u32.to_be_bytes());
    assert!(matches!(
        inspect(fixture.write().path(), 4096, &cancel),
        Err(Error::Rejected(_))
    ));
}

#[test]
fn overhanging_gain_maps_intersect_the_stage_without_shifting_their_pitch_phase() {
    let mut fixture = Fixture::default();
    let map = |area: [i32; 4], plane: u32| {
        let mut gain = Opcode::gain(1., 1);
        let spec: Vec<_> = area
            .into_iter()
            .flat_map(i32::to_be_bytes)
            .chain([plane, 3, 2, 3].into_iter().flat_map(u32::to_be_bytes))
            .collect();
        gain.data[..spec.len()].copy_from_slice(&spec);
        gain
    };
    fixture.lists[1] = vec![
        map([56, 56, 60, 60], 0),
        map([-1, -2, 59, 62], 0),
        map([0, 0, 56, 56], 1),
    ];
    let cancel = Cancellation::default();
    let header = inspect(fixture.write().path(), 4096, &cancel).unwrap();
    let [SensorOpcode::GainMap(grid)] = header.opcodes[1].as_slice() else {
        panic!("expected only one gain map intersecting the mosaic")
    };
    assert_eq!(grid.area, [1, 1, 56, 56]);
    assert_eq!(grid.pitch, [3, 2]);
    assert_eq!(grid.planes, 1);

    // A wrapping plane interval isn't a legal overhang.
    fixture.lists[1] = vec![map([0, 0, 56, 56], u32::MAX)];
    assert!(matches!(
        inspect(fixture.write().path(), 4096, &cancel),
        Err(Error::Rejected(_))
    ));
}

#[test]
fn as_shot_changes_neither_stored_samples_nor_the_scanner_basis() {
    let token = Cancellation::default();
    let plain = decode(Fixture::default().write().path(), 4096, &token).unwrap();
    let file = Fixture {
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Default::default()
    }
    .write();
    let decoded = decode(file.path(), 4096, &token).unwrap();
    drop(file);
    // The Rust buffers and profile must outlive both the file and the SDK transaction.
    std::thread::spawn(move || {
        assert_eq!(decoded.samples, plain.samples);
        let a = decoded.header.profile;
        let b = plain.header.profile;
        assert_eq!(a.unity_to_xyz_d50, b.unity_to_xyz_d50);
        assert_eq!(a.daylight_to_xyz_d50, b.daylight_to_xyz_d50);
        assert_eq!(a.as_shot.unwrap().gains, [2., 1., 1.5]);
        assert_ne!(a.as_shot, b.as_shot);
    })
    .join()
    .unwrap();
}

#[test]
fn camera_local_capture_time_is_available_even_for_an_unsupported_sensor_instruction() {
    let time = *b"2020:03:04 05:06:07\0";
    let mut fixture = Fixture {
        date_time_original: Some(time),
        ..Default::default()
    };
    let cancel = Cancellation::default();
    let file = fixture.write();
    assert_eq!(
        inspect(file.path(), 4096, &cancel)
            .unwrap()
            .capture
            .capture_time,
        time
    );
    assert_eq!(
        decode(file.path(), 4096, &cancel)
            .unwrap()
            .header
            .capture
            .capture_time,
        time
    );
    fixture.lists[0].push(Opcode::unknown(false));
    let unsupported = fixture.write();
    assert!(matches!(
        inspect(unsupported.path(), 4096, &cancel),
        Err(Error::Rejected(_))
    ));
    assert_eq!(read_capture_time(unsupported.path()).unwrap(), time[..19]);
}

#[test]
fn preview_keeps_its_own_orientation_and_encoded_jpeg_payload() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw");
    let path = root.join("preview.dng");
    let preview = Preview::read(&path, 256).unwrap().unwrap();
    assert_eq!(preview.dimensions, [16, 8]);
    assert_eq!(preview.orientation, Some(6));
    assert_eq!(preview.color_space, 1);
    assert_eq!(preview.bits, 0);
    assert!(preview.data.starts_with(&[0xff, 0xd8]));
    assert!(preview.data.ends_with(&[0xff, 0xd9]));
    let header = inspect(&path, 256 * 192, &Cancellation::default()).unwrap();
    assert_eq!(header.orientation, 1);
    assert!(
        Preview::read(&root.join("patches.dng"), 256)
            .unwrap()
            .is_none()
    );
}

#[test]
fn linear_rgb_rejects_required_bayer_bad_pixel_instructions() {
    let mut fixture = Fixture::lossless_linear_rgb();
    fixture.lists[0].push(Opcode::bad_pixels(0, 0));
    let file = fixture.write();
    let cancel = Cancellation::default();
    let Err(Error::Rejected(reason)) = inspect(file.path(), 4096, &cancel) else {
        panic!("a Bayer opcode must not be used on three-plane LinearRaw");
    };
    assert!(
        reason.contains("Unsupported required DNG opcode 4"),
        "{reason}"
    );
}

#[test]
fn bad_pixel_marker_and_phase_reject_instead_of_sdk_integer_truncation() {
    for (constant, phase) in [(65536, 2), (0, 4)] {
        let mut fixture = Fixture::default();
        fixture.lists[0].push(Opcode::bad_pixels(constant, phase));
        let file = fixture.write();
        let cancel = Cancellation::default();
        assert!(matches!(
            inspect(file.path(), 4096, &cancel),
            Err(Error::Rejected(_))
        ));
        assert!(matches!(
            decode(file.path(), 4096, &cancel),
            Err(Error::Rejected(_))
        ));
    }
}

#[test]
fn inspection_matches_decoded_facts_without_reading_sensor_payload() {
    let mut fixture = Fixture::default();
    fixture.lists[1].push(Opcode::gain(2., 1));
    fixture.lists[2].push(warp(true));
    let file = fixture.write();
    let cancel = Cancellation::default();
    let sensor = inspect(file.path(), 4096, &cancel).unwrap();
    assert_eq!(decode(file.path(), 4096, &cancel).unwrap().header, sensor);

    let mut bytes = std::fs::read(file.path()).unwrap();
    bytes.truncate(bytes.len() - 64 * 64 * 2);
    std::fs::write(file.path(), bytes).unwrap();
    assert_eq!(inspect(file.path(), 4096, &cancel).unwrap(), sensor);
    assert!(matches!(
        decode(file.path(), 4096, &cancel),
        Err(Error::Rejected(_))
    ));
}

#[test]
fn optional_instructions_skip_but_required_or_future_instructions_never_fall_back() {
    let cancel = Cancellation::default();
    let base = decode(Fixture::default().write().path(), 4096, &cancel).unwrap();
    for future in [false, true] {
        for optional in [false, true] {
            let mut fixture = Fixture::default();
            let mut opcode = if future {
                Opcode::gain(2., 1)
            } else {
                Opcode::unknown(optional)
            };
            opcode.flags = u32::from(optional);
            if future {
                opcode.version = 0x09000000;
            }
            fixture.lists[1].push(opcode);
            let file = fixture.write();
            let header = inspect(file.path(), 4096, &cancel);
            let captured = decode(file.path(), 4096, &cancel);
            if optional {
                assert_eq!(header.unwrap(), base.header);
                let decoded = captured.unwrap();
                assert_eq!(decoded.header, base.header);
                assert_eq!(decoded.samples, base.samples);
            } else {
                assert!(matches!(header, Err(Error::Rejected(_))));
                assert!(matches!(captured, Err(Error::Rejected(_))));
            }
        }
    }
    // A recognized instruction in an unsupported stage is not a supported instruction.
    let mut fixture = Fixture::default();
    fixture.lists[2].push(Opcode::gain(2., 2));
    let file = fixture.write();
    assert!(matches!(
        inspect(file.path(), 4096, &cancel),
        Err(Error::Rejected(_))
    ));
    assert!(matches!(
        decode(file.path(), 4096, &cancel),
        Err(Error::Rejected(_))
    ));
}

#[test]
fn admission_rejects_unsupported_sensor_formats_and_invalid_pixel_bounds() {
    let file = Fixture::default().write();
    let cancel = Cancellation::default();
    for bound in [0, 4095] {
        assert!(matches!(
            inspect(file.path(), bound, &cancel),
            Err(Error::Rejected(_))
        ));
        assert!(matches!(
            decode(file.path(), bound, &cancel),
            Err(Error::Rejected(_))
        ));
    }
    for extra in [
        (258, 3, 32u16.to_le_bytes().to_vec()),
        (339, 3, 3u16.to_le_bytes().to_vec()),
        (33422, 1, vec![0, 0, 1, 2]),
    ] {
        let fixture = Fixture {
            extra: vec![extra],
            ..Default::default()
        };
        let file = fixture.write();
        assert!(matches!(
            inspect(file.path(), 4096, &cancel),
            Err(Error::Rejected(_))
        ));
        assert!(matches!(
            decode(file.path(), 4096, &cancel),
            Err(Error::Rejected(_))
        ));
    }
}

#[test]
fn cancellation_after_sensor_allocation_aborts_the_copy_and_releases_the_transaction() {
    struct Destination {
        cancel: Cancellation,
        sites: [u16; 4096],
    }
    extern "C" fn allocate(context: *mut c_void, pixels: usize, planes: u32) -> *mut u16 {
        // The synchronous call owns this exclusive borrow until it returns.
        let destination = unsafe { &mut *context.cast::<Destination>() };
        if planes != 1 || pixels != destination.sites.len() {
            return std::ptr::null_mut();
        }
        destination.cancel.cancel();
        destination.sites.as_mut_ptr()
    }

    let file = Fixture::default().write();
    let mut destination = Destination {
        cancel: Cancellation::default(),
        sites: [0; 4096],
    };
    let (path, mut native) = native_request(file.path(), 4096, &destination.cancel).unwrap();
    native.allocate_samples = Some(allocate);
    native.sample_context = std::ptr::from_mut(&mut destination).cast();
    assert!(matches!(
        NativeAllocation::call(&path, &native, Operation::Decode),
        Err(Error::Cancelled)
    ));
    assert!(destination.cancel.0.load(Ordering::Relaxed));
    assert!(destination.sites.iter().all(|&code| code == 0));
    decode(file.path(), 4096, &Cancellation::default()).unwrap();
}

#[test]
fn cancellation_during_copy_stops_before_the_next_strip_and_releases_the_sdk_job() {
    struct Destination {
        checks: AtomicUsize,
        allocated: AtomicBool,
        sites: Vec<u16>,
    }

    extern "C" fn allocate(context: *mut c_void, pixels: usize, planes: u32) -> *mut u16 {
        let destination = unsafe { &mut *context.cast::<Destination>() };
        if planes != 1 || pixels != destination.sites.len() {
            return std::ptr::null_mut();
        }
        destination.allocated.store(true, Ordering::Relaxed);
        destination.sites.as_mut_ptr()
    }

    extern "C" fn stop(context: *const c_void) -> c_int {
        let destination = unsafe { &*context.cast::<Destination>() };
        c_int::from(
            destination.allocated.load(Ordering::Relaxed)
                && destination.checks.fetch_add(1, Ordering::Relaxed) > 0,
        )
    }

    let file = Fixture {
        side: 260,
        ..Default::default()
    }
    .write();
    let pixels = 260 * 260;
    let mut destination = Destination {
        checks: AtomicUsize::new(0),
        allocated: AtomicBool::new(false),
        sites: vec![0; pixels as usize],
    };
    let token = Cancellation::default();
    let (path, mut native) = native_request(file.path(), pixels, &token).unwrap();
    native.allocate_samples = Some(allocate);
    native.sample_context = std::ptr::from_mut(&mut destination).cast();
    native.cancelled = stop;
    native.cancel_context = native.sample_context;
    assert!(matches!(
        NativeAllocation::call(&path, &native, Operation::Decode),
        Err(Error::Cancelled)
    ));
    // Observe real partial work inside the unpublished buffer.
    assert_eq!(destination.sites[0], 1088);
    assert_eq!(destination.sites.last(), Some(&0));
    let complete = decode(file.path(), pixels, &token).unwrap();
    let Samples::Mosaic(sites) = complete.samples else {
        panic!("expected mosaic")
    };
    assert_eq!(sites.last(), Some(&2112));
}

#[test]
fn pre_cancelled_requests_stop_before_inspection_or_decode() {
    let file = Fixture::default().write();
    let token = Cancellation::default();
    token.cancel();
    assert!(matches!(
        decode(file.path(), 4096, &token),
        Err(Error::Cancelled)
    ));
    assert!(matches!(
        inspect(file.path(), 4096, &token),
        Err(Error::Cancelled)
    ));
}
