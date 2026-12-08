//! Identity shared by source acquisition and retained pixel storage.
use super::{FileKey, identity::SourceFile};
use crate::{CameraPixels, DevelopedSource, Development};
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

    pub fn from_file(file: SourceFile, development: Development) -> Self {
        Self { file, development }
    }

    pub fn path(&self) -> &Path {
        &self.file.locator
    }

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

    pub fn matches(&self, source: &DevelopedSource) -> bool {
        Development::from_developed(source, self.development.mode)
            .is_ok_and(|actual| self.development == actual)
    }

    pub fn matches_proxy(&self, proxy: &CameraPixels) -> bool {
        let [width, height] = proxy.dimensions();
        width > 0
            && height > 0
            && width <= CameraPixels::MAX_EDGE
            && height <= CameraPixels::MAX_EDGE
            && proxy.pixels().len() == width as usize * height as usize
            && proxy.camera_to_ap1().to_cols_array_2d() == self.development.camera_to_ap1
    }
}

impl PartialEq for SourceKey {
    fn eq(&self, other: &Self) -> bool {
        self.file.key == other.file.key && self.development.same_pixels(&other.development)
    }
}
