//! Identity shared by source acquisition and retained pixel storage.
use super::{FileKey, identity::SourceFile};
use crate::{CapturedSource, SourceInfo, SourceProxy};
use std::path::Path;

/// Source identity; grade/crop/correction/target/priority and SourceId are excluded.
#[derive(Clone, Debug)]
pub struct SourceKey {
    file: SourceFile,
    info: SourceInfo,
}

impl SourceKey {
    /// Capture identity when opening a source. Reuse the key for acquisitions in that session.
    pub fn new(path: &Path, source: &SourceInfo) -> Self {
        let locator = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().map_or_else(|_| path.to_path_buf(), |cwd| cwd.join(path))
        };
        Self::for_load(&locator, FileKey::new(&locator), source)
    }

    pub fn for_load(path: &Path, file: FileKey, source: &SourceInfo) -> Self {
        Self::from_file(SourceFile::new(path.to_path_buf(), file), source.clone())
    }

    pub fn from_file(file: SourceFile, info: SourceInfo) -> Self {
        Self { file, info }
    }

    pub fn path(&self) -> &Path {
        &self.file.locator
    }

    pub fn file(&self) -> &FileKey {
        &self.file.key
    }

    pub fn info(&self) -> &SourceInfo {
        &self.info
    }

    pub fn capture(path: &Path, source: &SourceInfo) -> Option<Self> {
        let locator = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().ok()?.join(path)
        };
        Some(Self::for_load(&locator, FileKey::new(&locator), source))
    }

    pub fn matches(&self, source: &CapturedSource) -> bool {
        self.file() == source.file() && self.info() == source.info()
    }

    pub fn matches_proxy(&self, proxy: &SourceProxy) -> bool {
        proxy.matches_provenance(self.file(), self.info())
    }
}

impl PartialEq for SourceKey {
    fn eq(&self, other: &Self) -> bool {
        self.file.key == other.file.key && self.info == other.info
    }
}
