//! Development-independent framing and colour facts shared by inspection and decode.
use crate::{acquisition::Acquisition, camera_basis::CameraTransforms};
#[cfg(feature = "native")]
use antitone_raw::Rect;
use glam::DMat3;

#[derive(Debug, Clone, PartialEq)]
pub struct CaptureInfo {
    /// Unoriented photographic frame on the active-area lattice.
    pub area: [u32; 4],
    pub transforms: CameraTransforms,
    pub acquisition: Acquisition,
}

impl CaptureInfo {
    /// A synthetic capture with the same basis for every viewing white.
    pub fn synthetic(area: [u32; 4], matrix: [[f64; 3]; 3]) -> Self {
        let unity = DMat3::from_cols_array_2d(&matrix);
        Self {
            area,
            acquisition: Acquisition::default(),
            transforms: CameraTransforms {
                unity,
                as_shot: Some(unity),
                daylight: Some(unity),
            },
        }
    }

    #[cfg(feature = "native")]
    pub(crate) fn for_registration(
        header: &antitone_raw::capture::Header,
    ) -> Result<Self, crate::Error> {
        let info = Self::from(header);
        Rect::from(info.area).validate()?;
        // These facts participate in identity comparisons. Invertibility, unlike
        // finiteness, is a requirement only for consumers that need camera colour.
        let transforms = info.transforms;
        if !transforms.unity.is_finite()
            || transforms.daylight.is_some_and(|basis| !basis.is_finite())
            || transforms.as_shot.is_some_and(|basis| !basis.is_finite())
            || info
                .acquisition
                .icc
                .is_some_and(|icc| !icc.slopes.is_finite())
        {
            return Err(crate::Error::Raw(
                "non-finite camera colour metadata".into(),
            ));
        }
        Ok(info)
    }
}

#[cfg(feature = "native")]
impl From<&antitone_raw::capture::Header> for CaptureInfo {
    fn from(header: &antitone_raw::capture::Header) -> Self {
        let Rect {
            x,
            y,
            width,
            height,
        } = header.developed_area();
        Self {
            area: [x, y, width, height],
            transforms: CameraTransforms::from(&header.colour),
            acquisition: header.acquisition,
        }
    }
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::*;
    use crate::{LoadedCapture, raw::capture};

    #[cfg(feature = "dng-sdk")]
    #[test]
    fn scanner_dng_without_capture_white_preserves_the_frame_and_sensor_calibration() {
        let file = crate::dng_fixture::Fixture {
            linear_rgb: true,
            unique_model_only: Some("  Authored RGB scanner"),
            date_time_original: Some(*b"2025:01:02 09:00:00\0"),
            omit_neutral: true,
            orientation: 6,
            ..Default::default()
        }
        .write();
        // DNG routing follows the container even without a filename extension.
        let path = file.path().with_file_name("scan");
        std::fs::rename(file.path(), &path).unwrap();
        let header = capture::inspect(&path).unwrap();
        assert_eq!(header.date_time_original, *b"2025:01:02 09:00:00");
        assert_eq!(
            antitone_raw::read_capture_time(&path).unwrap(),
            header.date_time_original
        );
        let info = CaptureInfo::from(&header);
        assert_eq!(info.area, [3, 5, 48, 46]);
        assert!(info.transforms.as_shot.is_none());
        assert!(info.transforms.daylight.is_some());
        assert!(
            crate::embedded_preview::read(&path, &info)
                .unwrap()
                .is_none()
        );

        let scan = LoadedCapture::open(&path).unwrap();
        assert_eq!(scan.camera_model(), "Authored RGB scanner");
        assert_eq!(scan.capture_flip().unwrap(), 6);
        assert_eq!(scan.info(), &info);
        let level = scan.raw().calibration().levels[0];
        assert_eq!((level.black, level.white), (64., 4160.));
        let capture::Samples::CameraRgb(rgb) = scan.raw().samples() else {
            panic!("expected RGB");
        };
        assert_eq!(rgb[20 * 64 + 20], [1088, 1600, 2112]);
        assert!(scan.retained_bytes() >= 64 * 64 * 6);
    }

    #[test]
    fn missing_colour_characterization_does_not_invalidate_sensor_coordinates() {
        let file = crate::sony_fixture::source_with_pixels(|_, _| 1024);
        let mut header = capture::inspect(file.path()).unwrap();
        header.colour = capture::Colour::Matrix {
            to_linear_srgb: DMat3::ZERO,
            daylight: None,
            as_shot: None,
        };
        let info = CaptureInfo::for_registration(&header).unwrap();
        assert_eq!(info.area, [0, 0, 64, 64]);
        assert!(crate::validate_camera_matrix(info.transforms.unity).is_err());
    }

    #[test]
    fn corrected_rw2_header_predicts_the_frame_not_the_sensor_extent() {
        use crate::panasonic_fixture;
        let file = panasonic_fixture::source(Some(panasonic_fixture::distortion()), true);
        let header = capture::inspect(file.path()).unwrap();
        let info = CaptureInfo::from(&header);
        assert_ne!(header.geometry.raster, [82, 82]);
        assert_eq!(&info.area[2..], &[82, 82]);
        let decoded = LoadedCapture::open(file.path()).unwrap();
        assert_eq!(decoded.info(), &info);
        assert_eq!(decoded.raw().header().geometry, header.geometry);
    }
}
