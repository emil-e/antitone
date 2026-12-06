//! Identity shared by source acquisition and retained pixel storage.
use super::{FileKey, identity::SourceFile};
use crate::{
    scan::{CameraPixels, DevelopedSource},
    source::Development,
};
use std::path::Path;

/// Capture before development; grade/crop/correction/target/priority and SourceId are excluded.
#[derive(Clone, Debug)]
pub struct SourceKey {
    file: SourceFile,
    development: Development,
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
        Self::from_file(SourceFile::new(path.to_path_buf(), file), source.clone())
    }

    pub(crate) fn from_file(file: SourceFile, development: Development) -> Self {
        Self { file, development }
    }

    pub fn path(&self) -> &Path {
        &self.file.locator
    }

    #[cfg(feature = "gpu")]
    pub fn file(&self) -> &FileKey {
        &self.file.key
    }

    pub fn development(&self) -> &Development {
        &self.development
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
        Development::from_developed(source, self.development.mode)
            .is_ok_and(|actual| self.development == actual)
    }

    pub(crate) fn matches_proxy(&self, proxy: &CameraPixels) -> bool {
        proxy.width > 0
            && proxy.height > 0
            && proxy.width <= CameraPixels::MAX_EDGE
            && proxy.height <= CameraPixels::MAX_EDGE
            && proxy.pixels.len() == proxy.width as usize * proxy.height as usize
            && proxy.matrix.to_cols_array_2d() == self.development.camera_to_ap1
    }
}

impl PartialEq for SourceKey {
    fn eq(&self, other: &Self) -> bool {
        self.file.key == other.file.key && self.development.same_pixels(&other.development)
    }
}
