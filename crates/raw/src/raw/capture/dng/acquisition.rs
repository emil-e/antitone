use super::sdk::{CaptureWhite, LinearRgbTags, SensorHeader};
use crate::acquisition::{Acquisition, AcquisitionIcc, IccSource, MatrixEvidence};
use glam::{DMat3, DVec3};

mod icc;
#[cfg(test)]
mod tests;

// XYZ D65 to linear sRGB. SilverFast uses these coefficients verbatim;
// VueScan's default matrix uses slightly different rounding and primaries.
const SRGB: [f64; 9] = [
    3.2404542, -1.5371385, -0.4985314, -0.9692660, 1.8760108, 0.0415560, 0.0556434, -0.2040259,
    1.0572252,
];

pub(super) fn evidence(sensor: &SensorHeader, make: &str, model: &str) -> Acquisition {
    let (Some(tags), Some(CaptureWhite::WhiteXY(white))) = (
        &sensor.linear_tags,
        sensor.profile.as_shot.map(|shot| shot.white),
    ) else {
        return Acquisition::default();
    };
    if sensor.profile.illuminants.len() != 1
        || sensor.opcodes.iter().any(|list| !list.is_empty())
        || sensor.levels.white != [65535.; 3]
        || sensor.levels.black != [0.; 3]
        || !sensor.levels.delta_h.is_empty()
        || !sensor.levels.delta_v.is_empty()
    {
        return Acquisition::default();
    }
    classify(tags, make, model, white)
}

fn classify(tags: &LinearRgbTags, make: &str, model: &str, white: [f64; 2]) -> Acquisition {
    let mut result = Acquisition::default();
    let values = tags.matrix.map(|[n, d]| f64::from(n) / f64::from(d));
    let matrix = DMat3::from_cols_array(&values).transpose();
    let srgb = DMat3::from_cols_array(&SRGB).transpose();
    if matrix.abs_diff_eq(srgb, 0.001) {
        result.matrix = MatrixEvidence::Generic;
    }
    let identity = format!("{make} {model}");
    let consistent = !model.is_empty() && identity.trim().eq_ignore_ascii_case(&tags.unique_model);

    if tags.preview_depth == 16
        && tags.version == 0x01040000
        && tags.software.starts_with("SilverFast 8.")
        && consistent
        && values == SRGB
        && white == [0.3127, 0.329]
    {
        result.icc = icc::silverfast(&tags.preview_icc, model, &tags.unique_model).map(|slopes| {
            AcquisitionIcc {
                slopes,
                source: IccSource::SilverFastPreview,
            }
        });
    }

    // VueScan writes a device-dependent default in this layout. A metadata
    // editor can replace Software, so require its binary32-as-signed-rational
    // fingerprint and D65 neutral, not just a name or a non-sRGB matrix.
    if tags.preview_depth == 8
        && tags.version == 0x01010000
        && tags.page_name == "Transparency"
        && (tags.software.starts_with("VueScan ")
            || tags.software.starts_with("Adobe Photoshop Lightroom "))
        && !make.is_empty()
        && !model.is_empty()
        && (consistent || tags.unique_model.eq_ignore_ascii_case("VueScan RAW"))
        && white == [f64::from(0.3127_f32), f64::from(0.329_f32)]
        && tags.matrix.iter().zip(values).all(|(&[_, d], v)| {
            let denominator = if v.abs() < 2. { 1 << 30 } else { 1 << 27 };
            d == denominator && v == f64::from(v as f32)
        })
        && !matrix.abs_diff_eq(srgb, 0.01)
        && matrix.determinant() > 0.1
    {
        let d65 = DVec3::new(0.3127, 0.329, 0.3583) / 0.329;
        if (matrix * d65).abs_diff_eq(DVec3::ONE, 0.001) {
            result.matrix = MatrixEvidence::Informative;
        }
    }
    result
}
