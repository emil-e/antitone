pub use crate::fixture_path::FixturePath;

pub const SIDE: u32 = 64;
const XYZ_TO_CAMERA: [f64; 9] = [
    3.2404542, -1.5371385, -0.4985314, -0.9692660, 1.8760108, 0.0415560, 0.0556434, -0.2040259,
    1.0572252,
];

/// Tiny authored integer-Bayer DNG; no private photographs or GPU work.
pub fn bayer_dng() -> FixturePath {
    bayer_dng_with_rgb([8000, 16000, 24000])
}

pub fn bayer_dng_with_rgb(rgb: [u16; 3]) -> FixturePath {
    bayer_dng_with_camera(rgb, XYZ_TO_CAMERA)
}

pub fn bayer_dng_with_camera(rgb: [u16; 3], xyz_to_camera: [f64; 9]) -> FixturePath {
    camera_with_neutral(xyz_to_camera, [(1, 1); 3], |_, _| rgb, None, None)
}

/// Declares capture WB in the RAW itself, independently of the requested development balance.
#[allow(dead_code)]
pub fn bayer_dng_with_as_shot(rgb: [u16; 3], gains: [u32; 3]) -> FixturePath {
    bayer_dng_with_as_shot_samples(gains, |_, _| rgb)
}

#[allow(dead_code)]
pub fn bayer_dng_with_as_shot_and_clipped_corner(rgb: [u16; 3], gains: [u32; 3]) -> FixturePath {
    bayer_dng_with_as_shot_samples(
        gains,
        |x, y| if x < 16 && y < 16 { [65535; 3] } else { rgb },
    )
}

#[allow(dead_code)]
pub fn bayer_dng_with_as_shot_samples(
    gains: [u32; 3],
    pixel: impl Fn(u32, u32) -> [u16; 3],
) -> FixturePath {
    camera_with_neutral(
        XYZ_TO_CAMERA,
        gains.map(|gain| (1, gain)),
        pixel,
        None,
        None,
    )
}

/// The DNG linear-response limit supplies LibRaw's metadata reference without changing WhiteLevel.
#[allow(dead_code)]
pub fn bayer_dng_with_linearity_limit(
    pixel: impl Fn(u32, u32) -> [u16; 3],
    black: &[u32],
) -> FixturePath {
    assert!(matches!(black.len(), 1 | 4));
    camera_with_neutral(
        XYZ_TO_CAMERA,
        [(1, 2), (1, 1), (1, 2)],
        pixel,
        None,
        Some(black),
    )
}

#[allow(dead_code)]
pub fn bayer_dng_with_exif_date(tag: u16, date: &[u8; 20]) -> FixturePath {
    bayer_dng_with_exif_date_and_as_shot(tag, date, [1; 3])
}

pub fn bayer_dng_with_exif_date_and_as_shot(
    tag: u16,
    date: &[u8; 20],
    gains: [u32; 3],
) -> FixturePath {
    camera_with_neutral(
        XYZ_TO_CAMERA,
        gains.map(|gain| (1, gain)),
        |_, _| [8000, 16000, 24000],
        Some((tag, date)),
        None,
    )
}

fn camera_with_neutral(
    xyz_to_camera: [f64; 9],
    neutral: [(u32, u32); 3],
    pixel: impl Fn(u32, u32) -> [u16; 3],
    exif_date: Option<(u16, &[u8; 20])>,
    linearity_limit_black: Option<&[u32]>,
) -> FixturePath {
    let short = |value: u16| value.to_le_bytes().to_vec();
    let long = |value: u32| value.to_le_bytes().to_vec();
    let rational = |value: u32| [value.to_le_bytes(), 1u32.to_le_bytes()].concat();
    let matrix: Vec<u8> = xyz_to_camera
        .into_iter()
        .flat_map(|value| {
            [
                ((value * 1_000_000.0) as i32).to_le_bytes(),
                1_000_000i32.to_le_bytes(),
            ]
            .concat()
        })
        .collect();
    let mut entries = vec![
        (254u16, 4u16, long(0)),
        (256, 4, long(SIDE)),
        (257, 4, long(SIDE)),
        (258, 3, short(16)),
        (259, 3, short(1)),
        (262, 3, short(32803)),
        (271, 2, b"Antitone\0".to_vec()),
        (272, 2, b"Source fixture\0".to_vec()),
        (273, 4, long(0)),
        (277, 3, short(1)),
        (278, 4, long(SIDE)),
        (279, 4, long(SIDE * SIDE * 2)),
        (284, 3, short(1)),
        (33421, 3, [short(2), short(2)].concat()),
        (33422, 1, vec![0, 1, 1, 2]),
        (50706, 1, vec![1, 4, 0, 0]),
        (50707, 1, vec![1, 1, 0, 0]),
        (50708, 2, b"Antitone Source fixture\0".to_vec()),
        (50710, 1, vec![0, 1, 2]),
        (50711, 3, short(1)),
        (
            50714,
            5,
            linearity_limit_black
                .unwrap_or(&[0])
                .iter()
                .flat_map(|&black| rational(black))
                .collect(),
        ),
        (50717, 4, long(65535)),
        (50721, 10, matrix),
        (
            50728,
            5,
            neutral
                .into_iter()
                .flat_map(|(n, d)| [long(n), long(d)].concat())
                .collect(),
        ),
        (50778, 3, short(21)),
    ];
    if exif_date.is_some() {
        entries.push((34665, 4, long(0)));
    }
    if let Some(black) = linearity_limit_black {
        entries.push((50734, 5, [long(3), long(4)].concat()));
        if black.len() == 4 {
            entries.push((50713, 3, [short(2), short(2)].concat()));
        }
    }
    entries.sort_by_key(|entry| entry.0);
    let mut bytes = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
    bytes.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    let end = bytes.len() + entries.len() * 12 + 4;
    bytes.resize(end, 0);
    let mut strip_offset = 0;
    for (index, (tag, kind, data)) in entries.into_iter().enumerate() {
        let offset = 10 + index * 12;
        let size = match kind {
            3 => 2,
            4 => 4,
            5 | 10 => 8,
            _ => 1,
        };
        bytes[offset..offset + 2].copy_from_slice(&tag.to_le_bytes());
        bytes[offset + 2..offset + 4].copy_from_slice(&kind.to_le_bytes());
        bytes[offset + 4..offset + 8].copy_from_slice(&(data.len() as u32 / size).to_le_bytes());
        if tag == 273 {
            strip_offset = offset + 8;
        }
        if tag == 34665 {
            let (exif_tag, date) = exif_date.unwrap();
            let exif_ifd = bytes.len() as u32;
            bytes[offset + 8..offset + 12].copy_from_slice(&exif_ifd.to_le_bytes());
            bytes.extend_from_slice(&1u16.to_le_bytes());
            bytes.extend_from_slice(&exif_tag.to_le_bytes());
            bytes.extend_from_slice(&2u16.to_le_bytes());
            bytes.extend_from_slice(&20u32.to_le_bytes());
            bytes.extend_from_slice(&(exif_ifd + 18).to_le_bytes());
            bytes.extend_from_slice(&0u32.to_le_bytes());
            bytes.extend_from_slice(date);
        } else if data.len() <= 4 {
            bytes[offset + 8..offset + 8 + data.len()].copy_from_slice(&data);
        } else {
            let position = bytes.len() as u32;
            bytes[offset + 8..offset + 12].copy_from_slice(&position.to_le_bytes());
            bytes.extend_from_slice(&data);
            if !bytes.len().is_multiple_of(2) {
                bytes.push(0);
            }
        }
    }
    let position = bytes.len() as u32;
    bytes[strip_offset..strip_offset + 4].copy_from_slice(&position.to_le_bytes());
    for y in 0..SIDE {
        for x in 0..SIDE {
            let signal = pixel(x, y);
            let value: u16 = match (x % 2, y % 2) {
                (0, 0) => signal[0],
                (1, 1) => signal[2],
                _ => signal[1],
            };
            bytes.extend_from_slice(&value.to_le_bytes());
        }
    }
    FixturePath::write("fixture.dng", &bytes)
}
