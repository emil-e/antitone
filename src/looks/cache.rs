//! Disposable generated-treatment cache. Saved projects own their accepted samples.
use super::{LookAsset, LookOrigin, failure, material::Selection, require};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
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

    fn path(&self, origin: &LookOrigin, size: u32) -> Result<PathBuf, crate::Error> {
        let key = serde_json::to_vec(&(super::CONTRACT, origin, size)).map_err(failure)?;
        Ok(self
            .root
            .join(format!("{}.json", blake3::hash(&key).to_hex())))
    }

    pub fn load_photochemical(
        &self,
        selection: impl Into<Selection>,
        size: u32,
    ) -> Result<Option<LookAsset>, crate::Error> {
        let selection = selection.into();
        self.load_origin(&selection.origin(), &selection.name(), size)
    }

    fn load_origin(
        &self,
        origin: &LookOrigin,
        name: &str,
        size: u32,
    ) -> Result<Option<LookAsset>, crate::Error> {
        let path = self.path(origin, size)?;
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
        let asset: LookAsset = serde_json::from_slice(&bytes).map_err(failure)?;
        require(
            asset.origin() == origin && asset.lut().size() == size,
            "cached LUT source/specification mismatch",
        )?;
        // Cache labels follow the current catalog; embedded project assets do not.
        let asset = asset.renamed(name);
        // Optional recency metadata; failure does not invalidate verified samples.
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&path) {
            let _ = file.set_times(fs::FileTimes::new().set_modified(std::time::SystemTime::now()));
        }
        Ok(Some(asset))
    }

    pub fn store_photochemical(
        &self,
        selection: impl Into<Selection>,
        asset: &LookAsset,
    ) -> Result<(), crate::Error> {
        let selection = selection.into();
        self.store_origin(&selection.origin(), asset)
    }

    fn store_origin(&self, origin: &LookOrigin, asset: &LookAsset) -> Result<(), crate::Error> {
        require(
            asset.origin() == origin,
            "cache source differs from generated look",
        )?;
        let path = self.path(origin, asset.lut().size())?;
        let bytes = serde_json::to_vec(asset).map_err(failure)?;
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
    use crate::looks::{
        Lut3D,
        spektrafilm::{Negative, Paper, Selection},
    };
    use std::sync::Arc;

    #[test]
    fn independently_sourced_paper_reuses_its_exact_cached_asset_without_aliasing_colour_media() {
        let directory = tempfile::tempdir().unwrap();
        let cache = Cache::at(directory.path().into());
        let paper = crate::looks::monochrome::Paper::default();
        let selection = crate::looks::material::Selection::Monochrome(paper.into());
        let asset = selection
            .bake(3, &std::sync::atomic::AtomicBool::new(false))
            .unwrap();
        assert!(cache.load_photochemical(selection, 3).unwrap().is_none());
        cache.store_photochemical(selection, &asset).unwrap();
        assert_eq!(
            cache.load_photochemical(selection, 3).unwrap(),
            Some(asset.clone())
        );
        let colour = Selection {
            negative: None,
            paper: Paper::default(),
        };
        assert!(cache.load_photochemical(colour, 3).unwrap().is_none());
        assert!(cache.store_photochemical(colour, &asset).is_err());
        assert!(cache.load_photochemical(selection, 5).unwrap().is_none());
    }

    #[test]
    fn pair_and_grid_key_the_cache_while_projects_preserve_numeric_historic_assets() {
        let directory = tempfile::tempdir().unwrap();
        let cache = Cache::at(directory.path().into());
        let paper_only = Selection {
            negative: None,
            paper: Paper::default(),
        };
        let portra = Selection {
            negative: Negative::from_id("kodak_portra_400"),
            paper: Paper::default(),
        };
        let other_paper = Selection {
            paper: Paper::from_id("kodak_2383").unwrap(),
            ..portra
        };
        let lut = Arc::new(Lut3D::new(3, [-0.5; 3], [1.; 3], vec![[0.4; 3]; 27]).unwrap());
        let asset = LookAsset::new("Saved name".into(), portra.origin(), lut.clone()).unwrap();
        cache.store_photochemical(portra, &asset).unwrap();
        assert_eq!(
            cache.load_photochemical(portra, 3).unwrap().unwrap().lut(),
            &lut
        );
        assert!(cache.load_photochemical(paper_only, 3).unwrap().is_none());
        assert!(cache.load_photochemical(other_paper, 3).unwrap().is_none());
        assert!(cache.load_photochemical(portra, 5).unwrap().is_none());
        assert!(cache.store_photochemical(other_paper, &asset).is_err());
        let historic = LookAsset::new(
            "Historical source".into(),
            LookOrigin::Photochemical {
                negative: Some("retired_stock".into()),
                paper: "retired_paper".into(),
                revision: "a".repeat(40),
                generator: "historic".into(),
                attribution: crate::looks::spektrafilm::ATTRIBUTION.into(),
            },
            lut,
        )
        .unwrap();
        let encoded = serde_json::to_vec(&historic).unwrap();
        let text = std::str::from_utf8(&encoded).unwrap();
        assert!(text.contains("Andrea Volpato") && text.contains("CC BY-SA 4.0"));
        let reopened: LookAsset = serde_json::from_slice(&encoded).unwrap();
        assert_eq!(reopened, historic);
        let mut missing_notice: serde_json::Value = serde_json::from_slice(&encoded).unwrap();
        missing_notice["origin"]
            .as_object_mut()
            .unwrap()
            .remove("attribution");
        assert!(serde_json::from_value::<LookAsset>(missing_notice).is_err());
        assert_eq!(Selection::from_origin(reopened.origin()), None);
        std::fs::remove_dir_all(directory.path()).unwrap();
        assert_eq!(
            serde_json::from_slice::<LookAsset>(&encoded).unwrap(),
            historic
        );
    }
}
