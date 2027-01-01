//! Identity shared by capture acquisition and retained pixel storage.
use super::{FileKey, identity::CaptureFile};
use crate::{CaptureInfo, CaptureProxy, LoadedCapture};
use std::path::Path;

/// Capture identity; grade/crop/correction/target/priority and PhotoId are excluded.
#[derive(Clone, Debug)]
pub struct CaptureKey {
    file: CaptureFile,
    info: CaptureInfo,
}

impl CaptureKey {
    /// Capture identity when opening a RAW. Reuse the key for acquisitions in that session.
    pub fn new(path: &Path, info: &CaptureInfo) -> Self {
        let locator = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
        };
        Self::for_load(&locator, FileKey::new(&locator), info)
    }

    pub fn for_load(path: &Path, file: FileKey, info: &CaptureInfo) -> Self {
        Self::from_file(CaptureFile::new(path.to_path_buf(), file), info.clone())
    }

    pub fn from_file(file: CaptureFile, info: CaptureInfo) -> Self {
        Self { file, info }
    }

    pub fn path(&self) -> &Path {
        &self.file.locator
    }

    pub fn file(&self) -> &FileKey {
        &self.file.key
    }

    pub fn info(&self) -> &CaptureInfo {
        &self.info
    }

    pub fn capture(path: &Path, info: &CaptureInfo) -> Option<Self> {
        let locator = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().ok()?.join(path)
        };
        Some(Self::for_load(&locator, FileKey::new(&locator), info))
    }

    pub fn matches(&self, capture: &LoadedCapture) -> bool {
        self.file() == capture.file() && self.info() == capture.info()
    }

    pub fn matches_proxy(&self, proxy: &CaptureProxy) -> bool {
        proxy.matches_provenance(self.file(), self.info())
    }
}

impl PartialEq for CaptureKey {
    fn eq(&self, other: &Self) -> bool {
        self.file.key == other.file.key && self.info == other.info
    }
}
