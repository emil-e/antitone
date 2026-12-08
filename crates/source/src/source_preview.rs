use crate::raw::Metadata;
use antitone_raw::CameraBasis;
use glam::{DMat3, DVec3};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SourceWhiteBalance {
    #[default]
    Daylight,
    AsShot,
}

/// Display-only AP1 transforms, derived while source headers are already open.
#[derive(Clone, Copy, Debug, Default)]
pub struct SourcePreview {
    daylight: Option<DMat3>,
    as_shot: Option<DMat3>,
}

impl SourcePreview {
    pub fn transform(self, white: SourceWhiteBalance) -> DMat3 {
        match white {
            SourceWhiteBalance::Daylight => self.daylight,
            SourceWhiteBalance::AsShot => self.as_shot.or(self.daylight),
        }
        .unwrap_or(DMat3::IDENTITY)
    }
}

impl Metadata {
    pub fn source_preview(&self, white_balance: [f64; 4]) -> SourcePreview {
        let Ok(basis) = self.camera_to_ap1() else {
            return SourcePreview::default();
        };
        if let CameraBasis::XyzD50 {
            camera,
            daylight,
            as_shot,
        } = self.camera_basis()
        {
            // Both SDK matrices map the developed buffer to PCS. Their ratio is
            // the viewing adjustment in the cached source's existing AP1 basis.
            let pcs_to_ap1 = basis * camera.inverse();
            let transform = |view| valid_transform(pcs_to_ap1 * view * basis.inverse());
            return SourcePreview {
                daylight: transform(daylight),
                as_shot: transform(as_shot),
            };
        }
        let transform = |desired| native_transform(basis, white_balance, desired);
        SourcePreview {
            daylight: transform(self.daylight_mul),
            as_shot: transform(self.as_shot_wb()),
        }
    }
}

fn native_transform(basis: DMat3, fixed: [f64; 4], desired: [f64; 4]) -> Option<DMat3> {
    let normalized = |wb: [f64; 4]| {
        // Development uses f32 gains, and DevelopedSource exposes green-relative light.
        let [r, g, b, _] = wb.map(|v| f64::from(v as f32));
        let rgb = DVec3::new(r, g, b);
        (rgb.is_finite() && rgb.min_element() > 0.).then(|| rgb / g)
    };
    let ratio = normalized(desired)? / normalized(fixed)?;
    // Ignore extreme metadata rather than applying a display-only WB shift beyond 16 stops.
    const MAX_VIEW_GAIN_RATIO: f64 = 65_536.;
    if !ratio.is_finite()
        || ratio.min_element() < 1. / MAX_VIEW_GAIN_RATIO
        || ratio.max_element() > MAX_VIEW_GAIN_RATIO
    {
        return None;
    }
    valid_transform(basis * DMat3::from_diagonal(ratio) * basis.inverse())
}

fn valid_transform(matrix: DMat3) -> Option<DMat3> {
    (matrix.is_finite()
        && matrix.determinant().abs() > 1e-12
        && matrix
            .to_cols_array()
            .iter()
            .all(|v| (*v as f32).is_finite()))
    .then_some(matrix)
}

#[cfg(test)]
mod tests;
