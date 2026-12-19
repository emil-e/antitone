//! Source descriptions for header inspection, developed pixels and acquisition requests.
use crate::Error;
#[cfg(feature = "native")]
use crate::{DevelopedSource, raw::RawFile};
use antitone_raw::Rect;
use serde::{Deserialize, Serialize};
#[cfg(feature = "native")]
use std::path::Path;

pub const UNITY_WB: [f64; 4] = [1.; 4];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevelopmentWhiteBalance {
    Unity,
    AsShot,
}

impl DevelopmentWhiteBalance {
    pub(crate) fn white_balance(self) -> Option<[f64; 4]> {
        match self {
            Self::Unity => Some(UNITY_WB),
            Self::AsShot => None,
        }
    }
}

pub fn validate_white_balance(gains: [f64; 4]) -> Result<(), Error> {
    if gains
        .into_iter()
        .map(|gain| gain as f32)
        .any(|gain| !gain.is_finite() || gain <= 0.)
    {
        return Err(Error::InvalidParameter(
            "development white balance must be positive finite f32",
        ));
    }
    Ok(())
}

/// The decoded raster dimensions and the active rectangle within it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceLayout {
    pub dimensions: [u32; 2],
    pub active_area: [u32; 4],
}

impl SourceLayout {
    fn validate(&self) -> Result<(), Error> {
        let [width, height] = self.dimensions;
        if !Rect::from([0, 0, width, height]).contains_region(self.active_area.into()) {
            return Err(Error::Raw(
                "active area is outside the developed raster".into(),
            ));
        }
        Ok(())
    }
}

/// Instructions for opening a RAW, before the decoder resolves its development.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DevelopmentRequest {
    pub mode: DevelopmentWhiteBalance,
    pub white_balance_override: Option<[f64; 4]>,
}

impl DevelopmentRequest {
    pub fn new(mode: DevelopmentWhiteBalance) -> Self {
        Self {
            mode,
            white_balance_override: None,
        }
    }

    pub fn with_white_balance(mut self, gains: Option<[f64; 4]>) -> Self {
        self.white_balance_override = gains;
        self
    }

    /// Gains to apply, or None to resolve the camera's as-shot gains.
    pub fn white_balance(self) -> Option<[f64; 4]> {
        self.white_balance_override
            .or_else(|| self.mode.white_balance())
    }
}

/// Geometry and camera basis obtained for the requested development.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Development {
    /// WB policy for this acquisition, independent of the four resolved gains.
    pub mode: DevelopmentWhiteBalance,
    pub layout: SourceLayout,
    pub white_balance: [f64; 4],
    pub camera_to_ap1: [[f64; 3]; 3],
}

impl Development {
    /// Describe synthetic camera samples whose raster ends at the active rectangle.
    pub fn synthetic(
        mode: DevelopmentWhiteBalance,
        white_balance: [f64; 4],
        active_area: [u32; 4],
        camera_to_ap1: [[f64; 3]; 3],
    ) -> Self {
        let active = Rect::from(active_area);
        Self {
            mode,
            layout: SourceLayout {
                dimensions: [active.right(), active.bottom()],
                active_area,
            },
            white_balance,
            camera_to_ap1,
        }
    }

    pub fn validate(&self) -> Result<(), Error> {
        super::validate_camera_matrix(glam::DMat3::from_cols_array_2d(&self.camera_to_ap1))?;
        validate_white_balance(self.white_balance)?;
        self.layout.validate()
    }

    /// Camera pixels depend on the applied gains, not on how those gains were chosen.
    #[cfg(feature = "native")]
    pub fn same_pixels(&self, other: &Self) -> bool {
        self.layout == other.layout
            && self.white_balance == other.white_balance
            && self.camera_to_ap1 == other.camera_to_ap1
    }

    /// Inspect the expected development without decoding pixels. The returned handle
    /// has been opened with the same WB request that determines the SDK camera basis.
    #[cfg(feature = "native")]
    pub fn read_header(path: &Path, request: DevelopmentRequest) -> Result<(RawFile, Self), Error> {
        Self::read_header_with(path, None, request)
    }

    #[cfg(feature = "native")]
    pub(super) fn read_header_with(
        path: &Path,
        identity: Option<&super::FileKey>,
        request: DevelopmentRequest,
    ) -> Result<(RawFile, Self), Error> {
        let requested_wb = request.white_balance();
        let raw = match identity {
            Some(identity) => RawFile::open_with_identity(path, identity.clone(), requested_wb)?,
            None => RawFile::open_with_wb(path, requested_wb)?,
        };
        let metadata = &raw.metadata();
        let wb = raw.white_balance(requested_wb.unwrap_or_else(|| metadata.as_shot_wb()));
        let (dimensions, active_area) = raw.source_layout()?;

        let development = Self {
            mode: request.mode,
            layout: SourceLayout {
                dimensions,
                active_area: area_fields(active_area),
            },
            white_balance: wb,
            camera_to_ap1: metadata.camera_to_ap1()?.to_cols_array_2d(),
        };
        development.validate()?;
        Ok((raw, development))
    }

    #[cfg(feature = "native")]
    pub(crate) fn require_decoded(&self, source: &DevelopedSource) -> Result<(), Error> {
        let actual = Self::from_developed(source, self.mode)?;
        if *self != actual {
            return Err(Error::Acquisition(
                "developed RAW differs from its recorded header identity".into(),
            ));
        }
        Ok(())
    }

    /// Describe the frozen result using the raster and basis that consumers actually receive.
    #[cfg(feature = "native")]
    pub fn from_developed(
        source: &DevelopedSource,
        mode: DevelopmentWhiteBalance,
    ) -> Result<Self, Error> {
        Ok(Self {
            mode,
            layout: source.layout()?,
            white_balance: source.white_balance(),
            camera_to_ap1: source.camera_to_ap1().to_cols_array_2d(),
        })
    }
}

#[cfg(feature = "native")]
impl DevelopedSource {
    pub fn layout(&self) -> Result<SourceLayout, Error> {
        let (width, height) = self.dimensions()?;
        Ok(SourceLayout {
            dimensions: [width, height],
            active_area: area_fields(self.area()),
        })
    }
}

#[cfg(feature = "native")]
fn area_fields(area: Rect) -> [u32; 4] {
    [area.x, area.y, area.width, area.height]
}

#[cfg(all(test, feature = "native"))]
mod tests {
    use super::*;

    #[cfg(feature = "gpu")]
    #[test]
    fn header_records_as_shot_policy_even_when_its_gains_are_unity() {
        use super::DevelopmentWhiteBalance::{AsShot, Unity};

        let file = crate::raw::sony_fixture::source_with_as_shot(
            crate::raw::sony_fixture::Order::Little,
            vec![],
            [1, 1, 1],
        );
        let (_, as_shot) =
            Development::read_header(file.path(), DevelopmentRequest::new(AsShot)).unwrap();
        let (_, unity) =
            Development::read_header(file.path(), DevelopmentRequest::new(Unity)).unwrap();
        assert_eq!(as_shot.white_balance, unity.white_balance);
        assert_eq!(as_shot.mode, AsShot);
        assert_eq!(unity.mode, Unity);
        assert_eq!(
            crate::SourceKey::new(file.path(), &as_shot),
            crate::SourceKey::new(file.path(), &unity),
            "identical decoded pixels do not need two cache entries"
        );
    }

    #[cfg(feature = "dng-sdk")]
    #[test]
    fn scanner_dng_without_libraw_identification_develops_only_with_fixed_balance() {
        use crate::dng_fixture::Fixture;
        let file = Fixture {
            linear_rgb: true,
            unique_model_only: Some("  Authored RGB scanner"),
            date_time_original: Some(*b"2025:01:02 09:00:00\0"),
            omit_neutral: true,
            orientation: 6,
            ..Default::default()
        }
        .write();
        // Exercise content identification even when the locator has no extension.
        let path = file.path().with_file_name("scan");
        std::fs::rename(file.path(), &path).unwrap();
        assert!(RawFile::open_uncorrected(&path).is_err());
        let request = DevelopmentRequest::new(DevelopmentWhiteBalance::Unity);
        let (mut raw, header) = Development::read_header(&path, request).unwrap();
        let metadata = raw.metadata();
        assert!(metadata.uses_sdk());
        assert_eq!(metadata.camera_model(), "Authored RGB scanner");
        assert_eq!(metadata.capture_flip().unwrap(), 6);
        assert_eq!(
            (metadata.raw_bps, metadata.colors, metadata.filters),
            (16, 3, 0)
        );
        assert_eq!((metadata.black, metadata.maximum), (64, 4160));
        assert_eq!(
            metadata.capture_time(),
            Some(20250102090000.try_into().unwrap())
        );
        assert_eq!(
            antitone_raw::read_capture_time(&path).unwrap(),
            *metadata.capture_time_bytes()
        );
        assert_eq!(header.layout.active_area, [3, 5, 48, 46]);
        assert_eq!(header.white_balance, UNITY_WB);
        assert!(raw.embedded_thumbnail().unwrap().is_none());
        assert!(raw.camera_image().is_err());

        let scan = DevelopedSource::from_fixture(raw, Some(UNITY_WB)).unwrap();
        header.require_decoded(&scan).unwrap();
        assert_eq!(scan.demosaic_backend(), crate::raw::DemosaicBackend::DngSdk);
        assert_eq!(scan.pixel(20, 20).unwrap().to_array(), [0.25, 0.375, 0.5]);
        assert!(scan.retained_bytes().unwrap() >= 56 * 56 * 12);

        let automatic = DevelopmentRequest::new(DevelopmentWhiteBalance::AsShot);
        let Err(error) = Development::read_header(&path, automatic) else {
            panic!("scanner without AsShotNeutral must not invent a capture balance");
        };
        assert!(error.to_string().contains("AsShotNeutral"), "{error}");
    }

    #[test]
    fn corrected_rw2_header_predicts_the_frozen_raster_not_the_sensor_extent() {
        let file = crate::raw::panasonic_fixture::source(
            Some(crate::raw::panasonic_fixture::distortion()),
            true,
        );
        let wb = Some([1.; 4]);
        let (raw, expected) = Development::read_header(
            file.path(),
            DevelopmentRequest::new(DevelopmentWhiteBalance::Unity).with_white_balance(wb),
        )
        .unwrap();
        assert!(!raw.metadata().uses_sdk());
        assert!(
            raw.camera_image().is_err(),
            "header inspection does not decode"
        );
        assert_ne!(
            expected.layout.dimensions,
            [raw.metadata().width, raw.metadata().height]
        );
        assert_eq!(expected.layout.active_area, [0, 0, 82, 82]);

        let developed = DevelopedSource::from_fixture(raw, wb).unwrap();
        assert!(developed.camera_image().unwrap().is_continuous());
        let actual =
            Development::from_developed(&developed, DevelopmentWhiteBalance::Unity).unwrap();
        assert_eq!(actual.layout.dimensions, [82; 2]);
        assert_eq!(actual, expected);
    }
}
