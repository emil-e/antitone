//! Native decoder handle paired with captured source identity.
use crate::{Error, FileKey, camera_basis};
use glam::DMat3;
use std::path::Path;

pub(crate) use antitone_raw::FrozenRaw;
pub use antitone_raw::Rect;
pub use antitone_raw::demosaic;
pub use antitone_raw::{
    DEVELOPMENT_REVISION, DemosaicBackend, Developed, DevelopmentPriority, NativeMetadata,
    SonyLensData, SonyLensDataStatus, version,
};
pub use antitone_raw::{EmbeddedThumbnail, ThumbnailFormat};

#[cfg(test)]
pub(crate) use crate::{panasonic_fixture, raw_fixture as fixture, sony_fixture};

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
    pub fn capture_time(&self) -> Option<crate::CaptureTime> {
        crate::CaptureTime::from_exif(self.capture_time_bytes())
    }

    pub fn camera_to_srgb(&self) -> DMat3 {
        camera_basis::camera_to_srgb(self.camera_basis())
    }

    pub fn camera_to_ap1(&self) -> Result<DMat3, Error> {
        camera_basis::camera_to_ap1(self.camera_basis())
    }
}

/// A worker-local decoder with its captured file identity.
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

    pub fn open_with_wb(path: &Path, wb: Option<[f64; 4]>) -> Result<Self, Error> {
        Self::open_with_identity(path, FileKey::new(path), wb)
    }

    pub(crate) fn open_with_identity(
        path: &Path,
        file: FileKey,
        wb: Option<[f64; 4]>,
    ) -> Result<Self, Error> {
        let native = antitone_raw::RawFile::open_with_wb(path, wb)?;
        Ok(Self { native, file })
    }

    pub fn file_key(&self) -> &FileKey {
        &self.file
    }

    pub fn metadata(&self) -> Metadata {
        self.native.metadata().into()
    }

    pub(crate) fn embedded_thumbnail(&mut self) -> Result<Option<EmbeddedThumbnail>, Error> {
        // Match the metering proxy rather than preferring tiny thumbnails with uncertain framing.
        Ok(self
            .native
            .embedded_thumbnail(crate::CameraPixels::MAX_EDGE)?)
    }

    pub(crate) fn source_layout(&self) -> Result<([u32; 2], Rect), Error> {
        Ok(self.native.source_layout()?)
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

    pub(crate) fn ensure_unpacked(&mut self) -> Result<(), Error> {
        Ok(self.native.ensure_unpacked()?)
    }

    pub fn demosaic_backend(&self) -> Option<DemosaicBackend> {
        self.native.demosaic_backend()
    }

    pub fn set_bayer(&mut self, bayer: demosaic::Bayer) {
        self.native.set_bayer(bayer);
    }

    #[cfg(any(test, feature = "test-fixtures"))]
    pub fn develop_fixture(&mut self, wb: [f64; 4]) -> Result<Developed<'_>, Error> {
        Ok(self.native.develop_fixture(wb)?)
    }

    pub fn develop_camera(&mut self, white_balance: [f64; 4]) -> Result<Developed<'_>, Error> {
        Ok(self.native.develop_camera(white_balance)?)
    }

    pub fn develop_srgb_reference(
        &mut self,
        white_balance: [f64; 4],
    ) -> Result<Developed<'_>, Error> {
        Ok(self.native.develop_srgb_reference(white_balance)?)
    }

    pub(crate) fn freeze(self) -> Result<FrozenRaw, Error> {
        Ok(self.native.freeze()?)
    }

    pub fn camera_image(&self) -> Result<Developed<'_>, Error> {
        Ok(self.native.camera_image()?)
    }
}
