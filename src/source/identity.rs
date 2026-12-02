#[cfg(feature = "project")]
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The captured locator of an immutable RAW, shared by source consumers and caches.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "project", derive(Serialize, Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub(crate) struct FileKey {
    pub(crate) path: PathBuf,
}

impl FileKey {
    pub(crate) fn new(path: &Path) -> Self {
        Self {
            path: path.canonicalize().unwrap_or_else(|_| path.to_path_buf()),
        }
    }

    #[cfg(feature = "editor")]
    pub(crate) fn from_locator(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
        }
    }
}
