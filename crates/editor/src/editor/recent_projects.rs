use super::Editor;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const LIMIT: usize = 3;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub(super) struct RecentProject {
    pub path: PathBuf,
    pub last_used: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(transparent)]
pub(super) struct RecentProjects(Vec<RecentProject>);

impl RecentProjects {
    pub fn from_preference(raw: &RawValue) -> Self {
        let Ok(entries) = serde_json::from_str::<Vec<&RawValue>>(raw.get()) else {
            return Self::default();
        };
        let mut recent = Vec::new();
        for entry in entries {
            let Ok(entry) = serde_json::from_str::<RecentProject>(entry.get()) else {
                continue;
            };
            if entry.path.is_absolute()
                && !recent.iter().any(|r: &RecentProject| r.path == entry.path)
            {
                recent.push(entry);
                if recent.len() == LIMIT {
                    break;
                }
            }
        }
        Self(recent)
    }

    pub fn entries(&self) -> &[RecentProject] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn record(&mut self, path: &Path, last_used: u64) {
        // The preference file stores paths as JSON strings. A native path which
        // cannot be encoded must not prevent unrelated preferences from being saved.
        if !path.is_absolute() || path.to_str().is_none() {
            return;
        }
        self.0.retain(|entry| entry.path != path);
        self.0.insert(
            0,
            RecentProject {
                path: path.to_owned(),
                last_used,
            },
        );
        self.0.truncate(LIMIT);
    }
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Editor {
    pub(super) fn record_recent_project(&mut self, path: Option<&Path>) {
        if let Some(path) = path {
            self.preferences.recent_projects.record(path, now());
            self.persist_preferences();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn using_a_project_moves_it_to_the_front_without_a_duplicate() {
        let mut recent = RecentProjects::default();
        let root = std::env::temp_dir();
        let paths = ["first", "second", "third", "fourth"].map(|name| root.join(name));
        for (index, path) in paths.iter().enumerate() {
            recent.record(path, index as u64);
        }
        recent.record(&paths[2], 7);
        assert_eq!(
            recent
                .entries()
                .iter()
                .map(|r| r.path.as_path())
                .collect::<Vec<_>>(),
            [&paths[2], &paths[3], &paths[1]]
        );
        assert_eq!(recent.entries()[0].last_used, 7);
    }
}
