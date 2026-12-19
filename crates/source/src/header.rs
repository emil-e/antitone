use super::{
    CaptureTime, Development, DevelopmentRequest, FileKey, SourceKey, identity::SourceFile,
};
use crate::{Error, SourcePreview};
use futures_util::{
    FutureExt,
    future::{BoxFuture, WeakShared},
};
use std::{collections::HashMap, path::PathBuf, sync::Mutex};

/// The captured file and how the caller wants its RAW developed.
#[derive(Clone, Debug, PartialEq)]
pub struct InspectionRequest {
    file: SourceFile,
    pub development: DevelopmentRequest,
}

impl InspectionRequest {
    pub fn new(locator: PathBuf, identity: FileKey, development: DevelopmentRequest) -> Self {
        Self {
            file: SourceFile::new(locator, identity),
            development,
        }
    }

    /// Resolve a locator and its file identity on a blocking worker.
    pub async fn capture(locator: PathBuf, development: DevelopmentRequest) -> Result<Self, Error> {
        crate::run_blocking(move || {
            let locator = if locator.is_absolute() {
                locator
            } else {
                std::env::current_dir()
                    .map_err(|error| Error::Acquisition(error.to_string()))?
                    .join(locator)
            };
            let identity = FileKey::new(&locator);
            Ok(Self::new(locator, identity, development))
        })
        .await
        .map_err(|_| Error::Unavailable("source locator worker panicked"))?
    }
}

/// Decoder facts obtained without unpacking or developing the RAW.
#[derive(Clone, Debug)]
pub struct InspectedHeader {
    pub(super) key: SourceKey,
    pub capture_time: Option<CaptureTime>,
    pub capture_flip: Result<i32, Error>,
    pub viewing: SourcePreview,
}

impl InspectedHeader {
    pub fn key(&self) -> &SourceKey {
        &self.key
    }

    pub fn into_key(self) -> SourceKey {
        self.key
    }
}

/// Inspect a captured RAW on a blocking worker, without retaining its native handle.
pub(super) async fn read(request: InspectionRequest) -> Result<InspectedHeader, Error> {
    crate::run_blocking(move || {
        let (raw, development) = Development::read_header_with(
            request.file.key.path(),
            Some(&request.file.key),
            request.development,
        )?;
        Ok(facts(
            SourceKey::from_file(request.file, development),
            &raw.metadata(),
        ))
    })
    .await
    .map_err(|_| Error::Unavailable("source header worker panicked"))?
}

type Read = BoxFuture<'static, Result<InspectedHeader, Error>>;
#[derive(Default)]
struct FileMetadataEntry {
    capture_time: Option<Option<CaptureTime>>,
    requests: Vec<(DevelopmentRequest, Entry)>,
    // Viewing metadata from native leases describes their resolved development.
    // It does not answer a new RAW inspection request.
    developed_viewing: Vec<(Development, SourcePreview)>,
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
        if request
            .development
            .white_balance_override
            .is_some_and(|gains| gains.iter().any(|gain| gain.is_nan()))
        {
            return read(request).await;
        }
        let InspectionRequest { file, development } = request;
        let flight = {
            let mut headers = self.0.lock().unwrap();
            let entries = &mut headers.entry(file.key.clone()).or_default().requests;
            let index = entries.iter().position(|(known, _)| *known == development);
            let existing = match index.map(|i| &entries[i].1) {
                Some(Entry::Known(header)) => return Ok(for_file(header.as_ref().clone(), file)),
                Some(Entry::Reading(flight)) => flight.upgrade(),
                None => None,
            };
            if let Some(flight) = existing {
                flight
            } else {
                // The caller locator affects subsequent pixel loading, not the header read.
                let request = InspectionRequest::new(
                    file.key.path().to_owned(),
                    file.key.clone(),
                    development,
                );
                let flight = read(request).shared();
                let entry = Entry::Reading(flight.downgrade().expect("new header read"));
                if let Some(index) = index {
                    entries[index].1 = entry;
                } else {
                    entries.push((development, entry));
                }
                flight
            }
        };

        // Check the backend's identity before rebinding the locator for each waiter.
        let result = flight.clone().await.and_then(|header| {
            if header.key.file() != &file.key || header.key.development().mode != development.mode {
                return Err(Error::Acquisition(
                    "header differs from requested source".into(),
                ));
            }
            Ok(header)
        });
        let mut headers = self.0.lock().unwrap();
        if let Some(file_headers) = headers.get_mut(&file.key)
            && let Some(index) = file_headers
                .requests
                .iter()
                .position(|(_, entry)| match entry {
                    Entry::Reading(pending) => pending
                        .upgrade()
                        .is_some_and(|pending| pending.ptr_eq(&flight)),
                    Entry::Known(_) => false,
                })
        {
            match &result {
                Ok(header) => {
                    file_headers.capture_time.get_or_insert(header.capture_time);
                    file_headers.requests[index].1 = Entry::Known(Box::new(header.clone()));
                }
                Err(_) => {
                    file_headers.requests.remove(index);
                    if file_headers.requests.is_empty()
                        && file_headers.developed_viewing.is_empty()
                        && file_headers.capture_time.is_none()
                    {
                        headers.remove(&file.key);
                    }
                }
            }
        }
        result.map(|header| for_file(header, file))
    }

    /// An admitted native lease supplies facts for its exact resolved gains only.
    pub(super) fn observe_developed(&self, key: &SourceKey, source: &crate::DevelopedSource) {
        if source.path() != key.file().path() {
            return;
        }
        let expected = key.development();
        let mut headers = self.0.lock().unwrap();
        let file = headers.entry(key.file().clone()).or_default();
        let metadata = source.metadata();
        file.capture_time
            .get_or_insert_with(|| metadata.capture_time());
        if file.viewing(expected).is_none() {
            let viewing = metadata.source_preview(expected.white_balance);
            file.developed_viewing.push((expected.clone(), viewing));
        }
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

    pub(super) fn viewing(&self, key: &SourceKey) -> Option<SourcePreview> {
        let headers = self.0.lock().unwrap();
        headers.get(key.file())?.viewing(key.development())
    }
}

impl FileMetadataEntry {
    fn viewing(&self, development: &Development) -> Option<SourcePreview> {
        self.requests
            .iter()
            .find_map(|(_, entry)| match entry {
                Entry::Known(header) if header.key().development() == development => {
                    Some(header.viewing)
                }
                _ => None,
            })
            .or_else(|| {
                self.developed_viewing
                    .iter()
                    .find_map(|(known, preview)| (known == development).then_some(*preview))
            })
    }
}

fn facts(key: SourceKey, metadata: &crate::raw::Metadata) -> InspectedHeader {
    let viewing = metadata.source_preview(key.development().white_balance);
    InspectedHeader {
        key,
        capture_time: metadata.capture_time(),
        capture_flip: metadata.capture_flip().map_err(Into::into),
        viewing,
    }
}

fn for_file(mut header: InspectedHeader, file: SourceFile) -> InspectedHeader {
    header.key = SourceKey::from_file(file, header.key.development().clone());
    header
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DevelopmentWhiteBalance, Priority, SourceLoader, SourceProvider};
    use futures_lite::future::{block_on, poll_once};

    #[test]
    fn date_only_admission_retains_file_facts_without_admitting_a_development() {
        let raw = crate::raw::fixture::bayer_dng_with_exif_date(0x9003, b"2025:01:02 09:00:00\0");
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("cold.dng");
        let file = FileKey::from_locator(&path);
        let scope = std::sync::Arc::new(crate::SourceCache::new(0));
        assert!(block_on(scope.capture_time(file.clone())).is_err());

        std::fs::copy(raw.path(), &path).unwrap();
        let expected = Some(20250102090000.try_into().unwrap());
        assert_eq!(
            block_on(scope.capture_time(file.clone())).unwrap(),
            expected
        );
        std::fs::remove_file(&path).unwrap();

        let unity = DevelopmentRequest::new(DevelopmentWhiteBalance::Unity);
        let request = InspectionRequest::new(path, file.clone(), unity);
        let loader = SourceLoader::new();
        let provider = loader.provider(Some(scope.clone()));
        assert!(block_on(provider.inspect(request)).is_err());
        let cached = block_on(poll_once(scope.capture_time(file))).expect("date cache hit");
        assert_eq!(cached.unwrap(), expected);
        loader.close_and_wait().unwrap();
    }

    #[test]
    fn an_inspected_file_without_original_capture_time_does_not_need_another_read() {
        let raw = crate::raw::fixture::bayer_dng_with_exif_date(0x9004, b"2025:01:02 09:00:00\0");
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("scanned.dng");
        std::fs::copy(raw.path(), &path).unwrap();
        let file = FileKey::new(&path);
        let scope = crate::SourceCache::new(0);
        assert_eq!(block_on(scope.capture_time(file.clone())).unwrap(), None);
        std::fs::remove_file(path).unwrap();
        let cached = block_on(poll_once(scope.capture_time(file))).expect("undated cache hit");
        assert_eq!(cached.unwrap(), None);
    }

    #[test]
    fn cached_inspection_joins_the_backend_read_and_preserves_each_waiters_locator() {
        use std::sync::Arc;

        struct Backend(Mutex<Option<futures_channel::oneshot::Receiver<()>>>);

        impl SourceProvider for Backend {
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

            fn load_source(&self, _: SourceKey, _: Priority) -> crate::SourceFuture<'_> {
                panic!("inspection must not load pixels");
            }
        }

        block_on(async {
            let raw = crate::raw::fixture::bayer_dng();
            let file = FileKey::new(raw.path());
            let alias = raw.path().with_file_name("another-locator.dng");
            let unity = DevelopmentRequest::new(DevelopmentWhiteBalance::Unity);
            let (release, resume) = futures_channel::oneshot::channel();
            let backend = Arc::new(Backend(Mutex::new(Some(resume))));
            let scope = Arc::new(crate::SourceCache::new(0));
            let viewer = scope.provider(backend.clone());
            let export = scope.provider_without_pixel_retention(backend.clone());
            let original = InspectionRequest::new(raw.path().to_owned(), file.clone(), unity);
            let mut first = viewer.inspect(original.clone());
            assert!(poll_once(&mut first).await.is_none());
            assert!(
                backend.0.lock().unwrap().is_none(),
                "must inspect through the backend"
            );

            let mut second =
                export.inspect(InspectionRequest::new(alias.clone(), file.clone(), unity));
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
        let raw = crate::raw::fixture::bayer_dng();
        let other = crate::raw::fixture::bayer_dng();
        let request = |path: &std::path::Path| {
            InspectionRequest::new(
                path.to_owned(),
                FileKey::new(path),
                DevelopmentRequest::new(DevelopmentWhiteBalance::Unity),
            )
        };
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
            let raw = crate::raw::fixture::bayer_dng();
            let request = InspectionRequest::new(
                raw.path().to_owned(),
                FileKey::new(raw.path()),
                DevelopmentRequest::new(DevelopmentWhiteBalance::Unity),
            );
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
        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("restore.dng");
        let identity = FileKey::from_locator(&path);
        let as_shot = DevelopmentRequest::new(DevelopmentWhiteBalance::AsShot);
        let request = InspectionRequest::new(path.clone(), identity.clone(), as_shot);
        let loader = SourceLoader::for_tests();
        let scope = std::sync::Arc::new(crate::SourceCache::new(1 << 20));
        let viewer = scope.provider(loader.provider(None));
        let export = scope.provider_without_pixel_retention(loader.provider(None));
        assert!(block_on(viewer.inspect(request.clone())).is_err());
        std::fs::copy(raw.path(), &path).unwrap();
        let header = block_on(export.inspect(request.clone())).unwrap();
        assert_eq!(header.key().development().white_balance, [2., 1., 3., 1.]);
        let key = header.into_key();
        let developed = block_on(export.load_source(key.clone(), Priority::Foreground)).unwrap();
        assert_eq!(developed.white_balance(), [2., 1., 3., 1.]);
        assert!(
            scope.get(&key).is_none(),
            "export does not admit pixels into the editor cache"
        );
        drop(developed);
        scope.set_budget(0);
        std::fs::remove_file(&path).unwrap();
        assert!(block_on(viewer.inspect(request.clone())).is_ok());
        assert!(
            block_on(loader.inspect(request.clone())).is_err(),
            "header facts belong to the scope"
        );
        let unity = DevelopmentRequest::new(DevelopmentWhiteBalance::Unity);
        assert!(
            block_on(viewer.inspect(InspectionRequest::new(path, identity, unity))).is_err(),
            "a different requested development must not reuse the as-shot header"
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
    fn inspected_development_drives_the_provider_without_reapplying_as_shot_gains() {
        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let request = InspectionRequest::new(
            raw.path().to_owned(),
            FileKey::new(raw.path()),
            DevelopmentRequest::new(DevelopmentWhiteBalance::AsShot)
                .with_white_balance(Some([1.; 4])),
        );
        let loader = SourceLoader::for_tests();
        let provider = loader.provider(None);
        let header = block_on(provider.inspect(request)).unwrap();
        assert_eq!(header.capture_flip.unwrap(), 0);
        assert_eq!(
            header.key.development().mode,
            DevelopmentWhiteBalance::AsShot
        );
        assert_eq!(header.key.development().white_balance, [1.; 4]);

        let pixels = block_on(provider.load_source(header.key, Priority::Foreground)).unwrap();
        assert_eq!(pixels.white_balance(), [1.; 4]);
        loader.close_and_wait().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn inspection_uses_captured_identity_but_loading_still_uses_the_locator() {
        let raw = crate::raw::fixture::bayer_dng();
        let directory = tempfile::tempdir().unwrap();
        let locator = directory.path().join("alias.dng");
        std::os::unix::fs::symlink(raw.path(), &locator).unwrap();
        let identity = FileKey::new(&locator);
        assert_ne!(identity.path(), locator);
        std::fs::remove_file(&locator).unwrap();
        let request = InspectionRequest::new(
            locator.clone(),
            identity.clone(),
            DevelopmentRequest::new(DevelopmentWhiteBalance::Unity),
        );
        let loader = SourceLoader::new();
        let provider = loader.provider(None);
        let header = block_on(provider.inspect(request)).unwrap();
        assert_eq!(header.key().file(), &identity);
        assert_eq!(header.key().path(), locator);

        assert!(block_on(provider.load_source(header.into_key(), Priority::Foreground)).is_err());
        loader.close_and_wait().unwrap();
    }
}
