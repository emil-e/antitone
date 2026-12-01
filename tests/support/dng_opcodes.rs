use crate::dng_fixture::Opcode;

impl Opcode {
    pub fn gain(value: f32, stage: usize) -> Self {
        let side: u32 = if stage == 0 { 64 } else { 56 };
        let mut data = Vec::new();
        for v in [0, 0, side, side, 0, 1, 1, 1, 2, 2] {
            data.extend(v.to_be_bytes());
        }
        for v in [1.0_f64, 1., 0., 0.] {
            data.extend(v.to_be_bytes());
        }
        data.extend(1u32.to_be_bytes());
        for _ in 0..4 {
            data.extend(value.to_be_bytes());
        }
        Self {
            id: 9,
            version: 0x01030000,
            flags: 0,
            data,
        }
    }

    pub fn warp(coefficients: &[[f64; 6]], center: [f64; 2]) -> Self {
        let mut data = (coefficients.len() as u32).to_be_bytes().to_vec();
        for v in coefficients.iter().flatten().chain(center.iter()) {
            data.extend(v.to_be_bytes());
        }
        Self {
            id: 1,
            version: 0x01030000,
            flags: 0,
            data,
        }
    }

    pub fn bad_pixels(constant: u32, phase: u32) -> Self {
        Self {
            id: 4,
            version: 0x01030000,
            flags: 0,
            data: [constant.to_be_bytes(), phase.to_be_bytes()].concat(),
        }
    }

    pub fn unknown(optional: bool) -> Self {
        Self {
            id: 999,
            version: 0x01030000,
            flags: u32::from(optional),
            data: Vec::new(),
        }
    }
}
