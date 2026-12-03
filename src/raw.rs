//! Core adapters for native RAW development, source geometry and working colour.
use std::path::Path;

use antitone_raw::CameraBasis;
use glam::{DMat3, DVec3};

use crate::{
    Error,
    color::{AP1_TO_XYZ, BRADFORD},
    source::FileKey,
};

pub use crate::geometry::SourceRegion as Rect;
#[cfg(feature = "project")]
pub(crate) use antitone_raw::EmbeddedThumbnail;
pub(crate) use antitone_raw::FrozenRaw;
pub use antitone_raw::NativeMetadata;
#[cfg(feature = "gpu")]
pub use antitone_raw::demosaic;
pub use antitone_raw::{
    DemosaicBackend, DevelopmentPriority, SonyLensData, SonyLensDataStatus, version,
};

#[cfg(all(test, feature = "gpu", feature = "project", feature = "render"))]
mod highlights_observation;
#[cfg(all(feature = "gpu", feature = "project"))]
mod source_preview;
#[cfg(all(feature = "gpu", feature = "project"))]
pub use source_preview::{SourcePreview, SourceWhiteBalance};

#[cfg(test)]
pub(crate) use crate::raw_fixture as fixture;
#[cfg(test)]
#[path = "../tests/support/panasonic_fixture.rs"]
pub(crate) mod panasonic_fixture;
#[cfg(all(test, feature = "project"))]
#[path = "../tests/support/sony_fixture.rs"]
pub(crate) mod sony_fixture;

#[cfg(test)]
mod tests;

const SRGB_TO_XYZ: DMat3 = DMat3::from_cols(
    DVec3::new(0.4124564, 0.2126729, 0.0193339),
    DVec3::new(0.3575761, 0.7151522, 0.1191920),
    DVec3::new(0.1804375, 0.0721750, 0.9503041),
);

#[derive(Clone, Copy, Debug)]
pub struct Metadata(antitone_raw::Metadata);

impl From<antitone_raw::Metadata> for Metadata {
    fn from(metadata: antitone_raw::Metadata) -> Self {
        Self(metadata)
    }
}

impl std::ops::Deref for Metadata {
    type Target = antitone_raw::Metadata;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Metadata {
    #[cfg(feature = "project")]
    pub fn capture_time(&self) -> Option<crate::project::CaptureTime> {
        crate::project::CaptureTime::from_exif(self.capture_time_bytes())
    }

    pub fn camera_to_srgb(&self) -> DMat3 {
        match self.camera_basis() {
            CameraBasis::LinearSrgb(camera) => camera,
            CameraBasis::XyzD50 { camera, .. } => {
                SRGB_TO_XYZ.inverse()
                    * adaptation(dng_white(), DVec3::new(0.95047, 1., 1.08883))
                    * camera
            }
        }
    }

    pub fn camera_to_ap1(&self) -> Result<DMat3, Error> {
        camera_to_ap1(self.camera_basis())
    }

    pub fn image_area(&self) -> Result<Rect, Error> {
        Ok(self.0.image_area()?.into())
    }

    pub fn native_image_area(&self) -> Result<Rect, Error> {
        Ok(self.0.native_image_area()?.into())
    }

    pub fn photo_orientation(&self) -> Result<crate::geometry::PhotoOrientation, Error> {
        photo_orientation_from_libraw_flip(self.capture_flip()?)
    }
}

fn dng_white() -> DVec3 {
    // The DNG SDK PCS uses this exact D50 chromaticity.
    DVec3::new(0.3457 / 0.3585, 1., (1. - 0.3457 - 0.3585) / 0.3585)
}

fn adaptation(source: DVec3, target: DVec3) -> DMat3 {
    BRADFORD.inverse() * DMat3::from_diagonal((BRADFORD * target) / (BRADFORD * source)) * BRADFORD
}

fn camera_to_ap1(basis: CameraBasis) -> Result<DMat3, Error> {
    let target_white = AP1_TO_XYZ * DVec3::ONE;
    match basis {
        CameraBasis::XyzD50 { camera, .. } => {
            let matrix = AP1_TO_XYZ.inverse() * adaptation(dng_white(), target_white) * camera;
            crate::processing::validate_camera_matrix(matrix)?;
            Ok(matrix)
        }
        CameraBasis::LinearSrgb(camera) => {
            if !camera.is_finite() || camera.determinant().abs() < 1e-8 {
                return Err(Error::Raw("invalid camera-to-sRGB matrix".into()));
            }
            let source_white = DVec3::new(0.95047, 1.0, 1.08883);
            Ok(
                AP1_TO_XYZ.inverse()
                    * adaptation(source_white, target_white)
                    * SRGB_TO_XYZ
                    * camera,
            )
        }
    }
}

/// LibRaw stores TIFF orientation as dcraw's `"50132467"` flip table. The composition
/// model's turns and flips represent all eight orientations, including mirrored and
/// transposed sources, so no recorded orientation is rejected.
fn photo_orientation_from_libraw_flip(
    flip: i32,
) -> Result<crate::geometry::PhotoOrientation, Error> {
    use crate::geometry::{Flips, PhotoOrientation, QuarterTurns};
    const MIRROR: Flips = Flips {
        horizontal: true,
        vertical: false,
    };
    let (turns, flips) = match flip {
        0 => (QuarterTurns::Zero, Flips::default()), // TIFF 1
        1 => (QuarterTurns::Zero, MIRROR),           // TIFF 2: mirror
        2 => (
            QuarterTurns::Zero,
            Flips {
                horizontal: false,
                vertical: true,
            },
        ), // TIFF 4
        3 => (QuarterTurns::Two, Flips::default()),  // TIFF 3: 180 degrees
        4 => (QuarterTurns::One, MIRROR),            // TIFF 5: transpose
        5 => (QuarterTurns::Three, Flips::default()), // TIFF 8: 270 degrees
        6 => (QuarterTurns::One, Flips::default()),  // TIFF 6: 90 degrees
        7 => (QuarterTurns::Three, MIRROR),          // TIFF 7: transverse
        _ => return Err(Error::Raw("unknown RAW orientation code".into())),
    };
    Ok(PhotoOrientation { turns, flips })
}

/// A worker-local decoder with its core-owned immutable source locator.
pub struct RawFile {
    native: antitone_raw::RawFile,
    pub(crate) file: FileKey,
}

impl RawFile {
    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::open_with_wb(path, None)
    }

    pub fn open_uncorrected(path: &Path) -> Result<Self, Error> {
        let file = FileKey::new(path);
        let native = antitone_raw::RawFile::open_uncorrected(path)?;
        Ok(Self { native, file })
    }

    pub(crate) fn open_with_wb(path: &Path, wb: Option<[f64; 4]>) -> Result<Self, Error> {
        let file = FileKey::new(path);
        let native = antitone_raw::RawFile::open_with_wb(path, wb)?;
        Ok(Self { native, file })
    }

    pub fn metadata(&self) -> Metadata {
        self.native.metadata().into()
    }

    #[cfg(feature = "project")]
    pub(crate) fn embedded_thumbnail(&mut self) -> Result<Option<EmbeddedThumbnail>, Error> {
        Ok(self.native.embedded_thumbnail()?)
    }

    pub(crate) fn source_layout(&self) -> Result<([u32; 2], Rect), Error> {
        let (size, area) = self.native.source_layout()?;
        Ok((size, area.into()))
    }

    pub(crate) fn white_balance(&self, requested: [f64; 4]) -> [f64; 4] {
        self.native.white_balance(requested)
    }

    pub fn set_development_priority(&mut self, priority: DevelopmentPriority) {
        self.native.set_development_priority(priority);
    }

    pub fn set_development_share(&mut self, share: usize) {
        self.native.set_development_share(share);
    }

    #[cfg(all(feature = "gpu", feature = "project"))]
    pub(crate) fn ensure_unpacked(&mut self) -> Result<(), Error> {
        Ok(self.native.ensure_unpacked()?)
    }

    pub fn demosaic_backend(&self) -> Option<DemosaicBackend> {
        self.native.demosaic_backend()
    }

    #[cfg(feature = "gpu")]
    pub fn set_demosaicer(&mut self, demosaicer: Option<std::sync::Arc<demosaic::Demosaicer>>) {
        self.native.set_demosaicer(demosaicer);
    }

    pub fn develop_camera(&mut self, white_balance: [f64; 4]) -> Result<Developed<'_>, Error> {
        Ok(Developed(self.native.develop_camera(white_balance)?))
    }

    pub fn develop_srgb_reference(
        &mut self,
        white_balance: [f64; 4],
    ) -> Result<Developed<'_>, Error> {
        Ok(Developed(
            self.native.develop_srgb_reference(white_balance)?,
        ))
    }

    pub(crate) fn freeze(self) -> Result<FrozenRaw, Error> {
        Ok(self.native.freeze()?)
    }

    pub fn camera_image(&self) -> Result<Developed<'_>, Error> {
        Ok(Developed(self.native.camera_image()?))
    }
}

/// Camera samples borrowed from their decoder or immutable source lease.
pub struct Developed<'a>(pub(crate) antitone_raw::Developed<'a>);

impl<'a> std::ops::Deref for Developed<'a> {
    type Target = antitone_raw::Developed<'a>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl Developed<'_> {
    pub fn sample_mean(&self, area: Rect, matrix: DMat3) -> Result<DVec3, Error> {
        if area.width == 0
            || area.height == 0
            || area
                .x
                .checked_add(area.width)
                .is_none_or(|v| v > self.width)
            || area
                .y
                .checked_add(area.height)
                .is_none_or(|v| v > self.height)
        {
            return Err(Error::Raw(
                "sampling rectangle outside developed image".into(),
            ));
        }
        let mut rows = Vec::with_capacity(area.height as usize);
        for y in area.y..area.y + area.height {
            let mut row = Vec::with_capacity(area.width as usize);
            for x in area.x..area.x + area.width {
                row.push(matrix * self.pixel(x, y)?);
            }
            rows.push(crate::sampling::mean(&row)?);
        }
        crate::sampling::mean(&rows)
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn read_codes(&self, area: Rect) -> Result<Vec<[u16; 4]>, Error> {
        Ok(self.0.read_codes(area.into())?)
    }

    pub fn copy_samples(
        &self,
        area: Rect,
        output: &mut [[f32; 4]],
        stride: usize,
    ) -> Result<(), Error> {
        Ok(self.0.copy_samples(area.into(), output, stride)?)
    }

    pub fn pixel(&self, x: u32, y: u32) -> Result<DVec3, Error> {
        Ok(self.0.pixel(x, y)?)
    }

    pub fn pixel_codes(&self, x: u32, y: u32) -> Result<[u16; 4], Error> {
        Ok(self.0.pixel_codes(x, y)?)
    }

    pub fn pixel_samples(&self, x: u32, y: u32) -> Result<[f32; 4], Error> {
        Ok(self.0.pixel_samples(x, y)?)
    }
}
