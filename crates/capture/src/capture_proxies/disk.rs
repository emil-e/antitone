use crate::{CaptureInfo, CaptureKey, CaptureProxy, FileKey};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

// Change when the encoding, RAW development or proxy sampling changes.
const MAGIC: &[u8; 8] = b"ANTTHM09";
pub const DEFAULT_BYTES: u64 = 4 << 30;
const MAX_BATCH: u64 = 64 << 20;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    file: FileKey,
    source: CameraBasis,
    width: u32,
    height: u32,
    checksum: String,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CameraBasis {
    area: [u32; 4],
    camera_to_ap1: [[f64; 3]; 3],
}

impl From<&CaptureInfo> for CameraBasis {
    fn from(info: &CaptureInfo) -> Self {
        Self {
            area: info.area,
            camera_to_ap1: info.transforms.unity.to_cols_array_2d(),
        }
    }
}

/// Disposable camera-RGB storage. Clones share a byte budget. Reads and writes
/// access the filesystem synchronously; budget changes schedule a background trim.
#[derive(Clone)]
pub struct DiskCache {
    root: PathBuf,
    space: Arc<Space>,
}

struct Space {
    budget: AtomicU64,
    // Writers spend measured free space between directory scans. Reads and
    // budget changes never wait for filesystem work under this lock.
    remaining: Mutex<u64>,
}

impl DiskCache {
    pub fn at(root: PathBuf) -> Self {
        Self {
            root,
            space: Arc::new(Space {
                budget: AtomicU64::new(DEFAULT_BYTES),
                remaining: Mutex::new(0),
            }),
        }
    }

    pub fn budget(&self) -> u64 {
        self.space.budget.load(Ordering::Relaxed)
    }

    pub fn set_budget(&self, bytes: u64) {
        // Reconcile on preference restore too: a previous session may not have
        // finished trimming before exit.
        self.space.budget.store(bytes, Ordering::Relaxed);
        let cache = self.clone();
        blocking::unblock(move || {
            let mut remaining = cache.space.remaining.lock().unwrap();
            if cache.budget() != bytes {
                return;
            }
            *remaining = 0;
            match cache.prune(bytes, 0) {
                Ok(free) => *remaining = free,
                Err(error) => {
                    log::warn!(error = error.to_string().as_str(); "camera_preview_disk_prune_failed");
                }
            }
        })
        .detach();
    }

    fn path(&self, key: &CaptureKey) -> io::Result<PathBuf> {
        self.path_at_revision(key, MAGIC)
    }

    fn path_at_revision(&self, key: &CaptureKey, revision: &[u8; 8]) -> io::Result<PathBuf> {
        let source = CameraBasis::from(key.info());
        let identity = serde_json::to_vec(&(revision, CaptureProxy::MAX_EDGE, key.file(), source))?;
        Ok(self
            .root
            .join(format!("{}.camera16", blake3::hash(&identity).to_hex())))
    }

    pub fn load(&self, key: &CaptureKey) -> io::Result<Option<Arc<CaptureProxy>>> {
        if self.budget() == 0 {
            return Ok(None);
        }
        let path = self.path(key)?;
        let mut file = match open_for_reuse(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        let mut prefix = [0; 12];
        file.read_exact(&mut prefix)?;
        if &prefix[..8] != MAGIC {
            return Err(invalid("camera preview cache version"));
        }
        let length = u32::from_le_bytes(prefix[8..].try_into().unwrap()) as usize;
        if length > 16 * 1024 {
            return Err(invalid("camera preview cache header size"));
        }
        let mut bytes = vec![0; length];
        file.read_exact(&mut bytes)?;
        let header: Header = serde_json::from_slice(&bytes)?;
        let source = CameraBasis::from(key.info());
        let dimensions = CaptureProxy::dimensions_for(source.area.into())
            .map_err(|error| invalid(&error.to_string()))?;
        if &header.file != key.file()
            || header.source != source
            || [header.width, header.height] != dimensions
        {
            return Err(invalid("camera preview cache identity/dimensions"));
        }
        let mut pixels = vec![[0u16; 3]; header.width as usize * header.height as usize];
        let bytes = bytemuck::cast_slice_mut(&mut pixels);
        file.read_exact(bytes)?;
        let mut tail = [0; 1];
        if file.read(&mut tail)? != 0 || checksum(bytes)? != header.checksum {
            return Err(invalid("camera preview cache pixel checksum/length"));
        }
        let proxy = CaptureProxy::from_verified_cache(header.file, key.info(), pixels)
            .map_err(|error| invalid(&error.to_string()))?;
        // Disposable LRU access time; failure here doesn't invalidate verified cached pixels.
        let _ = file.set_modified(std::time::SystemTime::now());
        Ok(Some(Arc::new(proxy)))
    }

    pub fn store_if_missing(&self, key: &CaptureKey, proxy: &CaptureProxy) -> io::Result<()> {
        if self.budget() != 0 && !self.path(key)?.exists() {
            self.store(key, proxy)?;
        }
        Ok(())
    }

    pub fn store(&self, key: &CaptureKey, proxy: &CaptureProxy) -> io::Result<()> {
        if !key.matches_proxy(proxy)
            || CaptureProxy::dimensions_for(key.info().area.into()).ok() != Some(proxy.dimensions())
        {
            return Err(invalid("camera preview differs from requested source"));
        }
        let bytes = bytemuck::cast_slice(proxy.encoded());
        let [width, height] = proxy.dimensions();

        let header = serde_json::to_vec(&Header {
            file: key.file().clone(),
            source: CameraBasis::from(key.info()),
            width,
            height,
            checksum: checksum(bytes)?,
        })?;
        let size = (12 + header.len() + bytes.len()) as u64;
        if size > self.budget() {
            return Ok(());
        }
        fs::create_dir_all(&self.root)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.root)?;
        file.write_all(MAGIC)?;
        file.write_all(&(header.len() as u32).to_le_bytes())?;
        file.write_all(&header)?;
        file.write_all(bytes)?;

        let mut remaining = self.space.remaining.lock().unwrap();
        let budget = self.budget();
        if size > budget {
            return Ok(());
        }
        file.persist(self.path(key)?).map_err(|e| e.error)?;
        if *remaining >= size {
            *remaining -= size;
        } else {
            *remaining = 0;
            *remaining = self.prune(budget, size)?;
        }
        Ok(())
    }

    fn prune(&self, budget: u64, written: u64) -> io::Result<u64> {
        let directory = match fs::read_dir(&self.root) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
            result => result?,
        };
        let mut entries = Vec::new();
        let mut total = 0;
        for entry in directory {
            let entry = entry?;
            // Count older float32 rasters until ordinary pruning retires them.
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|e| e == "camera16" || e == "camera32")
                && entry.file_type()?.is_file()
            {
                let metadata = entry.metadata()?;
                total += metadata.len();
                entries.push((metadata.modified()?, metadata.len(), path));
            }
        }
        if total <= budget {
            // Reconcile periodically even with space left: other processes can write here.
            return Ok((budget - total).min(MAX_BATCH));
        }
        // Aim for a batch of free space, scaled down for smaller caches.
        let batch = (budget / 64).min(MAX_BATCH);
        let target = if written > 0 && written <= batch {
            budget - batch
        } else {
            budget
        };
        entries.sort_unstable_by_key(|entry| entry.0);
        for (_, size, path) in entries {
            if total <= target || self.budget() != budget {
                break;
            }
            match fs::remove_file(path) {
                Ok(()) => total -= size,
                Err(error) if error.kind() == io::ErrorKind::NotFound => total -= size,
                Err(error) => return Err(error),
            }
        }
        Ok(budget.saturating_sub(total).min(MAX_BATCH))
    }
}

fn open_for_reuse(path: &std::path::Path) -> io::Result<fs::File> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::{
            Foundation::GENERIC_READ, Storage::FileSystem::FILE_WRITE_ATTRIBUTES,
        };

        // Windows requires attribute access to refresh recency. A read-only cache
        // can still serve verified previews.
        match fs::File::options()
            .access_mode(GENERIC_READ | FILE_WRITE_ATTRIBUTES)
            .open(path)
        {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {}
            result => return result,
        }
    }
    fs::File::open(path)
}

fn checksum(pixels: &[u8]) -> io::Result<String> {
    let mut digest = blake3::Hasher::new();
    digest.update(pixels);

    Ok(digest.finalize().to_hex().to_string())
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn key_for(path: &str, info: &CaptureInfo) -> CaptureKey {
        let path = Path::new(path);
        CaptureKey::for_load(path, FileKey::from_locator(path), info)
    }

    fn fixture() -> (CaptureKey, CaptureProxy) {
        let info = CaptureInfo::synthetic([0, 0, 2, 1], glam::DMat3::IDENTITY.to_cols_array_2d());
        let key = key_for("/fixture.ARW", &info);
        let proxy = CaptureProxy::from_cached(
            [2, 1],
            vec![[1.25, 2.5, 3.75, 0.], [-0.125, 1., 1. / 16384., 0.]],
            glam::DMat3::IDENTITY,
        )
        .unwrap();
        (key, proxy)
    }

    #[test]
    fn restart_reuses_unbalanced_samples_across_locators_and_viewing_whites() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();

        let mut info = key.info().clone();
        info.transforms.as_shot = None;
        let locator = Path::new("/alias.ARW");
        let alias = CaptureKey::for_load(locator, key.file().clone(), &info);
        let cache = DiskCache::at(directory.path().into());
        let restored = cache.load(&alias).unwrap().unwrap();
        assert_eq!(restored.encoded(), proxy.encoded());
        assert_eq!(restored.storage_identity().file(), Some(key.file().path()));

        info.transforms.unity.x_axis.x = 2.;
        let changed = CaptureKey::for_load(locator, key.file().clone(), &info);
        assert!(cache.load(&changed).unwrap().is_none());
    }

    #[test]
    fn changing_the_camera_proxy_revision_invalidates_disk_samples_for_the_same_file() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        let current = cache.path(&key).unwrap();
        let other = cache.path_at_revision(&key, b"ANTTHM00").unwrap();
        fs::rename(&current, &other).unwrap();
        assert!(cache.load(&key).unwrap().is_none());

        // A file placed at the right path must still identify its sample format.
        let mut bytes = fs::read(&other).unwrap();
        bytes[..8].copy_from_slice(b"ANTTHM00");
        fs::write(current, bytes).unwrap();
        assert_eq!(
            cache.load(&key).err().unwrap().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn different_file_identities_and_camera_bases_do_not_reuse_disk_pixels() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        let changed = key_for("/other-card/fixture.ARW", key.info());
        let restored = cache.load(&key).unwrap().unwrap();
        assert!(cache.store(&changed, &restored).is_err());
        assert!(cache.load(&changed).unwrap().is_none());
        let mut info = key.info().clone();
        info.area = [1, 0, 2, 1];
        let changed = CaptureKey::for_load(key.path(), key.file().clone(), &info);
        assert!(cache.store(&changed, &restored).is_err());
        assert!(cache.load(&changed).unwrap().is_none());
        assert_eq!(
            cache.load(&key).unwrap().unwrap().encoded(),
            proxy.encoded()
        );
    }

    #[test]
    fn valid_checksums_do_not_admit_nonfinite_or_excessive_camera_magnitudes() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        // Binary16 NaNs, infinities and the next magnitude above 256 of either sign.
        for value in [0x7e00u16, 0xfe00, 0x7c00, 0xfc00, 0x5c01, 0xdc01] {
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
        let cache = DiskCache::at(directory.path().into());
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
        let mut info = key.info().clone();
        info.transforms.unity.x_axis.x = 2.;
        let other = CaptureKey::for_load(key.path(), key.file().clone(), &info);
        fs::copy(cache.path(&key).unwrap(), cache.path(&other).unwrap()).unwrap();
        assert!(cache.load(&other).is_err());
    }

    #[test]
    fn a_verified_hit_outlives_an_older_unused_preview_when_the_cache_fills() {
        use std::time::{Duration, SystemTime};

        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        let path = cache.path(&key).unwrap();
        let size = path.metadata().unwrap().len();
        let unused = directory.path().join("unused.camera32");
        fs::copy(&path, &unused).unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        for (path, time) in [(&path, old), (&unused, old + Duration::from_secs(60))] {
            fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(time)
                .unwrap();
        }

        let reopened = DiskCache::at(directory.path().into());
        reopened.space.budget.store(2 * size, Ordering::Relaxed);
        assert!(reopened.load(&key).unwrap().is_some());
        let new = key_for("/another.ARW", key.info());
        reopened.store(&new, &proxy).unwrap();
        assert!(!unused.exists());
        assert!(reopened.load(&key).unwrap().is_some());
        assert!(reopened.load(&new).unwrap().is_some());
    }

    #[test]
    fn writes_share_the_measured_space_and_stay_within_the_limit() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        let size = cache.path(&key).unwrap().metadata().unwrap().len();
        let budget = 128 * size;
        let cache = DiskCache::at(directory.path().into());
        cache.space.budget.store(budget, Ordering::Relaxed);
        for i in 0..150 {
            let key = key_for(&format!("/item{i:03}.ARW"), key.info());
            cache.clone().store_if_missing(&key, &proxy).unwrap();
            let total: u64 = fs::read_dir(directory.path())
                .unwrap()
                .map(|entry| entry.unwrap().metadata().unwrap().len())
                .sum();
            assert!(total <= budget);
            if i < 120 {
                assert_eq!(total, (i + 2) * size);
            }
        }
    }

    #[test]
    fn zero_bypasses_even_existing_files_and_does_not_store_new_pixels() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        cache.space.budget.store(0, Ordering::Relaxed);
        assert!(cache.load(&key).unwrap().is_none());
        let path = cache.path(&key).unwrap();
        fs::remove_file(&path).unwrap();
        cache.store_if_missing(&key, &proxy).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn oversized_entries_are_skipped_and_unavailable_cache_is_an_io_error() {
        let directory = tempfile::tempdir().unwrap();
        let cache = DiskCache::at(directory.path().into());
        cache.space.budget.store(1, Ordering::Relaxed);
        let (key, proxy) = fixture();
        cache.store(&key, &proxy).unwrap();
        assert!(cache.load(&key).unwrap().is_none());
        let file = directory.path().join("file");
        fs::write(&file, []).unwrap();
        assert!(DiskCache::at(file).store(&key, &proxy).is_err());
    }
}
