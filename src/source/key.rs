//! Identity shared by source acquisition and retained pixel storage.
use super::FileKey;
use crate::{
    scan::{CameraPixels, DevelopedSource},
    source::Development,
};
use std::path::{Path, PathBuf};

/// Capture before development; grade/crop/correction/target/priority and SourceId are excluded.
#[derive(Clone, Debug)]
pub struct SourceKey {
    pub(super) locator: PathBuf,
    pub(super) file: FileKey,
    pub(super) source: Development,
}

impl SourceKey {
    /// Capture identity when opening a source. Reuse the key for acquisitions in that session.
    pub fn new(path: &Path, source: &Development) -> Self {
        let locator = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
        };
        Self::for_load(&locator, FileKey::new(&locator), source)
    }

    pub fn for_load(path: &Path, file: FileKey, source: &Development) -> Self {
        Self {
            locator: path.to_path_buf(),
            file,
            source: source.clone(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.locator
    }

    #[cfg(feature = "gpu")]
    pub fn file(&self) -> &FileKey {
        &self.file
    }

    pub fn development(&self) -> &Development {
        &self.source
    }

    pub fn capture(path: &Path, source: &Development) -> Option<Self> {
        let locator = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().ok()?.join(path)
        };
        Some(Self::for_load(&locator, FileKey::new(&locator), source))
    }

    pub(crate) fn matches(&self, source: &DevelopedSource) -> bool {
        Development::from_developed(source, self.source.mode)
            .is_ok_and(|actual| self.source == actual)
    }

    pub(super) fn matches_proxy(&self, proxy: &CameraPixels) -> bool {
        proxy.width > 0
            && proxy.height > 0
            && proxy.width <= CameraPixels::MAX_EDGE
            && proxy.height <= CameraPixels::MAX_EDGE
            && proxy.pixels.len() == proxy.width as usize * proxy.height as usize
            && proxy.matrix.to_cols_array_2d() == self.source.camera_to_ap1
    }
}

impl PartialEq for SourceKey {
    fn eq(&self, other: &Self) -> bool {
        self.file == other.file && self.source.same_pixels(&other.source)
    }
}
