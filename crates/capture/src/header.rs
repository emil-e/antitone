use crate::{CaptureFile, CaptureInfo, CaptureKey, CaptureTime, Error, FileKey};
use futures_util::{
    FutureExt,
    future::{BoxFuture, WeakShared},
};
use std::{collections::HashMap, path::PathBuf, sync::Mutex};

/// The captured file identity and the caller's locator for later pixel acquisition.
#[derive(Clone, Debug, PartialEq)]
pub struct InspectionRequest {
    file: CaptureFile,
}

impl InspectionRequest {
    pub fn new(locator: PathBuf, identity: FileKey) -> Self {
        Self {
            file: CaptureFile::new(locator, identity),
        }
    }

    /// Resolve a locator and its file identity on a blocking worker.
    pub async fn capture(locator: PathBuf) -> Result<Self, Error> {
        crate::run_blocking(move || {
            let locator = if locator.is_absolute() {
                locator
            } else {
                std::env::current_dir()
                    .map_err(|error| Error::Acquisition(error.to_string()))?
                    .join(locator)
            };
            let identity = FileKey::new(&locator);
            Ok(Self::new(locator, identity))
        })
        .await
        .map_err(|_| Error::Unavailable("source locator worker panicked"))?
    }
}

/// Decoder facts obtained without unpacking the sensor.
#[derive(Clone, Debug)]
pub struct InspectedHeader {
    key: CaptureKey,
    pub capture_time: Option<CaptureTime>,
    pub capture_flip: Result<i32, Error>,
}

impl InspectedHeader {
    pub fn key(&self) -> &CaptureKey {
        &self.key
    }

    pub fn into_key(self) -> CaptureKey {
        self.key
    }

    fn for_file(mut self, file: CaptureFile) -> Self {
        self.key = CaptureKey::from_file(file, self.key.info().clone());
        self
    }
}

pub(super) async fn read(request: InspectionRequest) -> Result<InspectedHeader, Error> {
    crate::run_blocking(move || {
        let header = antitone_raw::capture::inspect(request.file.key.path())?;
        let info = CaptureInfo::for_registration(&header)?;
        Ok(InspectedHeader {
            key: CaptureKey::from_file(request.file, info),
            capture_time: CaptureTime::from_exif(&header.date_time_original),
            capture_flip: header.capture_flip().map_err(Into::into),
        })
    })
    .await
    .map_err(|_| Error::Unavailable("source header worker panicked"))?
}

type Read = BoxFuture<'static, Result<InspectedHeader, Error>>;

#[derive(Default)]
struct FileMetadataEntry {
    capture_time: Option<Option<CaptureTime>>,
    inspection: Option<Entry>,
}

enum Entry {
    Reading(WeakShared<Read>),
    Known(Box<InspectedHeader>),
}

/// Small decoder facts live for the acquisition scope, independent of pixel retention.
#[derive(Default)]
pub(super) struct Headers(Mutex<HashMap<FileKey, FileMetadataEntry>>);

impl Headers {
    pub(super) async fn inspect(
        &self,
        request: InspectionRequest,
        read: impl FnOnce(InspectionRequest) -> Read,
    ) -> Result<InspectedHeader, Error> {
        let file = request.file;
        let flight = {
            let mut headers = self.0.lock().unwrap();
            let entry = headers.entry(file.key.clone()).or_default();
            let existing = match &entry.inspection {
                Some(Entry::Known(header)) => return Ok(header.as_ref().clone().for_file(file)),
                Some(Entry::Reading(flight)) => flight.upgrade(),
                None => None,
            };
            existing.unwrap_or_else(|| {
                let request = InspectionRequest::new(file.key.path().to_owned(), file.key.clone());
                let flight = read(request).shared();
                entry.inspection =
                    Some(Entry::Reading(flight.downgrade().expect("new header read")));
                flight
            })
        };

        // Check the backend's identity before rebinding the locator for each waiter.
        let result = flight.clone().await.and_then(|header| {
            if header.key.file() != &file.key {
                return Err(Error::Acquisition(
                    "header differs from requested source".into(),
                ));
            }
            Ok(header)
        });
        let mut headers = self.0.lock().unwrap();
        if let Some(entry) = headers.get_mut(&file.key)
            && let Some(Entry::Reading(pending)) = &entry.inspection
            && pending
                .upgrade()
                .is_some_and(|pending| pending.ptr_eq(&flight))
        {
            match &result {
                Ok(header) => {
                    entry.capture_time.get_or_insert(header.capture_time);
                    entry.inspection = Some(Entry::Known(Box::new(header.clone())));
                }
                Err(_) if entry.capture_time.is_some() => entry.inspection = None,
                Err(_) => {
                    headers.remove(&file.key);
                }
            }
        }
        result.map(|header| header.for_file(file))
    }

    pub(super) fn observe(&self, loaded: &crate::LoadedCapture) {
        self.0
            .lock()
            .unwrap()
            .entry(loaded.file().clone())
            .or_default()
            .capture_time
            .get_or_insert_with(|| {
                CaptureTime::from_exif(&loaded.raw().header().date_time_original)
            });
    }

    pub(super) async fn capture_time(&self, file: FileKey) -> Result<Option<CaptureTime>, Error> {
        let cached = self
            .0
            .lock()
            .unwrap()
            .get(&file)
            .and_then(|entry| entry.capture_time);
        if let Some(time) = cached {
            return Ok(time);
        }
        let path = file.path().to_owned();
        let bytes = crate::run_blocking(move || antitone_raw::read_capture_time(&path))
            .await
            .map_err(|_| Error::Unavailable("capture time worker panicked"))??;
        let time = CaptureTime::from_exif(&bytes);
        let mut headers = self.0.lock().unwrap();
        Ok(*headers
            .entry(file)
            .or_default()
            .capture_time
            .get_or_insert(time))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CaptureLoader, CaptureProvider, Priority};
    use futures_lite::future::{block_on, poll_once};

    #[test]
    fn inspection_reports_valid_exif_original_time_not_digitization() {
        let loader = CaptureLoader::new();
        let provider = loader.provider(None);
        let inspect = |tag, date| {
            let raw = crate::raw_fixture::bayer_dng_with_exif_date(tag, date);
            let request = InspectionRequest::new(raw.path().into(), FileKey::new(raw.path()));
            block_on(provider.inspect(request)).unwrap().capture_time
        };
        let leap_day = b"2024:02:29 15:07:18\0";
        assert_eq!(
            inspect(0x9003, leap_day),
            Some(20240229150718u64.try_into().unwrap())
        );
        assert_eq!(inspect(0x9004, leap_day), None);
        assert_eq!(inspect(0x9003, b"2023:02:29 15:07:18\0"), None);
    }

    #[test]
    fn date_only_admission_retains_file_facts_without_admitting_a_header() {
        let raw = crate::raw_fixture::bayer_dng_with_exif_date(0x9003, b"2025:01:02 09:00:00\0");
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cold.dng");
        let file = FileKey::from_locator(&path);
        let scope = std::sync::Arc::new(crate::PixelCache::new(0));
        assert!(block_on(scope.capture_time(file.clone())).is_err());

        std::fs::copy(raw.path(), &path).unwrap();
        let expected = Some(20250102090000.try_into().unwrap());
        assert_eq!(
            block_on(scope.capture_time(file.clone())).unwrap(),
            expected
        );
        std::fs::remove_file(&path).unwrap();

        let request = InspectionRequest::new(path, file.clone());
        let loader = CaptureLoader::new();
        let provider = loader.provider(Some(scope.clone()));
        assert!(block_on(provider.inspect(request)).is_err());
        let cached = block_on(poll_once(scope.capture_time(file))).expect("date cache hit");
        assert_eq!(cached.unwrap(), expected);
        loader.close_and_wait().unwrap();
    }

    #[test]
    fn an_inspected_file_without_original_capture_time_does_not_need_another_read() {
        let raw = crate::raw_fixture::bayer_dng_with_exif_date(0x9004, b"2025:01:02 09:00:00\0");
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("scanned.dng");
        std::fs::copy(raw.path(), &path).unwrap();
        let file = FileKey::new(&path);
        let scope = crate::PixelCache::new(0);
        assert_eq!(block_on(scope.capture_time(file.clone())).unwrap(), None);
        std::fs::remove_file(path).unwrap();
        let cached = block_on(poll_once(scope.capture_time(file))).expect("undated cache hit");
        assert_eq!(cached.unwrap(), None);
    }

    #[test]
    fn cached_inspection_joins_the_backend_read_and_preserves_each_waiters_locator() {
        use std::sync::Arc;

        struct Backend(Mutex<Option<futures_channel::oneshot::Receiver<()>>>);

        impl CaptureProvider for Backend {
            fn inspect(
                &self,
                request: InspectionRequest,
            ) -> BoxFuture<'_, Result<InspectedHeader, Error>> {
                let resume = self
                    .0
                    .lock()
                    .unwrap()
                    .take()
                    .expect("only one backend read");
                Box::pin(async move {
                    resume.await.unwrap();
                    let mut header = read(request).await?;
                    header.capture_flip = Err(Error::Unavailable("backend withheld pose"));
                    Ok(header)
                })
            }

            fn load_capture(&self, _: CaptureKey, _: Priority) -> crate::CaptureFuture<'_> {
                panic!("inspection must not load pixels");
            }
        }

        block_on(async {
            let raw = crate::raw_fixture::bayer_dng();
            let file = FileKey::new(raw.path());
            let alias = raw.path().with_file_name("another-locator.dng");

            let (release, resume) = futures_channel::oneshot::channel();
            let backend = Arc::new(Backend(Mutex::new(Some(resume))));
            let scope = Arc::new(crate::PixelCache::new(0));
            let viewer = scope.provider(backend.clone());
            let export = scope.provider_without_pixel_retention(backend.clone());
            let original = InspectionRequest::new(raw.path().to_owned(), file.clone());
            let mut first = viewer.inspect(original.clone());
            assert!(poll_once(&mut first).await.is_none());
            assert!(
                backend.0.lock().unwrap().is_none(),
                "must inspect through the backend"
            );

            let mut second = export.inspect(InspectionRequest::new(alias.clone(), file.clone()));
            assert!(poll_once(&mut second).await.is_none());
            drop(first);
            drop(viewer);
            release.send(()).unwrap();
            let header = second.await.unwrap();
            assert_eq!(header.key().file(), &file);
            assert_eq!(header.key().path(), alias);
            assert!(matches!(
                header.capture_flip,
                Err(Error::Unavailable("backend withheld pose"))
            ));

            let hit = export.inspect(original).await.unwrap();
            assert_eq!(hit.key().path(), raw.path());
            assert!(hit.capture_flip.is_err());
        });
    }

    #[test]
    fn another_files_header_is_neither_relabelled_nor_retained() {
        let raw = crate::raw_fixture::bayer_dng();
        let other = crate::raw_fixture::bayer_dng();
        let request =
            |path: &std::path::Path| InspectionRequest::new(path.to_owned(), FileKey::new(path));
        let headers = Headers::default();
        let wrong = block_on(headers.inspect(request(raw.path()), |_| {
            Box::pin(read(request(other.path())))
        }));
        assert!(matches!(wrong, Err(Error::Acquisition(_))));
        let correct =
            block_on(headers.inspect(request(raw.path()), |r| Box::pin(read(r)))).unwrap();
        assert_eq!(correct.key().file(), &FileKey::new(raw.path()));
    }

    #[test]
    fn an_old_failed_waiter_cannot_discard_a_successful_retry() {
        block_on(async {
            let raw = crate::raw_fixture::bayer_dng();
            let request = InspectionRequest::new(raw.path().to_owned(), FileKey::new(raw.path()));
            let headers = Headers::default();
            let (fail, resume) = futures_channel::oneshot::channel();
            let mut first = Box::pin(headers.inspect(request.clone(), |_| {
                Box::pin(async move {
                    resume.await.unwrap();
                    Err(Error::Raw("first read failed".into()))
                })
            }));
            let mut second = Box::pin(headers.inspect(request.clone(), |_| {
                panic!("the second waiter must join the running read")
            }));
            assert!(poll_once(&mut first).await.is_none());
            assert!(poll_once(&mut second).await.is_none());
            fail.send(()).unwrap();
            assert!(first.await.is_err());

            headers
                .inspect(request.clone(), |request| Box::pin(read(request)))
                .await
                .unwrap();
            assert!(second.await.is_err());
            headers
                .inspect(request, |_| {
                    panic!("the successful retry must remain cached")
                })
                .await
                .unwrap();
        });
    }

    #[test]
    fn scoped_providers_retry_failed_reads_and_share_headers_without_pixel_retention() {
        let raw = crate::raw_fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("restore.dng");
        let identity = FileKey::from_locator(&path);

        let request = InspectionRequest::new(path.clone(), identity.clone());
        let loader = CaptureLoader::new();
        let scope = std::sync::Arc::new(crate::PixelCache::new(1 << 20));
        let viewer = scope.provider(loader.provider(None));
        let export = scope.provider_without_pixel_retention(loader.provider(None));
        assert!(block_on(viewer.inspect(request.clone())).is_err());
        std::fs::copy(raw.path(), &path).unwrap();
        let header = block_on(export.inspect(request.clone())).unwrap();
        assert!(header.key().info().transforms.as_shot.is_some());
        let key = header.into_key();
        let decoded = block_on(export.load_capture(key.clone(), Priority::Foreground)).unwrap();
        assert_eq!(decoded.info(), key.info());
        assert!(
            scope.get(&key).is_none(),
            "export does not admit pixels into the editor cache"
        );
        drop(decoded);
        scope.set_budget(0);
        std::fs::remove_file(&path).unwrap();
        assert!(block_on(viewer.inspect(request.clone())).is_ok());
        assert!(
            block_on(loader.inspect(request.clone())).is_err(),
            "header facts belong to the scope"
        );

        let weak = std::sync::Arc::downgrade(&scope);
        drop((viewer, scope));
        assert!(
            weak.upgrade().is_none(),
            "export does not retain the editor's pixel cache"
        );
        assert!(block_on(export.inspect(request)).is_ok());
        loader.close_and_wait().unwrap();
    }

    #[test]
    fn inspection_and_decode_preserve_as_shot_metadata_without_applying_gains() {
        let raw = crate::raw_fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let request = InspectionRequest::new(raw.path().to_owned(), FileKey::new(raw.path()));
        let loader = CaptureLoader::new();
        let header = block_on(loader.inspect(request)).unwrap();
        assert_eq!(header.capture_flip.unwrap(), 0);
        let loaded = block_on(loader.load_capture(header.key, Priority::Foreground)).unwrap();
        let capture = loaded.raw();
        assert_ne!(
            loaded.info().transforms.as_shot,
            Some(loaded.info().transforms.unity)
        );
        let antitone_raw::capture::Samples::Mosaic { sites, .. } = capture.samples() else {
            panic!("expected mosaic")
        };
        assert_eq!(&sites[..2], &[8000, 16000]);
        assert_eq!(&sites[64..66], &[16000, 24000]);
        loader.close_and_wait().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn inspection_uses_captured_identity_but_loading_still_uses_the_locator() {
        let raw = crate::raw_fixture::bayer_dng();
        let directory = tempfile::tempdir().unwrap();
        let locator = directory.path().join("alias.dng");
        std::os::unix::fs::symlink(raw.path(), &locator).unwrap();
        let identity = FileKey::new(&locator);
        assert_ne!(identity.path(), locator);
        std::fs::remove_file(&locator).unwrap();
        let request = InspectionRequest::new(locator.clone(), identity.clone());
        let loader = CaptureLoader::new();
        let provider = loader.provider(None);
        let header = block_on(provider.inspect(request)).unwrap();
        assert_eq!(header.key().file(), &identity);
        assert_eq!(header.key().path(), locator);

        assert!(block_on(provider.load_capture(header.into_key(), Priority::Foreground)).is_err());
        loader.close_and_wait().unwrap();
    }
}
