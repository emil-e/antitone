use super::{Result, require};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The photographic input, before the photo's orientation, framing and edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Source {
    Capture(Capture),
}

impl Source {
    pub fn capture(path: PathBuf) -> Self {
        Self::Capture(Capture {
            path,
            starting_ev: None,
        })
    }

    pub fn file_name(&self) -> Option<&std::ffi::OsStr> {
        let Source::Capture(capture) = self;
        capture.path.file_name()
    }

    pub(super) fn validate(&self) -> Result<()> {
        for capture in self.captures() {
            require(!capture.path.as_os_str().is_empty(), "empty capture path")?;
        }
        Ok(())
    }

    pub fn captures(&self) -> impl Iterator<Item = &Capture> {
        match self {
            Self::Capture(capture) => std::iter::once(capture),
        }
    }

    pub fn captures_mut(&mut self) -> impl Iterator<Item = &mut Capture> {
        match self {
            Self::Capture(capture) => std::iter::once(capture),
        }
    }
}

/// A reference to a RAW file, resolved relative to its project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub path: PathBuf,
    /// Resolved Digital brightness baseline. Zero is distinct from an unresolved baseline.
    #[serde(default, skip_serializing_if = "starting_ev_is_missing")]
    pub starting_ev: Option<f64>,
}

fn starting_ev_is_missing(ev: &Option<f64>) -> bool {
    !ev.is_some_and(f64::is_finite)
}

impl Capture {
    pub fn resolve(&self, project_path: Option<&Path>) -> PathBuf {
        match project_path.and_then(Path::parent) {
            Some(parent) if self.path.is_relative() => parent.join(&self.path),
            _ => self.path.clone(),
        }
    }
}
