//! Source descriptions for header inspection, developed pixels and acquisition requests.
use crate::{Error, geometry::SourceRegion, project::UNITY_WB};
#[cfg(feature = "raw")]
use crate::{
    raw::{RawFile, Rect},
    scan::DevelopedSource,
};
use serde::{Deserialize, Serialize};
#[cfg(feature = "raw")]
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DevelopmentWhiteBalance {
    Unity,
    AsShot,
}

impl DevelopmentWhiteBalance {
    pub fn for_input(input: impl Into<crate::processing::InputInterpretation>) -> Self {
        if input.into().is_negative() {
            Self::Unity
        } else {
            Self::AsShot
        }
    }

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub(crate) fn from_white_balance(gains: Option<[f64; 4]>) -> Self {
        if gains == Some(UNITY_WB) {
            Self::Unity
        } else {
            Self::AsShot
        }
    }

    pub fn white_balance(self) -> Option<[f64; 4]> {
        match self {
            Self::Unity => Some(UNITY_WB),
            Self::AsShot => None,
        }
    }
}

pub(crate) fn validate_white_balance(gains: [f64; 4]) -> Result<(), Error> {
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
        if !SourceRegion::from([0, 0, width, height]).contains_region(self.active_area.into()) {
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
        let active = SourceRegion::from(active_area);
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

    pub(crate) fn validate(&self) -> Result<(), Error> {
        crate::processing::validate_camera_matrix(glam::DMat3::from_cols_array_2d(
            &self.camera_to_ap1,
        ))?;
        validate_white_balance(self.white_balance)?;
        self.layout.validate()
    }

    /// Camera pixels depend on the applied gains, not on how those gains were chosen.
    #[cfg(feature = "raw")]
    pub(crate) fn same_pixels(&self, other: &Self) -> bool {
        self.layout == other.layout
            && self.white_balance == other.white_balance
            && self.camera_to_ap1 == other.camera_to_ap1
    }

    /// Inspect the expected development without decoding pixels. The returned handle
    /// has been opened with the same WB request that determines the SDK camera basis.
    #[cfg(feature = "raw")]
    pub fn read_header(path: &Path, request: DevelopmentRequest) -> Result<(RawFile, Self), Error> {
        Self::read_header_with(path, None, request)
    }

    #[cfg(feature = "raw")]
    pub(super) fn read_header_with(
        path: &Path,
        identity: Option<&super::FileKey>,
        request: DevelopmentRequest,
    ) -> Result<(RawFile, Self), Error> {
        let mode = request.mode;
        let requested_wb = request
            .white_balance_override
            .or_else(|| mode.white_balance());
        let raw = match identity {
            Some(identity) => RawFile::open_with_identity(path, identity.clone(), requested_wb)?,
            None => RawFile::open_with_wb(path, requested_wb)?,
        };
        let metadata = &raw.metadata();
        let wb = raw.white_balance(requested_wb.unwrap_or_else(|| metadata.as_shot_wb()));
        let (dimensions, active_area) = raw.source_layout()?;

        let development = Self {
            mode,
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

    #[cfg(all(feature = "gpu", feature = "raw"))]
    pub(crate) fn require_decoded(&self, source: &DevelopedSource) -> Result<(), Error> {
        let actual = Self::from_developed(source, self.mode)?;
        if *self != actual {
            return Err(Error::Project(
                "developed RAW differs from its recorded header identity".into(),
            ));
        }
        Ok(())
    }

    /// Describe the frozen result using the raster and basis that consumers actually receive.
    #[cfg(feature = "raw")]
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

#[cfg(feature = "raw")]
impl DevelopedSource {
    pub fn layout(&self) -> Result<SourceLayout, Error> {
        let (width, height) = self.dimensions()?;
        Ok(SourceLayout {
            dimensions: [width, height],
            active_area: area_fields(self.area()),
        })
    }
}

#[cfg(feature = "raw")]
fn area_fields(area: Rect) -> [u32; 4] {
    [area.x, area.y, area.width, area.height]
}

#[cfg(all(test, feature = "raw"))]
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
        let (as_shot, _) = crate::photo_acquisition::open_source(file.path(), None).unwrap();
        let (unity, _) = crate::photo_acquisition::open_source(file.path(), Some([1.; 4])).unwrap();
        assert_eq!(
            as_shot.development.white_balance,
            unity.development.white_balance
        );
        assert_eq!(as_shot.development.mode, AsShot);
        assert_eq!(unity.development.mode, Unity);
        assert_eq!(
            crate::source::SourceKey::new(file.path(), &as_shot.development),
            crate::source::SourceKey::new(file.path(), &unity.development),
            "identical decoded pixels do not need two cache entries"
        );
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

        let developed = DevelopedSource::from_raw(raw, wb).unwrap();
        assert!(developed.camera_image().unwrap().is_continuous());
        let actual =
            Development::from_developed(&developed, DevelopmentWhiteBalance::Unity).unwrap();
        assert_eq!(actual.layout.dimensions, [82; 2]);
        assert_eq!(actual, expected);
    }
}
