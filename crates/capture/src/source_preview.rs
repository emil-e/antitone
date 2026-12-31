use glam::DMat3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SourceWhiteBalance {
    #[default]
    Daylight,
    AsShot,
}

/// Display-only adjustments to light in the source's unity AP1 basis.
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

impl crate::CaptureInfo {
    /// Apply viewing white to AP1 light already transformed by the unity basis.
    pub fn viewing(&self) -> SourcePreview {
        if crate::validate_camera_matrix(self.transforms.unity).is_err() {
            return SourcePreview::default();
        }
        let inverse = self.transforms.unity.inverse();
        let adjustment = |basis: DMat3| {
            // Ignore display shifts outside sixteen stops. Compare column lengths
            // in the same sensor channel so nontrivial camera bases cancel.
            for (desired, unity) in [basis.x_axis, basis.y_axis, basis.z_axis].into_iter().zip([
                self.transforms.unity.x_axis,
                self.transforms.unity.y_axis,
                self.transforms.unity.z_axis,
            ]) {
                let ratio = desired.length() / unity.length();
                if !(1. / 65536. ..=65536.).contains(&ratio) || desired.dot(unity) <= 0. {
                    return None;
                }
            }
            valid_transform(basis * inverse)
        };
        SourcePreview {
            daylight: self.transforms.daylight.and_then(adjustment),
            as_shot: self.transforms.as_shot.and_then(adjustment),
        }
    }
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
