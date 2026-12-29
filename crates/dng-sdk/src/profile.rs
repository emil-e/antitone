//! Selected DNG camera profile and its SDK-resolved linear conversions.

use crate::{Error, NativeSlice};
use glam::DMat3;
use std::sync::Arc;

/// The selected SDK profile, including its normalization and rounding of calibration data.
/// The look table, hue/saturation maps and tone curve are retained, not applied.
#[derive(Clone, Debug, PartialEq)]
pub struct Profile {
    pub illuminants: Vec<Illuminant>,
    /// Whether the SDK uses this camera's individual calibrations with the selected profile.
    pub calibration_matches: bool,
    pub analog_balance: [f64; 3],
    pub look_table: Option<HueSatMap>,
    /// [input, output] control points, empty when the profile has no valid curve.
    pub tone_curve: Arc<[[f64; 2]]>,
    pub tone_method: u32,
    /// Unbalanced camera RGB to XYZ D50, treating equal camera values as neutral.
    pub unity_to_xyz_d50: DMat3,
    /// Unbalanced camera RGB to XYZ D50, adapted from daylight (D65).
    pub daylight_to_xyz_d50: DMat3,
    pub as_shot: Option<AsShot>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Illuminant {
    /// CalibrationIlluminant tag.
    pub light: u32,
    /// SDK interpolation white, including the derived white for a spectral illuminant.
    pub white_xy: [f64; 2],
    /// SDK dual-illuminant interpolation temperature in kelvins (zero if unknown).
    pub temperature: f64,
    /// XYZ to reference camera RGB.
    pub color_matrix: DMat3,
    /// White-balanced reference camera RGB to XYZ D50.
    pub forward_matrix: Option<DMat3>,
    /// Reference to individual camera RGB; see [`Profile::calibration_matches`].
    pub camera_calibration: Option<DMat3>,
    pub hue_sat_map: Option<HueSatMap>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HueSatMap {
    /// [hue, saturation, value] divisions.
    pub dimensions: [u32; 3],
    /// DNG value-axis encoding (0 linear, 1 sRGB).
    pub encoding: u32,
    /// [hue shift in degrees, saturation scale, value scale], saturation fastest, then hue, then value.
    pub deltas: Arc<[[f32; 3]]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CaptureWhite {
    Neutral([f64; 3]),
    WhiteXY([f64; 2]),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AsShot {
    /// The original neutral or chromaticity before SDK rounding.
    pub white: CaptureWhite,
    /// Reciprocal camera neutral normalized by its minimum, derived via the profile for WhiteXY.
    pub gains: [f64; 3],
    /// As-shot adaptation from **unbalanced** camera RGB. For samples already scaled by gains,
    /// divide each matrix column by the corresponding applied gain to avoid double balancing.
    pub camera_to_xyz_d50: DMat3,
}

#[repr(C)]
struct NativeMap {
    deltas: NativeSlice<[f32; 3]>,
    dimensions: [u32; 3],
    encoding: u32,
}

#[repr(C)]
struct NativeIlluminant {
    light: u32,
    white_xy: [f64; 2],
    temperature: f64,
    color: [f64; 9],
    forward: [f64; 9],
    calibration: [f64; 9],
    has_forward: bool,
    has_calibration: bool,
    hue_sat: NativeMap,
}

#[repr(C)]
pub(crate) struct NativeProfile {
    illuminants: [NativeIlluminant; 3],
    illuminant_count: u32,
    calibration_matches: bool,
    analog_balance: [f64; 3],
    look_table: NativeMap,
    tone_curve: NativeSlice<[f64; 2]>,
    tone_method: u32,
    unity: [f64; 9],
    daylight: [f64; 9],
    as_shot: [f64; 9],
    has_neutral: bool,
    has_white_xy: bool,
    neutral: [f64; 3],
    white_xy: [f64; 2],
}

impl NativeProfile {
    /// # Safety
    /// The transaction owning this view's table and curve storage must still be alive.
    pub(crate) unsafe fn to_profile(&self) -> Result<Profile, Error> {
        let map = |table: &NativeMap| {
            // ProfileStorage copies the SDK's checked array of packed float triples.
            let deltas = unsafe { table.deltas.as_slice() };
            (!deltas.is_empty()).then(|| HueSatMap {
                dimensions: table.dimensions,
                encoding: table.encoding,
                deltas: Arc::from(deltas),
            })
        };
        let illuminants = self.illuminants[..self.illuminant_count as usize]
            .iter()
            .map(|entry| Illuminant {
                light: entry.light,
                white_xy: entry.white_xy,
                temperature: entry.temperature,
                color_matrix: DMat3::from_cols_array(&entry.color),
                forward_matrix: entry
                    .has_forward
                    .then(|| DMat3::from_cols_array(&entry.forward)),
                camera_calibration: entry
                    .has_calibration
                    .then(|| DMat3::from_cols_array(&entry.calibration)),
                hue_sat_map: map(&entry.hue_sat),
            })
            .collect();
        let white = if self.has_neutral {
            Some(CaptureWhite::Neutral(self.neutral))
        } else if self.has_white_xy {
            Some(CaptureWhite::WhiteXY(self.white_xy))
        } else {
            None
        };
        let as_shot = if let Some(white) = white {
            let gains = self.neutral.map(f64::recip);
            let minimum = gains.into_iter().fold(f64::INFINITY, f64::min);
            Some(AsShot {
                white,
                gains: gains.map(|gain| gain / minimum),
                camera_to_xyz_d50: resolved(&self.as_shot)?,
            })
        } else {
            None
        };
        Ok(Profile {
            illuminants,
            calibration_matches: self.calibration_matches,
            analog_balance: self.analog_balance,
            look_table: map(&self.look_table),
            // ProfileStorage owns the input/output pairs through the copy.
            tone_curve: Arc::from(unsafe { self.tone_curve.as_slice() }),
            tone_method: self.tone_method,
            unity_to_xyz_d50: resolved(&self.unity)?,
            daylight_to_xyz_d50: resolved(&self.daylight)?,
            as_shot,
        })
    }
}

fn resolved(columns: &[f64; 9]) -> Result<DMat3, Error> {
    let matrix = DMat3::from_cols_array(columns);
    let determinant = matrix.determinant();
    if !determinant.is_finite() || determinant == 0. {
        return Err(Error::Rejected("invalid DNG camera transform".into()));
    }
    Ok(matrix)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Cancellation, Samples, decode, dng_fixture::Fixture, inspect};
    use glam::DVec3;

    fn read(fixture: &Fixture) -> Profile {
        inspect(fixture.write().path(), 4096, &Cancellation::default())
            .unwrap()
            .profile
    }

    fn rationals(values: &[i32], denominator: i32) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| [*value, denominator])
            .flat_map(i32::to_le_bytes)
            .collect()
    }

    fn assert_d50(xyz: DVec3) {
        let d50 = DVec3::new(0.3457, 0.3585, 1. - 0.3457 - 0.3585) / 0.3585;
        assert!((xyz - d50).abs().max_element() < 2e-6, "{xyz:?}");
    }

    #[test]
    fn as_shot_matrix_consumes_unbalanced_camera_values_and_preserves_tag_precision() {
        let profile = read(&Fixture {
            neutral: [(1, 2), (1, 1), (2, 3)],
            ..Default::default()
        });
        let white = DVec3::new(0.5, 1., 2. / 3.);
        let shot = profile.as_shot.unwrap();
        assert_eq!(shot.white, CaptureWhite::Neutral(white.to_array()));
        assert_eq!(shot.gains, [2., 1., 1.5]);
        assert_d50(shot.camera_to_xyz_d50 * white);
        assert_d50(profile.unity_to_xyz_d50 * DVec3::ONE);
    }

    #[test]
    fn scanner_can_lack_a_capture_white_or_declare_only_chromaticity() {
        // Identity ColorMatrix makes camera coordinates proportional to XYZ.
        let mut scanner = Fixture::lossless_linear_rgb();
        scanner.omit_neutral = true;
        scanner
            .extra
            .push((50721, 10, rationals(&[1, 0, 0, 0, 1, 0, 0, 0, 1], 1)));
        let profile = read(&scanner);
        assert!(profile.as_shot.is_none());
        assert_d50(profile.unity_to_xyz_d50 * DVec3::ONE);
        let d65 = DVec3::new(0.3127, 0.3290, 1. - 0.3127 - 0.3290);
        assert_d50(profile.daylight_to_xyz_d50 * (d65 / d65.max_element()));

        // ColorimetricReference = ICC profile PCS: the SDK supplies a PCS white even
        // without a tag. It is not evidence that the file recorded a capture white.
        scanner.extra.push((50879, 3, 1u16.to_le_bytes().to_vec()));
        assert!(read(&scanner).as_shot.is_none());
        scanner.extra.pop();
        scanner.extra.push((50729, 5, rationals(&[1, 2], 4)));
        let shot = read(&scanner).as_shot.unwrap();
        assert_eq!(shot.white, CaptureWhite::WhiteXY([0.25, 0.5]));
        assert_eq!(shot.gains, [2., 1., 2.]);
        assert_d50(shot.camera_to_xyz_d50 * DVec3::new(0.5, 1., 0.5));
    }

    #[test]
    fn retains_per_illuminant_calibration_and_unapplied_profile_tables() {
        let floats = |values: &[f32]| values.iter().flat_map(|v| v.to_le_bytes()).collect();
        let dimensions = |dims: [u32; 3]| dims.into_iter().flat_map(u32::to_le_bytes).collect();
        let mut fixture = Fixture {
            extra: vec![
                (50779, 3, 17u16.to_le_bytes().to_vec()), // Standard light A
                (50722, 10, rationals(&[3, 1, 0, 0, 4, 0, 0, 0, 4], 4)),
                (50724, 10, rationals(&[4, 0, 0, 0, 4, 0, 0, -1, 4], 4)),
                (50727, 5, rationals(&[3, 2, 4], 2)),
                (
                    50964,
                    10,
                    rationals(&[8643, 1000, 0, 0, 10000, 0, 0, 0, 8251], 10000),
                ),
                (50937, 4, dimensions([1, 2, 2])),
                (
                    50938,
                    11,
                    floats(&[0., 1., 1., 7., 1.5, 1., 0., 1., 1., 3., 1., 0.5]),
                ),
                (
                    50939,
                    11,
                    floats(&[0., 1., 1., -8., 1., 1., 0., 1., 1., -6., 0.5, 1.]),
                ),
                (51107, 4, 1u32.to_le_bytes().to_vec()),
                (50981, 4, dimensions([1, 2, 1])),
                (50982, 11, floats(&[0., 1., 1., -4., 0.75, 1.5])),
                (50940, 11, floats(&[0., 0., 0.25, 0.75, 1., 1.])),
            ],
            ..Default::default()
        };
        let decoded = decode(fixture.write().path(), 4096, &Cancellation::default()).unwrap();
        let profile = decoded.header.profile;
        assert_eq!(profile, read(&fixture));
        let Samples::Mosaic(sites) = decoded.samples else {
            panic!("expected mosaic");
        };
        // Raw RGGB values include the 64-code offset, not profile or analog balance corrections.
        assert_eq!(
            [sites[0], sites[1], sites[64], sites[65]],
            [1088, 1600, 1600, 2112]
        );
        let [first, second] = profile.illuminants.as_slice() else {
            panic!("expected two illuminants");
        };
        assert_eq!((first.light, second.light), (21, 17));
        assert_eq!((first.temperature, second.temperature), (6500., 2850.));
        assert_eq!(second.color_matrix.y_axis, DVec3::new(0.25, 1., 0.));
        assert_eq!(
            first.forward_matrix.unwrap().y_axis,
            DVec3::new(0.1, 1., 0.)
        );
        assert!(second.forward_matrix.is_none());
        assert!(first.camera_calibration.is_none());
        assert_eq!(
            second.camera_calibration.unwrap().y_axis,
            DVec3::new(0., 1., -0.25)
        );
        assert_eq!(profile.analog_balance, [1.5, 1., 2.]);
        assert!(profile.calibration_matches);
        fixture
            .extra
            .push((50932, 2, b"another profile\0".to_vec()));
        let mismatch = read(&fixture);
        assert!(!mismatch.calibration_matches);
        assert_eq!(
            mismatch.illuminants[1].camera_calibration,
            second.camera_calibration
        );

        let map = first.hue_sat_map.as_ref().unwrap();
        assert_eq!(map.dimensions, [1, 2, 2]);
        assert_eq!(map.encoding, 1);
        assert_eq!(map.deltas[1], [7., 1.5, 1.]);
        assert_eq!(map.deltas[3], [3., 1., 0.5]);
        assert_eq!(
            second.hue_sat_map.as_ref().unwrap().deltas[1],
            [-8., 1., 1.]
        );
        let look = profile.look_table.unwrap();
        assert_eq!(look.dimensions, [1, 2, 1]);
        assert_eq!(look.encoding, 0);
        assert_eq!(look.deltas[1], [-4., 0.75, 1.5]);
        assert_eq!(&*profile.tone_curve, &[[0., 0.], [0.25, 0.75], [1., 1.]]);
    }
}
