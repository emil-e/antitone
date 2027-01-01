use super::*;
use crate::{capture, fixture_path::FixturePath};

// Authored v2 scanner profile: linear 2x2x2 LUT, shared by all intents.
// The RGB -> XYZ cross-talk makes a transposed inverse observable.
fn profile() -> Vec<u8> {
    let mut bytes = vec![0; 180];
    bytes[8] = 2;
    bytes[12..24].copy_from_slice(b"scnrRGB XYZ ");
    bytes[36..40].copy_from_slice(b"acsp");
    bytes[128..132].copy_from_slice(&4_u32.to_be_bytes());
    let name = b"SF_T (TestScan 1234)\0";
    bytes.extend(b"desc\0\0\0\0");
    bytes.extend((name.len() as u32).to_be_bytes());
    bytes.extend(name);
    bytes.resize(300, 0);
    bytes.extend(b"mft2\0\0\0\0\x03\x03\x02\0");
    for i in 0..9 {
        bytes.extend((if i % 4 == 0 { 65536_u32 } else { 0 }).to_be_bytes());
    }
    bytes.extend([0, 2, 0, 2]);
    let linear = [0, 0, 255, 255].repeat(3);
    bytes.extend(&linear);
    for corner in 0..8 {
        let r = f64::from(corner >> 2);
        let g = f64::from((corner >> 1) & 1);
        let b = f64::from(corner & 1);
        for xyz in [0.9642 * (0.75 * r + 0.25 * g), g, 0.8249 * b] {
            bytes.extend(((xyz * 32768.).round() as u16).to_be_bytes());
        }
    }
    bytes.extend(&linear);
    let len = bytes.len() as u32;
    bytes[..4].copy_from_slice(&len.to_be_bytes());
    for (i, sig) in [b"desc", b"A2B0", b"A2B1", b"A2B2"].into_iter().enumerate() {
        let p = 132 + 12 * i;
        let (offset, size) = if i == 0 {
            (180_u32, 120)
        } else {
            (300, len - 300)
        };
        bytes[p..p + 4].copy_from_slice(sig);
        bytes[p + 4..p + 8].copy_from_slice(&offset.to_be_bytes());
        bytes[p + 8..p + 12].copy_from_slice(&size.to_be_bytes());
    }
    bytes
}

type Entry = (u16, u16, Vec<u8>);

fn image(bytes: &mut Vec<u8>, raw: bool, depth: u16, mut extra: Vec<Entry>, next: u32) -> u32 {
    let short = |n: u16| n.to_le_bytes().to_vec();
    let long = |n: u32| n.to_le_bytes().to_vec();
    let side = if raw { 64 } else { 16 };
    let length = side * side * 3 * u32::from(depth / 8);
    extra.extend([
        (254, 4, long(u32::from(!raw))),
        (256, 4, long(side)),
        (257, 4, long(side)),
        (258, 3, short(depth).repeat(3)),
        (259, 3, short(1)),
        (262, 3, short(if raw { 34892 } else { 2 })),
        (273, 4, long(bytes.len() as u32)),
        (277, 3, short(3)),
        (278, 4, long(side)),
        (279, 4, long(length)),
        (284, 3, short(1)),
    ]);
    bytes.resize(bytes.len() + length as usize, 0);
    extra.retain(|(_, _, bytes)| !bytes.is_empty());
    extra.sort_by_key(|e| e.0);
    let mut directory = short(extra.len() as u16);
    for (tag, kind, mut data) in extra {
        let unit = match kind {
            3 => 2,
            4 => 4,
            5 | 10 => 8,
            _ => 1,
        };
        directory.extend(short(tag));
        directory.extend(short(kind));
        directory.extend(long(data.len() as u32 / unit));
        if data.len() > 4 {
            directory.extend(long(bytes.len() as u32));
            bytes.extend(data);
            bytes.resize(bytes.len().next_multiple_of(2), 0);
        } else {
            data.resize(4, 0);
            directory.extend(data);
        }
    }
    let position = bytes.len() as u32;
    bytes.extend(directory);
    bytes.extend(long(next));
    position
}

fn scanner(software: &str, first: Vec<u8>, second: Option<Vec<u8>>) -> Acquisition {
    let mut bytes = b"II*\0\0\0\0\0".to_vec();
    let raw = image(&mut bytes, true, 16, vec![], 0);
    let next = second.map_or(0, |icc| {
        image(&mut bytes, false, 16, vec![(34675, 7, icc)], 0)
    });
    let matrix = SRGB
        .into_iter()
        .flat_map(|x| [(x * 1e7).round() as i32, 10_000_000])
        .flat_map(i32::to_le_bytes)
        .collect();
    let root = image(
        &mut bytes,
        false,
        16,
        vec![
            (271, 2, b"Example\0".to_vec()),
            (272, 2, b"TestScan 1234\0".to_vec()),
            (274, 3, 1_u16.to_le_bytes().to_vec()),
            (305, 2, format!("{software}\0").into_bytes()),
            (330, 4, raw.to_le_bytes().to_vec()),
            (34675, 7, first),
            (50706, 1, vec![1, 4, 0, 0]),
            (50708, 2, b"Example TestScan 1234\0".to_vec()),
            (50721, 10, matrix),
            (
                50729,
                5,
                [3127_i32, 10000, 3290, 10000]
                    .into_iter()
                    .flat_map(i32::to_le_bytes)
                    .collect(),
            ),
        ],
        next,
    );
    bytes[4..8].copy_from_slice(&root.to_le_bytes());
    let file = FixturePath::write("authored.dng", &bytes);
    let inspected = capture::inspect(file.path()).unwrap().acquisition;
    let decoded = capture::decode(file.path()).unwrap();
    assert_eq!(inspected, decoded.header().acquisition);
    assert_eq!(inspected.matrix, MatrixEvidence::Generic);
    inspected
}

#[test]
fn agreement_across_reduced_ifds_yields_one_normalized_inverse_response() {
    for second in [None, Some(profile())] {
        let result = scanner("SilverFast 8.8", profile(), second);
        let icc = result.icc.unwrap();
        assert_eq!(icc.source, IccSource::SilverFastPreview);
        let expected =
            DMat3::from_cols(DVec3::new(4. / 3., -1. / 3., 0.), DVec3::Y, DVec3::Z).transpose();
        assert!(icc.slopes.abs_diff_eq(expected, 0.005), "{:?}", icc.slopes);
        assert!((icc.slopes * DVec3::ONE).abs_diff_eq(DVec3::ONE, 1e-12));
    }
}

#[test]
fn a_preview_alone_or_bad_optional_profile_never_claims_the_raw_or_breaks_decode() {
    assert!(scanner("Another writer", profile(), None).icc.is_none());
    let mut other = profile();
    other[204] = b'Z';
    assert!(scanner("SilverFast 8.8", other.clone(), None).icc.is_none());
    assert!(
        scanner("SilverFast 8.8", profile(), Some(other))
            .icc
            .is_none()
    );
    let mut display = profile();
    display[12..16].copy_from_slice(b"mntr");
    let mut flat = profile();
    flat[364..412].fill(0);
    let mut overflow = profile();
    overflow[148..152].fill(255);
    for icc in [
        display,
        flat,
        overflow,
        vec![],
        vec![0; 100],
        vec![0; 1024 * 1024 + 1],
    ] {
        assert!(scanner("SilverFast 8.8", icc, None).icc.is_none());
    }
}

#[test]
fn device_matrix_requires_corresponding_writer_and_rational_encoding_not_just_numbers() {
    let white = [f64::from(0.3127_f32), f64::from(0.329_f32)];
    let encode = |v: f64| {
        let d = if v.abs() < 2. { 1 << 30 } else { 1 << 27 };
        [(v as f32 * d as f32) as i32, d]
    };
    let mut tags = LinearRgbTags {
        matrix: SRGB.map(encode),
        version: 0x01010000,
        software: "VueScan 9".into(),
        page_name: "Transparency".into(),
        unique_model: "Example TestScan 1234".into(),
        preview_depth: 8,
        preview_icc: Box::default(),
    };
    let read = |tags: &LinearRgbTags| classify(tags, "Example", "TestScan 1234", white).matrix;
    assert_eq!(read(&tags), MatrixEvidence::Generic);
    // Mix red and green without changing the D65 balance.
    let mut device = SRGB;
    for i in 0..3 {
        device[i] = 0.8 * SRGB[i] + 0.2 * SRGB[i + 3];
    }
    tags.matrix = device.map(encode);
    assert_eq!(read(&tags), MatrixEvidence::Informative);
    tags.software = "Unrelated".into();
    assert_eq!(read(&tags), MatrixEvidence::Unknown);
    tags.software = "Adobe Photoshop Lightroom 1".into();
    assert_eq!(read(&tags), MatrixEvidence::Informative);
    tags.matrix[0] = tags.matrix[0].map(|v| v / 2);
    assert_eq!(read(&tags), MatrixEvidence::Unknown);
}
