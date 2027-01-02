//! Identity shared by capture acquisition and retained pixel storage.
use super::FileKey;
use crate::{CaptureInfo, CaptureProxy, LoadedCapture};
use std::path::Path;

/// Capture identity; grade/crop/correction/target/priority and PhotoId are excluded.
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureKey {
    file: FileKey,
    info: CaptureInfo,
}

impl CaptureKey {
    pub fn new(path: &Path, info: &CaptureInfo) -> Self {
        Self::from_file(FileKey::new(path), info.clone())
    }

    pub fn from_file(file: FileKey, info: CaptureInfo) -> Self {
        Self { file, info }
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    pub fn file(&self) -> &FileKey {
        &self.file
    }

    pub fn info(&self) -> &CaptureInfo {
        &self.info
    }

    pub fn matches(&self, capture: &LoadedCapture) -> bool {
        self.file() == capture.file() && self.info == capture.info()
    }

    pub fn matches_proxy(&self, proxy: &CaptureProxy) -> bool {
        proxy.matches_provenance(self.file(), self.info())
    }
}
