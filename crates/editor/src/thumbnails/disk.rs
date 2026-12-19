use super::{FileKey, Proxy, SourceKey};
use crate::source::{Development, raw::DEVELOPMENT_REVISION};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
    sync::Arc,
};

const MAGIC: &[u8; 8] = b"ANTTHM07";
const FORMAT_REVISION: u32 = 2;
const LIMIT: u64 = 128 << 20;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    file: FileKey,
    source: CachedDevelopment,
    width: u32,
    height: u32,
    checksum: String,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedDevelopment {
    decode: CachedWhiteBalance,
    dimensions: [u32; 2],
    active_area: [u32; 4],
    camera_to_ap1: [[f64; 3]; 3],
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CachedWhiteBalance {
    white_balance: [f64; 4],
}

impl From<&Development> for CachedDevelopment {
    fn from(development: &Development) -> Self {
        Self {
            decode: CachedWhiteBalance {
                white_balance: development.white_balance,
            },
            dimensions: development.layout.dimensions,
            active_area: development.layout.active_area,
            camera_to_ap1: development.camera_to_ap1,
        }
    }
}

#[derive(Clone)]
pub(crate) struct DiskCache {
    root: PathBuf,
    budget: u64,
}

impl DiskCache {
    #[cfg(test)]
    pub(crate) fn at(root: PathBuf) -> Self {
        Self {
            root,
            budget: LIMIT,
        }
    }

    pub fn default_location() -> Option<Self> {
        crate::sys::cache_dir("antitone").map(|root| Self {
            root: root.join("thumbnails-v5"),
            budget: LIMIT,
        })
    }

    fn path(&self, key: &SourceKey) -> io::Result<PathBuf> {
        self.path_at_revision(key, DEVELOPMENT_REVISION)
    }

    fn path_at_revision(&self, key: &SourceKey, raw_revision: u32) -> io::Result<PathBuf> {
        let source = cached_development(key)?;
        let identity = serde_json::to_vec(&(
            raw_revision,
            FORMAT_REVISION,
            Proxy::MAX_EDGE,
            Proxy::SAMPLING_VERSION,
            &key.facts.file,
            source,
        ))?;
        Ok(self
            .root
            .join(format!("{}.camera16", blake3::hash(&identity).to_hex())))
    }

    pub fn load(&self, key: &SourceKey) -> io::Result<Option<Arc<Proxy>>> {
        let path = self.path(key)?;
        let mut file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut prefix = [0; 12];
        file.read_exact(&mut prefix)?;
        if &prefix[..8] != MAGIC {
            return Err(invalid("thumbnail cache version"));
        }
        let length = u32::from_le_bytes(prefix[8..].try_into().unwrap()) as usize;
        if length > 16 * 1024 {
            return Err(invalid("thumbnail cache header size"));
        }
        let mut bytes = vec![0; length];
        file.read_exact(&mut bytes)?;
        let header: Header = serde_json::from_slice(&bytes)?;
        let source = cached_development(key)?;
        let dimensions = Proxy::dimensions_for(source.active_area.into())
            .map_err(|error| invalid(&error.to_string()))?;
        if header.file != key.facts.file
            || header.source != source
            || [header.width, header.height] != dimensions
        {
            return Err(invalid("thumbnail cache identity/dimensions"));
        }
        let mut pixels = vec![[0u16; 3]; header.width as usize * header.height as usize];
        let bytes = bytemuck::cast_slice_mut(&mut pixels);
        file.read_exact(bytes)?;
        let mut tail = [0; 1];
        if file.read(&mut tail)? != 0 || checksum(bytes)? != header.checksum {
            return Err(invalid("thumbnail cache pixel checksum/length"));
        }
        let proxy = Proxy::from_verified_cache(
            header.file,
            dimensions,
            pixels,
            glam::DMat3::from_cols_array_2d(&header.source.camera_to_ap1),
        )
        .map_err(|error| invalid(&error.to_string()))?;
        // Disposable LRU access time; failure here doesn't invalidate verified cached pixels.
        let _ = file.set_times(fs::FileTimes::new().set_modified(std::time::SystemTime::now()));
        Ok(Some(Arc::new(proxy)))
    }

    pub fn store_if_missing(&self, key: &SourceKey, proxy: &Proxy) -> io::Result<()> {
        if !self.path(key)?.exists() {
            self.store(key, proxy)?;
        }
        Ok(())
    }

    pub fn store(&self, key: &SourceKey, proxy: &Proxy) -> io::Result<()> {
        fs::create_dir_all(&self.root)?;
        let bytes = bytemuck::cast_slice(proxy.encoded());
        let [width, height] = proxy.dimensions();

        let header = serde_json::to_vec(&Header {
            file: key.facts.file.clone(),
            source: cached_development(key)?,
            width,
            height,
            checksum: checksum(bytes)?,
        })?;
        let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
        file.write_all(MAGIC)?;
        file.write_all(&(header.len() as u32).to_le_bytes())?;
        file.write_all(&header)?;
        file.write_all(bytes)?;
        file.persist(self.path(key)?).map_err(|e| e.error)?;
        self.prune()
    }

    fn prune(&self) -> io::Result<()> {
        let mut entries = Vec::new();
        let mut total = 0;
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            // Count older float32 rasters until ordinary pruning retires them.
            if entry
                .path()
                .extension()
                .is_some_and(|e| e == "camera16" || e == "camera32")
            {
                let metadata = entry.metadata()?;
                total += metadata.len();
                entries.push((metadata.modified()?, metadata.len(), entry.path()));
            }
        }
        entries.sort_by_key(|entry| entry.0);
        for (_, size, path) in entries {
            if total <= self.budget {
                break;
            }
            match fs::remove_file(path) {
                Ok(()) => total -= size,
                Err(error) if error.kind() == io::ErrorKind::NotFound => total -= size,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

fn checksum(pixels: &[u8]) -> io::Result<String> {
    let mut digest = blake3::Hasher::new();
    digest.update(pixels);

    Ok(digest.finalize().to_hex().to_string())
}

fn cached_development(key: &SourceKey) -> io::Result<CachedDevelopment> {
    key.development()
        .map(CachedDevelopment::from)
        .map_err(|error| invalid(&error.to_string()))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (SourceKey, Proxy) {
        let development = Development {
            mode: crate::source::DevelopmentWhiteBalance::Unity,
            white_balance: [1.; 4],
            layout: crate::source::SourceLayout {
                dimensions: [2, 1],
                active_area: [0, 0, 2, 1],
            },
            camera_to_ap1: glam::DMat3::IDENTITY.to_cols_array_2d(),
        };
        let id = crate::project::SourceId(1);
        let file = FileKey::from_locator(std::path::Path::new("/fixture.ARW"));
        let key = SourceKey {
            id,
            mode: development.mode,
            facts: Arc::new(crate::photo_acquisition::PhotoFacts::new(file, None)),
        };
        key.facts.bind(development).unwrap();
        let proxy = Proxy::from_cached(
            [2, 1],
            vec![
                [1.25, 2.5, 3.75, 0.],
                [65536., crate::source::MAX_CAMERA_SOURCE_CODE, 12345.125, 0.],
            ],
            glam::DMat3::IDENTITY,
        )
        .unwrap();
        (key, proxy)
    }

    #[test]
    fn existing_camera_cache_key_keeps_its_development_encoding() {
        let (key, _) = fixture();
        let encoded = serde_json::to_string(&cached_development(&key).unwrap()).unwrap();
        assert_eq!(
            encoded,
            concat!(
                r#"{"decode":{"white_balance":[1.0,1.0,1.0,1.0]},"dimensions":[2,1],"#,
                r#""active_area":[0,0,2,1],"camera_to_ap1":[[1.0,0.0,0.0],[0.0,1.0,0.0],[0.0,0.0,1.0]]}"#,
            )
        );
    }

    #[test]
    fn equal_pixels_survive_restart_across_source_ids_wb_policies_and_starting_exposures() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache {
            root: directory.path().into(),
            budget: LIMIT,
        };
        let (mut key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        key.id = crate::project::SourceId(999);
        let mut same_pixels = key.development().unwrap().clone();
        same_pixels.mode = crate::source::DevelopmentWhiteBalance::AsShot;
        key.set_test_development(same_pixels);
        key.facts
            .reference
            .set(crate::exposure_reference::ReferenceExposure::Recorded(1.75))
            .unwrap();
        let cache = DiskCache {
            root: directory.path().into(),
            budget: LIMIT,
        };
        assert_eq!(
            cache.load(&key).unwrap().unwrap().encoded(),
            proxy.encoded()
        );
        let mut development = key.development().unwrap().clone();
        development.white_balance = [2., 1., 1., 1.];
        key.set_test_development(development);
        assert!(cache.load(&key).unwrap().is_none());
    }

    #[test]
    fn old_raw_development_cache_revision_is_a_miss_with_the_same_source() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        assert_eq!(
            cache.load(&key).unwrap().unwrap().encoded(),
            proxy.encoded()
        );

        let old_path = cache
            .path_at_revision(&key, DEVELOPMENT_REVISION - 1)
            .unwrap();
        fs::rename(cache.path(&key).unwrap(), &old_path).unwrap();
        assert!(old_path.is_file());
        assert!(cache.load(&key).unwrap().is_none());
    }

    #[test]
    fn point_sampled_cache_entries_do_not_supply_the_filtered_proxy_contract() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        // The preceding derivation identity had no camera-proxy sampling revision.
        let source = cached_development(&key).unwrap();
        let legacy = serde_json::to_vec(&(3, Proxy::MAX_EDGE, &key.facts.file, source)).unwrap();
        let legacy_path = directory
            .path()
            .join(format!("{}.camera32", blake3::hash(&legacy).to_hex()));
        fs::rename(cache.path(&key).unwrap(), legacy_path).unwrap();
        assert!(cache.load(&key).unwrap().is_none());
    }

    #[test]
    fn different_locators_and_developments_do_not_reuse_disk_pixels() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        let mut changed = key.clone();
        Arc::make_mut(&mut changed.facts).file =
            FileKey::from_locator(std::path::Path::new("/other-card/fixture.ARW"));
        assert!(cache.load(&changed).unwrap().is_none());
        changed = key.clone();
        let mut development = changed.development().unwrap().clone();
        development.white_balance[0] *= 2.;
        changed.set_test_development(development);
        assert!(cache.load(&changed).unwrap().is_none());
        assert_eq!(
            cache.load(&key).unwrap().unwrap().encoded(),
            proxy.encoded()
        );
    }

    #[test]
    fn valid_checksums_do_not_admit_nonfinite_negative_or_excessive_camera_values() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        // Binary16 NaN, -1, and the next representable value above 256.
        for value in [0x7e00u16, 0xbc00, 0x5c01] {
            let (key, proxy) = fixture();
            cache.store(&key, &proxy).unwrap();
            let path = cache.path(&key).unwrap();
            let mut stored = fs::read(&path).unwrap();
            let header_len = u32::from_le_bytes(stored[8..12].try_into().unwrap()) as usize;
            let mut header: Header = serde_json::from_slice(&stored[12..12 + header_len]).unwrap();
            let pixels = &mut stored[12 + header_len..];
            pixels[..2].copy_from_slice(&value.to_ne_bytes());
            header.checksum = checksum(pixels).unwrap();
            let header = serde_json::to_vec(&header).unwrap();
            assert_eq!(header.len(), header_len);
            stored[12..12 + header_len].copy_from_slice(&header);
            fs::write(&path, stored).unwrap();
            assert!(cache.load(&key).is_err());
        }
    }

    #[test]
    fn corrupt_truncated_and_wrong_identity_entries_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache {
            root: directory.path().into(),
            budget: LIMIT,
        };
        let (key, proxy) = fixture();
        for truncate in [false, true] {
            cache.store(&key, &proxy).unwrap();
            let path = cache.path(&key).unwrap();
            let mut bytes = fs::read(&path).unwrap();
            if truncate {
                bytes.pop();
            } else {
                *bytes.last_mut().unwrap() ^= 1;
            }
            fs::write(&path, bytes).unwrap();
            assert!(cache.load(&key).is_err());
        }
        cache.store(&key, &proxy).unwrap();
        let mut other = key.clone();
        let mut development = other.development().unwrap().clone();
        development.camera_to_ap1[0][0] = 2.;
        other.set_test_development(development);
        fs::copy(cache.path(&key).unwrap(), cache.path(&other).unwrap()).unwrap();
        assert!(cache.load(&other).is_err());
    }

    #[test]

    fn disk_pruning_bounds_storage_and_unavailable_cache_is_an_io_error() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache {
            root: directory.path().into(),
            budget: 1,
        };
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        assert!(cache.load(&key).unwrap().is_none());
        let file = directory.path().join("file");
        fs::write(&file, []).unwrap();
        assert!(
            DiskCache {
                root: file,
                budget: LIMIT
            }
            .store(&key, &proxy)
            .is_err()
        );
    }
}
