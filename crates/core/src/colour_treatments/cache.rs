//! Disposable bakes of catalogue treatments, keyed by their numeric inputs.
use super::{
    Coordinates, LutAsset, decode_lut, encode_samples, failure, reproduction::Selection, require,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedBake {
    key: String,
    size: u32,
    content_id: String,
    samples: String,
}

const MAX_FILE_BYTES: u64 = 48 * 1024 * 1024;
const BUDGET: u64 = 64 * 1024 * 1024;
pub struct Cache {
    root: PathBuf,
}

impl Cache {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn default_location() -> Option<Self> {
        crate::sys::cache_dir("antitone").map(|root| Self::at(root.join("looks-v1")))
    }

    fn key(selection: Selection, size: u32) -> Result<String, crate::Error> {
        use super::SPEKTRAFILM_REVISION;
        use std::borrow::Cow;

        let (revision, generator) = match selection {
            Selection::ColourPrint(v) => (SPEKTRAFILM_REVISION, Cow::Borrowed(v.fingerprint())),
            Selection::BlackAndWhitePrint(v) => {
                (SPEKTRAFILM_REVISION, Cow::Borrowed(v.fingerprint()))
            }
            Selection::Frontier(v) => (v.revision(), Cow::Owned(v.fingerprint())),
        };
        let bytes = serde_json::to_vec(&(
            "bake-cache-v3",
            Coordinates::SmoothRgb.contract(),
            selection.record(),
            size,
            revision,
            generator,
        ))
        .map_err(failure)?;
        Ok(blake3::hash(&bytes).to_hex().to_string())
    }

    /// The cache owns both lookup and baking, so a caller cannot store a LUT for a different model.
    pub fn prepare(
        &self,
        selection: impl Into<Selection>,
        size: u32,
        cancel: &AtomicBool,
    ) -> Result<LutAsset, crate::Error> {
        let selection = selection.into();
        let key = Self::key(selection, size)?;
        match self.load(&key, selection, size) {
            Ok(Some(look)) => return Ok(look),
            Ok(None) => {}
            Err(error) => log::warn!(error = error.to_string().as_str(); "lut_cache_ignored"),
        }

        let look = selection.bake(size, cancel)?;
        if let Err(error) = self.store(key, &look) {
            log::warn!(error = error.to_string().as_str(); "lut_cache_write_failed");
        }
        Ok(look)
    }

    fn path(&self, key: &str) -> PathBuf {
        self.root.join(format!("{key}.json"))
    }

    fn load(
        &self,
        key: &str,
        selection: Selection,
        size: u32,
    ) -> Result<Option<LutAsset>, crate::Error> {
        let path = self.path(key);
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(failure(e)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(failure)?;
        require(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "cached LUT exceeds the file budget",
        )?;
        let stored: CachedBake = serde_json::from_slice(&bytes).map_err(failure)?;
        require(
            stored.key == key && stored.size == size,
            "cached LUT bake key mismatch",
        )?;
        let lut = decode_lut(size, Coordinates::SmoothRgb, &stored.samples)?;
        require(
            lut.id().to_string() == stored.content_id,
            "cached LUT content identity mismatch",
        )?;
        let look = LutAsset::new(selection.name(), lut);

        // Optional recency metadata; failure does not invalidate verified samples.
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&path) {
            let _ = file.set_times(fs::FileTimes::new().set_modified(std::time::SystemTime::now()));
        }
        Ok(Some(look))
    }

    fn store(&self, key: String, look: &LutAsset) -> Result<(), crate::Error> {
        let path = self.path(&key);
        let lut = look.lut();
        let stored = CachedBake {
            key,
            size: lut.size(),
            content_id: lut.id().to_string(),
            samples: encode_samples(lut).map_err(failure)?,
        };
        let bytes = serde_json::to_vec(&stored).map_err(failure)?;
        require(
            bytes.len() as u64 <= MAX_FILE_BYTES,
            "generated LUT exceeds the file budget",
        )?;
        fs::create_dir_all(&self.root).map_err(failure)?;
        let mut temporary = tempfile::NamedTempFile::new_in(&self.root).map_err(failure)?;
        temporary.write_all(&bytes).map_err(failure)?;
        temporary.as_file().sync_all().map_err(failure)?;
        temporary.persist(&path).map_err(failure)?;
        self.prune(&path)
    }

    fn prune(&self, keep: &Path) -> Result<(), crate::Error> {
        let mut files = Vec::new();
        let mut total = 0u64;
        for entry in fs::read_dir(&self.root).map_err(failure)? {
            let entry = entry.map_err(failure)?;
            let path = entry.path();
            // Never remove unrelated files or follow symlinks in the cache namespace.
            let Some(stem) = path.file_stem().and_then(|n| n.to_str()) else {
                continue;
            };
            if path.extension().and_then(|s| s.to_str()) != Some("json")
                || stem.len() != 64
                || !stem.bytes().all(|b| b.is_ascii_hexdigit())
                || entry.file_type().map_err(failure)?.is_symlink()
            {
                continue;
            }
            let metadata = entry.metadata().map_err(failure)?;
            if !metadata.is_file() {
                continue;
            }
            total = total.saturating_add(metadata.len());
            files.push((metadata.modified().ok(), path, metadata.len()));
        }
        files.sort_by_key(|a| a.0);
        for (_, path, bytes) in files {
            if total <= BUDGET {
                break;
            }
            if path != keep {
                fs::remove_file(path).map_err(failure)?;
                total = total.saturating_sub(bytes);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour_treatments::{colour_film, frontier, monochrome};

    #[test]
    fn model_and_grid_key_bakes_without_carrying_attribution_or_display_names() {
        let directory = tempfile::tempdir().unwrap();
        let cache = Cache::at(directory.path().into());
        let cancel = AtomicBool::new(false);
        let selection = Selection::BlackAndWhitePrint(monochrome::Paper::default().into());
        let expected = cache.prepare(selection, 3, &cancel).unwrap();
        let key = Cache::key(selection, 3).unwrap();
        assert_eq!(cache.load(&key, selection, 3).unwrap(), Some(expected));

        let positive = frontier::Selection {
            negative: None,
            variant: frontier::Variant::Standard,
        };
        let colour = colour_film::Selection {
            negative: None,
            paper: Default::default(),
        };
        for (other, size) in [
            (selection, 5),
            (Selection::ColourPrint(colour), 3),
            (Selection::Frontier(positive), 3),
        ] {
            let other_key = Cache::key(other, size).unwrap();
            assert_ne!(other_key, key);
            assert!(cache.load(&other_key, other, size).unwrap().is_none());
        }

        let path = cache.path(&key);
        let mut wire: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        for field in ["name", "origin", "attribution"] {
            assert!(wire.get(field).is_none());
        }
        wire["key"] = "elsewhere".into();
        fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();
        assert!(cache.load(&key, selection, 3).is_err());
        let rebuilt = cache.prepare(selection, 3, &cancel).unwrap();
        assert_eq!(cache.load(&key, selection, 3).unwrap(), Some(rebuilt));
    }

    #[test]
    fn a_warm_bake_reuses_stored_samples_under_the_current_name() {
        let directory = tempfile::tempdir().unwrap();
        let cache = Cache::at(directory.path().into());
        let selection = Selection::BlackAndWhitePrint(monochrome::Paper::default().into());
        let key = Cache::key(selection, 3).unwrap();
        let cached = super::super::authoring::bake(
            "Earlier catalogue name".into(),
            3,
            &AtomicBool::new(false),
            &|scene| Ok(scene.map(crate::photographic::stages::look::encode)),
        )
        .unwrap();
        cache.store(key, &cached).unwrap();

        let warm = cache
            .prepare(selection, 3, &AtomicBool::new(false))
            .unwrap();
        assert_eq!(warm.name(), selection.name());
        assert_eq!(warm.id(), cached.id());
        assert_eq!(warm.lut().nodes(), cached.lut().nodes());
        let cold = selection.bake(3, &AtomicBool::new(false)).unwrap();
        assert_ne!(
            warm.id(),
            cold.id(),
            "a cache hit must not rebake the treatment"
        );
    }

    #[test]
    fn frontier_cache_distinguishes_variants_and_absent_negative() {
        let stock = colour_film::Negative::from_id("kodak_portra_400").unwrap();
        let mut keys = std::collections::HashSet::new();
        let ektar = colour_film::Negative::from_id("kodak_ektar_100").unwrap();
        for negative in [None, Some(stock), Some(ektar)] {
            for variant in frontier::Variant::all() {
                let selection = Selection::Frontier(frontier::Selection { negative, variant });
                assert!(keys.insert(Cache::key(selection, 3).unwrap()));
            }
        }
    }
}
