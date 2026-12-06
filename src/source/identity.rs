#[cfg(feature = "project")]
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Path identity shared by source consumers and caches. Canonical when available.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "project", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct FileKey {
    pub(crate) path: PathBuf,
}

impl FileKey {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn retained_path_bytes(&self) -> usize {
        self.path.capacity()
    }

    pub fn new(path: &Path) -> Self {
        Self {
            path: path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
        }
    }

    pub fn from_locator(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
        }
    }
}

/// The path a caller asked to open and the identity already captured for reuse.
#[cfg(feature = "project")]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SourceFile {
    pub locator: PathBuf,
    pub key: FileKey,
}

#[cfg(feature = "project")]
impl SourceFile {
    pub fn new(locator: PathBuf, key: FileKey) -> Self {
        Self { locator, key }
    }
}
