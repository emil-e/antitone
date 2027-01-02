#[cfg(feature = "metadata")]
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Path identity shared by capture consumers and caches. Canonical when available.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "metadata", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "metadata", serde(deny_unknown_fields))]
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
}
