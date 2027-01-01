use super::{
    Editor,
    cache_limits::{self, CacheLimits},
    panels::{self, ApplicationModal},
    recent_projects::RecentProjects,
    roll_panel, ui,
};
use crate::capture::capture_proxies::disk;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use std::{collections::BTreeMap, io::Write, path::PathBuf};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct Preferences {
    version: u32,
    pub(super) sections: BTreeMap<String, bool>,
    pub(super) scopes_visible: bool,
    pub(super) scope_height_ratio: f32,
    pub(super) filmstrip_height: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) cache_limits: Option<CacheLimits>,
    disk_cache_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) export_folder: Option<PathBuf>,
    #[serde(skip_serializing_if = "RecentProjects::is_empty")]
    pub(super) recent_projects: RecentProjects,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            version: VERSION,
            sections: BTreeMap::new(),
            scopes_visible: true,
            scope_height_ratio: super::scopes::DEFAULT_HEIGHT_RATIO,
            filmstrip_height: 140.,
            cache_limits: None,
            disk_cache_bytes: disk::DEFAULT_BYTES,
            export_folder: None,
            recent_projects: RecentProjects::default(),
        }
    }
}

fn version() -> u32 {
    VERSION
}

// Decode the version strictly. Keep the settings as raw JSON so a bad value,
// including a number outside the parser's range, cannot veto its siblings.
#[derive(Deserialize)]
struct StoredPreferences<'a> {
    #[serde(default = "version")]
    version: u32,
    #[serde(borrow)]
    sections: Option<&'a RawValue>,
    #[serde(borrow)]
    scopes_visible: Option<&'a RawValue>,
    #[serde(borrow)]
    scope_height_ratio: Option<&'a RawValue>,
    #[serde(borrow)]
    filmstrip_height: Option<&'a RawValue>,
    #[serde(borrow)]
    cache_limits: Option<&'a RawValue>,
    #[serde(borrow)]
    disk_cache_bytes: Option<&'a RawValue>,
    #[serde(borrow)]
    export_folder: Option<&'a RawValue>,
    #[serde(borrow)]
    recent_projects: Option<&'a RawValue>,
}

type Fields<'a> = BTreeMap<String, &'a RawValue>;

fn decode<'a, T: Deserialize<'a>>(raw: &'a RawValue) -> Option<T> {
    serde_json::from_str(raw.get()).ok()
}

impl Preferences {
    fn read(content: &str, cache_defaults: CacheLimits) -> Result<Self> {
        // Serde also accepts positional arrays for structs; the preference file is keyed.
        if !content.trim_ascii_start().starts_with('{') {
            return Err("UI preferences must be a JSON object".into());
        }
        let stored: StoredPreferences<'_> = serde_json::from_str(content)?;
        if stored.version != VERSION {
            return Err(format!("unsupported UI preferences version {}", stored.version).into());
        }

        let defaults = Self::default();
        let sections = stored
            .sections
            .and_then(decode::<Fields<'_>>)
            .into_iter()
            .flatten()
            .filter_map(|(name, raw)| Some((name, decode(raw)?)))
            .collect();
        let cache_limits = stored
            .cache_limits
            .and_then(decode::<Fields<'_>>)
            .map(|limits| {
                let read_limit = |key, fallback| {
                    limits
                        .get(key)
                        .copied()
                        .and_then(decode)
                        .map_or(fallback, cache_limits::whole_mib)
                };
                CacheLimits {
                    cpu_bytes: read_limit("cpu_bytes", cache_defaults.cpu_bytes),
                    gpu_bytes: read_limit("gpu_bytes", cache_defaults.gpu_bytes),
                }
            });
        Ok(Self {
            sections,
            scopes_visible: stored
                .scopes_visible
                .and_then(decode)
                .unwrap_or(defaults.scopes_visible),
            scope_height_ratio: stored
                .scope_height_ratio
                .and_then(decode::<f32>)
                .filter(|ratio| ratio.is_finite() && *ratio > 0.)
                .unwrap_or(defaults.scope_height_ratio),
            filmstrip_height: stored
                .filmstrip_height
                .and_then(decode::<f32>)
                .filter(|height| height.is_finite())
                .map_or(defaults.filmstrip_height, |height| {
                    height.clamp(roll_panel::MIN_HEIGHT, roll_panel::MAX_HEIGHT)
                }),
            cache_limits,
            disk_cache_bytes: stored
                .disk_cache_bytes
                .and_then(decode)
                .map_or(defaults.disk_cache_bytes, cache_limits::whole_mib),
            export_folder: stored.export_folder.and_then(decode),
            recent_projects: stored
                .recent_projects
                .map(RecentProjects::from_preference)
                .unwrap_or_default(),
            ..defaults
        })
    }
}

pub(super) struct Store {
    path: PathBuf,
    saved: Option<Preferences>,
}

impl Store {
    pub(super) fn open_default(cache_defaults: CacheLimits) -> Result<(Self, Preferences)> {
        let directory = crate::sys::config_dir("Antitone")
            .ok_or("user configuration directory is unavailable for UI preferences")?;
        Self::open(directory.join("ui-preferences.json"), cache_defaults)
    }

    pub(super) fn open(path: PathBuf, cache_defaults: CacheLimits) -> Result<(Self, Preferences)> {
        let saved = match std::fs::read_to_string(&path) {
            Ok(content) => Some(Preferences::read(&content, cache_defaults)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(error.into()),
        };
        let preferences = saved.clone().unwrap_or_default();
        Ok((Self { path, saved }, preferences))
    }

    pub(super) fn save(&mut self, preferences: &Preferences) -> Result<()> {
        if self.saved.as_ref() == Some(preferences) {
            return Ok(());
        }
        let parent = self
            .path
            .parent()
            .ok_or("UI preferences have no parent directory")?;
        std::fs::create_dir_all(parent)?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
        temporary.write_all(&serde_json::to_vec_pretty(preferences)?)?;
        temporary.as_file().sync_all()?;
        temporary.persist(&self.path)?;
        self.saved = Some(preferences.clone());
        Ok(())
    }
}

impl Editor {
    pub fn restore_ui_preferences(&mut self) {
        match Store::open_default(self.cache_limits()) {
            Ok((store, preferences)) => {
                self.apply_preferences(preferences);
                self.preference_store = Some(store);
                self.persist_preferences();
                if !self.document.files.opening() {
                    self.preferences
                        .sections
                        .insert("roll-calibration".into(), true);
                }
            }
            Err(error) => log::warn!(error = error.to_string().as_str(); "preferences_load_failed"),
        }
    }

    pub(super) fn apply_preferences(&mut self, mut preferences: Preferences) {
        let limits = *preferences.cache_limits.get_or_insert(self.cache_limits());
        self.set_cache_limits(limits);
        self.scopes.visible = preferences.scopes_visible;
        self.scopes.height_ratio = preferences.scope_height_ratio;
        self.preferences = preferences;
        self.apply_disk_limit();
    }

    fn apply_disk_limit(&self) {
        if let Some(cache) = self
            .document
            .acquisition
            .as_ref()
            .and_then(|p| p.proxies.samples().disk())
        {
            cache.set_budget(self.preferences.disk_cache_bytes);
        }
    }

    pub(super) fn persist_preferences(&mut self) {
        if let Some(store) = &mut self.preference_store
            && let Err(error) = store.save(&self.preferences)
        {
            let message = format!("Unable to save application preferences: {error}");
            log::warn!(error = message.as_str(); "preferences_save_failed");
            self.status.set(message);
        }
    }

    pub(super) fn cache_preferences(&mut self, ui: &mut egui::Ui) {
        use cache_limits::{MAX_MIB, MIB};
        let mut limits = self.cache_limits();
        let mut disk_bytes = self.preferences.disk_cache_bytes;
        for (label, bytes, help) in [
            (
                "CPU cache",
                &mut limits.cpu_bytes,
                "Keep decoded sources and previews in memory for reuse.",
            ),
            (
                "GPU cache",
                &mut limits.gpu_bytes,
                "Keep intermediate images for reuse during processing.",
            ),
            (
                "Disk cache",
                &mut disk_bytes,
                "Keep camera previews across projects and app restarts.",
            ),
        ] {
            let mut mib = *bytes / MIB;
            let response = ui::labelled_row(ui, label, Some(help), |ui, _| {
                ui.add(
                    egui::DragValue::new(&mut mib)
                        .range(0..=MAX_MIB)
                        .speed(32.)
                        .update_while_editing(false)
                        .suffix(" MiB"),
                )
            })
            .inner;
            response.widget_info(|| {
                let mut info = egui::WidgetInfo::drag_value(response.enabled(), mib as f64);
                info.label = Some(label.into());
                info
            });
            let cancelled = ui::numeric_cancelled(ui, &response);
            if response.changed() && response.enabled() && !cancelled && *bytes != mib * MIB {
                *bytes = mib * MIB;
            }
        }
        if ui::TextAction::new("Reset cache limits").show(ui).clicked() {
            limits = cache_limits::Hardware::current(
                self.gpu.as_ref().map(|gpu| gpu.evaluation.device()),
            )
            .defaults();
            disk_bytes = disk::DEFAULT_BYTES;
        }
        ui.label(
            "Set a limit to 0 to disable that cache. Reducing the disk limit removes older previews.",
        );
        let memory_changed = limits != self.cache_limits();
        let disk_changed = disk_bytes != self.preferences.disk_cache_bytes;
        if memory_changed {
            self.set_cache_limits(limits);
        }
        if disk_changed {
            self.preferences.disk_cache_bytes = disk_bytes;
            self.apply_disk_limit();
        }
        if memory_changed || disk_changed {
            self.persist_preferences();
        }
    }
}

pub(super) struct Settings;

impl ApplicationModal for Settings {
    fn show(&self, editor: &mut Editor, context: &egui::Context, escape_available: bool) -> bool {
        panels::closeable(
            context,
            egui::Id::new("settings-panel"),
            escape_available,
            None,
            |ui| {
                ui.heading("Settings");
                ui.strong("Caches");
                ui.label("These limits control reuse, not total application memory.");
                editor.cache_preferences(ui);
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cache_limits::MIB;

    const CACHE_DEFAULTS: CacheLimits = CacheLimits {
        cpu_bytes: 1024 * MIB,
        gpu_bytes: 256 * MIB,
    };

    #[test]
    fn missing_preferences_and_partial_objects_use_first_run_defaults() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        let (_, preferences) = Store::open(path.clone(), CACHE_DEFAULTS).unwrap();
        assert_eq!(preferences, Preferences::default());
        std::fs::write(&path, r#"{"scopes_visible":false,"future_hint":true}"#).unwrap();
        let (_, preferences) = Store::open(path, CACHE_DEFAULTS).unwrap();
        assert!(!preferences.scopes_visible);
        assert_eq!(
            preferences.scope_height_ratio,
            super::super::scopes::DEFAULT_HEIGHT_RATIO
        );
        assert_eq!(preferences.filmstrip_height, 140.);
        assert_eq!(preferences.disk_cache_bytes, 4096 * MIB);
    }

    #[test]
    fn preferences_round_trip_atomically_without_project_or_view_state() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("nested/preferences.json");
        let (mut store, mut preferences) = Store::open(path.clone(), CACHE_DEFAULTS).unwrap();
        preferences.sections.insert("roll-exposure".into(), true);
        preferences.sections.insert("photo-exposure".into(), false);
        preferences.scopes_visible = false;
        preferences.scope_height_ratio = 1.2345;
        preferences.filmstrip_height = 193.5;
        preferences.disk_cache_bytes = 0;
        store.save(&preferences).unwrap();
        let (mut reopened, restored) = Store::open(path.clone(), CACHE_DEFAULTS).unwrap();
        assert_eq!(restored, preferences);
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        reopened.save(&restored).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(value.as_object().unwrap().len(), 6);
        assert_eq!(value["disk_cache_bytes"], 0);
        assert_eq!(
            std::fs::read_dir(directory.path().join("nested"))
                .unwrap()
                .count(),
            1
        );
    }

    #[test]
    fn chosen_cache_limits_persist_including_zero_and_survive_other_hardware_defaults() {
        use crate::sys::GpuMemory;
        use cache_limits::Hardware;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        std::fs::write(&path, r#"{"scopes_visible":false}"#).unwrap();
        let (mut store, mut preferences) = Store::open(path.clone(), CACHE_DEFAULTS).unwrap();
        assert!(preferences.cache_limits.is_none());
        let first = Hardware {
            ram_bytes: Some(16 << 30),
            gpu: GpuMemory::Unified,
        }
        .defaults();
        preferences.cache_limits.get_or_insert(first);
        store.save(&preferences).unwrap();
        let other = Hardware {
            ram_bytes: Some(64 << 30),
            gpu: GpuMemory::Unknown,
        }
        .defaults();
        let (mut store, mut restored) = Store::open(path.clone(), other).unwrap();
        restored.cache_limits.get_or_insert(other);
        assert_eq!(restored.cache_limits, Some(first));
        assert!(!restored.scopes_visible);
        restored.cache_limits = Some(CacheLimits {
            cpu_bytes: 123 * MIB,
            gpu_bytes: 0,
        });
        store.save(&restored).unwrap();
        let (_, mut reopened) = Store::open(path.clone(), CACHE_DEFAULTS).unwrap();
        reopened.cache_limits.get_or_insert(other);
        assert_eq!(reopened.cache_limits, restored.cache_limits);
        // Explicit reset, unlike a relaunch, deliberately selects fresh defaults.
        reopened.cache_limits = Some(other);
        store.save(&reopened).unwrap();
        assert_eq!(
            Store::open(path, CACHE_DEFAULTS).unwrap().1.cache_limits,
            Some(other)
        );
    }

    #[test]
    fn usable_fields_survive_bad_siblings_and_the_store_remains_writable() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        let content = r#"{
            "version": 1,
            "sections": {"photo-exposure": false, "roll-exposure": "wrong type"},
            "scopes_visible": false,
            "scope_height_ratio": 1e400,
            "filmstrip_height": 198.5,
            "cache_limits": {"cpu_bytes": -1, "gpu_bytes": 0, "future": true},
            "disk_cache_bytes": -1,
            "export_folder": "exports"
        }"#;
        std::fs::write(&path, content).unwrap();
        let (mut store, mut restored) = Store::open(path.clone(), CACHE_DEFAULTS).unwrap();
        assert_eq!(
            restored.sections,
            BTreeMap::from([("photo-exposure".into(), false)])
        );
        assert!(!restored.scopes_visible);
        assert_eq!(
            restored.scope_height_ratio,
            Preferences::default().scope_height_ratio
        );
        assert_eq!(restored.filmstrip_height, 198.5);
        assert_eq!(
            restored.cache_limits,
            Some(CacheLimits {
                cpu_bytes: CACHE_DEFAULTS.cpu_bytes,
                gpu_bytes: 0,
            })
        );
        assert_eq!(restored.export_folder, Some(PathBuf::from("exports")));
        store.save(&restored).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), content);

        restored.scopes_visible = true;
        store.save(&restored).unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            saved,
            serde_json::json!({
                "version": 1,
                "sections": {"photo-exposure": false},
                "scopes_visible": true,
                "scope_height_ratio": 0.6,
                "filmstrip_height": 198.5,
                "cache_limits": {"cpu_bytes": CACHE_DEFAULTS.cpu_bytes, "gpu_bytes": 0},
                "disk_cache_bytes": 4096 * MIB,
                "export_folder": "exports"
            })
        );
        assert_eq!(Store::open(path, CACHE_DEFAULTS).unwrap().1, restored);
    }

    #[test]
    fn malformed_recent_entries_do_not_discard_usable_paths_or_other_preferences() {
        let saved = std::env::temp_dir().join("roll.antitone");
        let input = serde_json::json!({
            "scopes_visible": false,
            "recent_projects": [
                {"path": "relative.antitone", "last_used": 9},
                {"path": &saved, "last_used": "not a timestamp"},
                {"path": &saved, "last_used": 7},
                {"path": &saved, "last_used": 6}
            ]
        });
        let preferences = Preferences::read(&input.to_string(), CACHE_DEFAULTS).unwrap();
        assert!(!preferences.scopes_visible);
        let entries = preferences.recent_projects.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].path, saved);
        assert_eq!(entries[0].last_used, 7);
    }

    #[test]
    fn finite_filmstrip_heights_and_numeric_cache_limits_are_bounded_independently() {
        let defaults = Preferences::default();
        for (height, expected) in [(12., 52.), (260., 240.)] {
            let content = format!(
                r#"{{
                "scope_height_ratio": 1.25,
                "filmstrip_height": {height},
                "cache_limits": {{"cpu_bytes": 3145729}}
            }}"#
            );
            let restored = Preferences::read(&content, CACHE_DEFAULTS).unwrap();
            assert_eq!(restored.scope_height_ratio, 1.25);
            assert_eq!(restored.filmstrip_height, expected);
            assert_eq!(
                restored.cache_limits,
                Some(CacheLimits {
                    cpu_bytes: 3 * MIB,
                    gpu_bytes: CACHE_DEFAULTS.gpu_bytes,
                })
            );
        }
        let restored = Preferences::read(
            r#"{"scope_height_ratio":0,"filmstrip_height":"wide","cache_limits":{"cpu_bytes":0,"gpu_bytes":18446744073709551615}}"#,
            CACHE_DEFAULTS,
        ).unwrap();
        assert_eq!(restored.scope_height_ratio, defaults.scope_height_ratio);
        assert_eq!(restored.filmstrip_height, defaults.filmstrip_height);
        assert_eq!(
            restored.cache_limits,
            Some(CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: cache_limits::MAX_MIB * MIB,
            })
        );
    }

    #[test]
    fn unreadable_json_and_unknown_versions_are_not_opened_for_writing() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("preferences.json");
        for content in [
            "not json",
            r#"{"version":1,"scope_height_ratio":}"#,
            "[]",
            r#"{"version":null}"#,
            r#"{"version":"1"}"#,
            r#"{"version":2,"scopes_visible":false}"#,
            r#"{"version":2,"version":1}"#,
        ] {
            std::fs::write(&path, content).unwrap();
            assert!(Store::open(path.clone(), CACHE_DEFAULTS).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), content);
        }

        let invalid_utf8 = b"{\"unknown\":\"\xff\"}";
        std::fs::write(&path, invalid_utf8).unwrap();
        assert!(Store::open(path.clone(), CACHE_DEFAULTS).is_err());
        assert_eq!(std::fs::read(path).unwrap(), invalid_utf8);
    }
}
