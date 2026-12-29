//! Authored SDK-adapter DNGs: explicit sensor codes and opcode bytes, no photographed input.

use crate::fixture_path::FixturePath;

pub struct Opcode {
    pub id: u32,
    pub version: u32,
    pub flags: u32,
    pub data: Vec<u8>,
}

impl Opcode {
    fn bytes(&self) -> Vec<u8> {
        let mut result = Vec::new();
        for v in [self.id, self.version, self.flags, self.data.len() as u32] {
            result.extend(v.to_be_bytes());
        }
        result.extend(&self.data);
        result
    }
}

pub struct Fixture {
    pub side: u32,
    pub lists: [Vec<Opcode>; 3],
    pub marker: Option<(u32, u32, u16)>,
    pub neutral: [(u32, u32); 3],
    pub omit_neutral: bool,
    pub unique_model_only: Option<&'static str>,
    pub date_time_original: Option<[u8; 20]>,
    pub orientation: u16,
    pub ramp: bool,
    pub clipped_corner: bool,
    pub bits: u16,
    pub lossless_jpeg: bool,
    pub linear_rgb: bool,
    pub pattern: [u8; 4],
    /// Stored code offsets from 64, before the optional linearization table.
    pub signal: [u16; 3],
    pub extra: Vec<(u16, u16, Vec<u8>)>,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            side: 64,
            lists: Default::default(),
            marker: None,
            neutral: [(1, 1); 3],
            omit_neutral: false,
            unique_model_only: None,
            date_time_original: None,
            orientation: 1,
            ramp: false,
            clipped_corner: false,
            bits: 16,
            lossless_jpeg: false,
            linear_rgb: false,
            pattern: [0, 1, 1, 2],
            signal: [1024, 1536, 2048],
            extra: Vec::new(),
        }
    }
}

impl Fixture {
    #[allow(dead_code)] // Not every suite that includes this fixture needs LinearRaw.
    pub fn lossless_linear_rgb() -> Self {
        let table = (0_u32..1024)
            .flat_map(|code| ((code * code / 64) as u16).to_le_bytes())
            .collect();
        Self {
            bits: 10,
            lossless_jpeg: true,
            linear_rgb: true,
            signal: [192, 320, 448], // Stored codes 256, 384, 512.
            extra: vec![(50712, 3, table)],
            ..Default::default()
        }
    }

    pub fn write(&self) -> FixturePath {
        assert!(self.side >= 32);
        assert!((self.side * u32::from(self.bits)).is_multiple_of(8));
        let short = |v: u16| v.to_le_bytes().to_vec();
        let long = |v: u32| v.to_le_bytes().to_vec();
        let planes = if self.linear_rgb { 3 } else { 1 };
        let rationals = |v: &[(u32, u32)]| -> Vec<u8> {
            v.iter()
                .flat_map(|(n, d)| [n.to_le_bytes(), d.to_le_bytes()].concat())
                .collect()
        };
        // XYZ -> linear sRGB camera primaries; this is declared metadata, not a real camera profile.
        let matrix: [f64; 9] = [
            3.2404542, -1.5371385, -0.4985314, -0.9692660, 1.8760108, 0.0415560, 0.0556434,
            -0.2040259, 1.0572252,
        ];
        let matrix = matrix
            .into_iter()
            .flat_map(|v| {
                [
                    ((v * 1_000_000.) as i32).to_le_bytes(),
                    1_000_000i32.to_le_bytes(),
                ]
                .concat()
            })
            .collect();
        let mut entries = vec![
            (254, 4, long(0)),
            (256, 4, long(self.side)),
            (257, 4, long(self.side)),
            (258, 3, short(self.bits).repeat(planes)),
            (259, 3, short(if self.lossless_jpeg { 7 } else { 1 })),
            (262, 3, short(if self.linear_rgb { 34892 } else { 32803 })),
            (271, 2, b"Antitone\0".to_vec()),
            (272, 2, b"SDK adapter fixture\0".to_vec()),
            (273, 4, long(0)),
            (274, 3, short(self.orientation)),
            (277, 3, short(planes as u16)),
            (278, 4, long(self.side)),
            (
                279,
                4,
                long(self.side * self.side * planes as u32 * u32::from(self.bits) / 8),
            ),
            (284, 3, short(1)),
            (33421, 3, [short(2), short(2)].concat()),
            (33422, 1, self.pattern.to_vec()),
            (50706, 1, vec![1, 7, 1, 0]),
            (50707, 1, vec![1, 3, 0, 0]),
            (50708, 2, b"Antitone SDK adapter fixture\0".to_vec()),
            (50710, 1, vec![0, 1, 2]),
            (50711, 3, short(1)),
            (50713, 3, [short(1), short(1)].concat()),
            (50714, 5, rationals(&[(64, 1)])),
            (50717, 4, long(4160)),
            (50718, 5, rationals(&[(1, 1), (1, 1)])),
            (50719, 4, [long(3), long(5)].concat()),
            (
                50720,
                4,
                [long(self.side - 16), long(self.side - 18)].concat(),
            ),
            (50721, 10, matrix),
            (50728, 5, rationals(&self.neutral)),
            (50778, 3, short(21)),
            (
                50829,
                4,
                [long(4), long(6), long(self.side - 4), long(self.side - 2)].concat(),
            ),
        ];
        if self.linear_rgb {
            entries.retain(|(tag, _, _)| !matches!(tag, 33421 | 33422 | 50710 | 50711));
            entries
                .iter_mut()
                .filter(|(tag, _, _)| matches!(tag, 50714 | 50717))
                .for_each(|(_, _, data)| {
                    *data = data.repeat(planes);
                });
        }
        if let Some(model) = self.unique_model_only {
            entries.retain(|(tag, _, _)| !matches!(tag, 271 | 272 | 50708));
            entries.push((50708, 2, format!("{model}\0").into_bytes()));
        }
        if self.date_time_original.is_some() {
            entries.push((34665, 4, long(0)));
        }
        if self.omit_neutral {
            entries.retain(|(tag, _, _)| *tag != 50728);
        }
        for (stage, opcodes) in self.lists.iter().enumerate() {
            if !opcodes.is_empty() {
                let mut bytes = (opcodes.len() as u32).to_be_bytes().to_vec();
                for opcode in opcodes {
                    bytes.extend(opcode.bytes());
                }
                entries.push(([51008, 51009, 51022][stage], 7, bytes));
            }
        }
        for (tag, kind, data) in &self.extra {
            entries.retain(|(t, _, _)| t != tag);
            entries.push((*tag, *kind, data.clone()));
        }
        entries.sort_by_key(|entry| entry.0);
        let mut bytes = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
        bytes.extend((entries.len() as u16).to_le_bytes());
        bytes.resize(10 + entries.len() * 12 + 4, 0);
        let mut strip_slot = 0;
        let mut strip_count_slot = 0;
        for (i, (tag, kind, data)) in entries.iter().enumerate() {
            let at = 10 + 12 * i;
            let size = match kind {
                3 => 2,
                4 | 11 => 4,
                5 | 10 => 8,
                _ => 1,
            };
            bytes[at..at + 2].copy_from_slice(&tag.to_le_bytes());
            bytes[at + 2..at + 4].copy_from_slice(&kind.to_le_bytes());
            bytes[at + 4..at + 8].copy_from_slice(&(data.len() as u32 / size).to_le_bytes());
            if *tag == 273 {
                strip_slot = at + 8;
            }
            if *tag == 279 {
                strip_count_slot = at + 8;
            }
            if *tag == 34665
                && let Some(date) = self.date_time_original
            {
                let exif = bytes.len() as u32;
                bytes[at + 8..at + 12].copy_from_slice(&long(exif));
                bytes.extend(short(1));
                bytes.extend(short(0x9003));
                bytes.extend(short(2));
                bytes.extend(long(20));
                bytes.extend(long(exif + 18));
                bytes.extend(long(0));
                bytes.extend(date);
            } else if data.len() <= 4 {
                bytes[at + 8..at + 8 + data.len()].copy_from_slice(data);
            } else {
                let position = bytes.len() as u32;
                bytes[at + 8..at + 12].copy_from_slice(&position.to_le_bytes());
                bytes.extend(data);
                if !bytes.len().is_multiple_of(2) {
                    bytes.push(0);
                }
            }
        }
        let position = bytes.len() as u32;
        bytes[strip_slot..strip_slot + 4].copy_from_slice(&position.to_le_bytes());
        let mut jpeg_samples = Vec::new();
        let mut packed = 0u32;
        let mut packed_bits = 0u16;
        for y in 0..self.side {
            for x in 0..self.side {
                for plane in 0..planes {
                    let channel = if self.linear_rgb {
                        plane
                    } else {
                        self.pattern[(y % 2 * 2 + x % 2) as usize] as usize
                    };
                    let mut value = 64
                        + self.signal[channel]
                        + if self.ramp { (4 * x + 2 * y) as u16 } else { 0 };
                    if self.clipped_corner && x < 16 && y < 16 {
                        value = 4160;
                    }
                    if let Some((mx, my, code)) = self.marker
                        && x == mx
                        && y == my
                    {
                        value = code;
                    }
                    if self.lossless_jpeg {
                        jpeg_samples.push(value);
                    } else if self.bits == 16 {
                        bytes.extend(value.to_le_bytes());
                    } else {
                        // TIFF packed integer samples are MSB-first, independent of IFD byte order.
                        packed = (packed << self.bits) | u32::from(value);
                        packed_bits += self.bits;
                        while packed_bits >= 8 {
                            packed_bits -= 8;
                            bytes.push((packed >> packed_bits) as u8);
                        }
                        packed &= (1 << packed_bits) - 1;
                    }
                }
            }
        }
        if self.lossless_jpeg {
            assert_eq!(
                self.side, 64,
                "authored JPEG encoder supports only 64x64 frames"
            );
            let jpeg = lossless_jpeg(&jpeg_samples, self.bits, planes);
            bytes[strip_count_slot..strip_count_slot + 4]
                .copy_from_slice(&(jpeg.len() as u32).to_le_bytes());
            bytes.extend(jpeg);
        }
        FixturePath::write("fixture.dng", &bytes)
    }
}

// Interleaved lossless JPEG: predictor 1, a fixed canonical DC table, no restarts
// or point transform. Independent of the SDK's writer/decoder.
fn lossless_jpeg(samples: &[u16], precision: u16, planes: usize) -> Vec<u8> {
    fn segment(output: &mut Vec<u8>, marker: u8, payload: &[u8]) {
        output.extend([0xff, marker]);
        output.extend((payload.len() as u16 + 2).to_be_bytes());
        output.extend(payload);
    }
    assert!(precision <= 14 && matches!(planes, 1 | 3));
    assert_eq!(samples.len(), 64 * 64 * planes);
    let mut frame = vec![precision as u8, 0, 64, 0, 64, planes as u8];
    let mut scan = vec![planes as u8];
    for id in 1..=planes as u8 {
        frame.extend([id, 0x11, 0]);
        scan.extend([id, 0]);
    }
    scan.extend([1, 0, 0]);
    let mut output = vec![0xff, 0xd8];
    segment(&mut output, 0xc3, &frame);
    let mut table = vec![0; 17];
    table[4] = 15; // Categories 0..14 use the four-bit codes 0000..1110.
    table.extend(0_u8..15);
    segment(&mut output, 0xc4, &table);
    segment(&mut output, 0xda, &scan);
    let mut bits = Vec::new();
    let mut push = |value: u32, count: u32| {
        for bit in (0..count).rev() {
            bits.push(value & (1 << bit) != 0);
        }
    };
    for (i, value) in samples.iter().copied().enumerate() {
        assert!(value < 1 << precision);
        let row = 64 * planes;
        let predictor = if i < planes {
            1 << (precision - 1)
        } else if i % row < planes {
            i32::from(samples[i - row])
        } else {
            i32::from(samples[i - planes])
        };
        let difference = i32::from(value) - predictor;
        let category = u32::BITS - difference.unsigned_abs().leading_zeros();
        push(category, 4);
        let amplitude = if difference < 0 {
            (1 << category) - 1 + difference
        } else {
            difference
        };
        push(amplitude as u32, category);
    }
    while !bits.len().is_multiple_of(8) {
        bits.push(true);
    }
    for byte in bits.as_chunks::<8>().0 {
        let value = byte.iter().fold(0_u8, |v, bit| (v << 1) | u8::from(*bit));
        output.push(value);
        if value == 0xff {
            output.push(0);
        }
    }
    output.extend([0xff, 0xd9]);
    output
}
