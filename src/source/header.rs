use super::{
    CaptureTime, Development, DevelopmentRequest, FileKey, SourceKey, identity::SourceFile,
};
use crate::{Error, geometry::Orientation, raw::SourcePreview};
use futures_util::{
    FutureExt,
    future::{BoxFuture, WeakShared},
};
use std::{collections::HashMap, path::PathBuf, sync::Mutex};

/// The captured file and how the caller wants its RAW developed.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceRequest {
    file: SourceFile,
    pub development: DevelopmentRequest,
}

impl SourceRequest {
    pub fn new(locator: PathBuf, identity: FileKey, development: DevelopmentRequest) -> Self {
        Self {
            file: SourceFile::new(locator, identity),
            development,
        }
    }

    /// Capture the identity of a file not already registered with the document.
    pub(crate) async fn capture(
        locator: PathBuf,
        development: DevelopmentRequest,
    ) -> Result<Self, Error> {
        crate::background::run(move |cancelled| {
            if cancelled.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let locator = if locator.is_absolute() {
                locator
            } else {
                std::env::current_dir()
                    .map_err(|error| Error::Project(error.to_string()))?
                    .join(locator)
            };
            let identity = FileKey::new(&locator);
            Ok(Self::new(locator, identity, development))
        })
        .await
        .map_err(|_| Error::UnusableSample("source locator worker panicked"))?
    }
}

/// Decoder facts obtained without unpacking or developing the RAW.
#[derive(Clone, Debug)]
pub struct InspectedHeader {
    pub(super) key: SourceKey,
    pub capture_time: Option<CaptureTime>,
    pub orientation: Result<Orientation, Error>,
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
pub(super) async fn read(request: SourceRequest) -> Result<InspectedHeader, Error> {
    crate::background::run(move |cancelled| {
        if cancelled.is_cancelled() {
            return Err(Error::Cancelled);
        }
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
    .map_err(|_| Error::UnusableSample("source header worker panicked"))?
}

type Read = BoxFuture<'static, Result<InspectedHeader, Error>>;
#[derive(Default)]
struct FileHeaders {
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
pub(super) struct Headers(Mutex<HashMap<FileKey, FileHeaders>>);

impl Headers {
    pub(super) async fn inspect(
        &self,
        request: SourceRequest,
        read: impl FnOnce(SourceRequest) -> Read,
    ) -> Result<InspectedHeader, Error> {
        if request
            .development
            .white_balance_override
            .is_some_and(|gains| gains.iter().any(|gain| gain.is_nan()))
        {
            return read(request).await;
        }
        let SourceRequest { file, development } = request;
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
                let request =
                    SourceRequest::new(file.key.path().to_owned(), file.key.clone(), development);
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

        let result = flight.clone().await;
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
                    file_headers.requests[index].1 = Entry::Known(Box::new(header.clone()))
                }
                Err(_) => {
                    file_headers.requests.remove(index);
                    if file_headers.requests.is_empty() && file_headers.developed_viewing.is_empty()
                    {
                        headers.remove(&file.key);
                    }
                }
            }
        }
        result.map(|header| for_file(header, file))
    }

    /// An admitted native lease supplies facts for its exact resolved gains only.
    pub(super) fn observe_developed(&self, key: &SourceKey, source: &crate::scan::DevelopedSource) {
        if source.path() != key.file().path() {
            return;
        }
        let expected = key.development();
        let mut headers = self.0.lock().unwrap();
        let file = headers.entry(key.file().clone()).or_default();
        if file.viewing(expected).is_none() {
            let viewing = source.metadata().source_preview(expected.white_balance);
            file.developed_viewing.push((expected.clone(), viewing));
        }
    }

    pub(super) fn capture_time(&self, file: &FileKey) -> Option<Option<CaptureTime>> {
        let headers = self.0.lock().unwrap();
        headers
            .get(file)?
            .requests
            .iter()
            .find_map(|(_, entry)| match entry {
                Entry::Known(header) => Some(header.capture_time),
                Entry::Reading(_) => None,
            })
    }

    pub(super) fn viewing(&self, key: &SourceKey) -> Option<SourcePreview> {
        let headers = self.0.lock().unwrap();
        headers.get(key.file())?.viewing(key.development())
    }
}

impl FileHeaders {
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
        orientation: metadata.photo_orientation(),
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
    use crate::source::{DevelopmentWhiteBalance, Priority, SourceLoader, SourceProvider};
    use futures_lite::future::{block_on, poll_once};

    #[test]
    fn joined_header_waiter_survives_departure_and_keeps_its_own_locator() {
        block_on(async {
            let raw = crate::raw::fixture::bayer_dng();
            let file = FileKey::new(raw.path());
            let alias = raw.path().with_file_name("another-locator.dng");
            let unity = DevelopmentRequest::new(DevelopmentWhiteBalance::Unity);
            let headers = Headers::default();
            let (entered, started) = futures_channel::oneshot::channel();
            let (release, resume) = futures_channel::oneshot::channel();
            let mut first = Box::pin(headers.inspect(
                SourceRequest::new(raw.path().to_owned(), file.clone(), unity),
                |request| {
                    Box::pin(async move {
                        entered.send(()).unwrap();
                        resume.await.unwrap();
                        read(request).await
                    })
                },
            ));
            assert!(poll_once(&mut first).await.is_none());
            started.await.unwrap();
            let alias_request = SourceRequest::new(alias.clone(), file.clone(), unity);
            let mut second = Box::pin(headers.inspect(alias_request.clone(), |_| {
                panic!("the alias must join the running header read")
            }));
            assert!(poll_once(&mut second).await.is_none());
            drop(first);
            release.send(()).unwrap();
            let header = second.await.unwrap();
            assert_eq!(header.key().file(), &file);
            assert_eq!(header.key().path(), alias);
            let hit = headers
                .inspect(alias_request, |_| panic!("expected a completed header hit"))
                .await
                .unwrap();
            assert_eq!(hit.key().path(), alias);
        });
    }

    #[test]
    fn an_old_failed_waiter_cannot_discard_a_successful_retry() {
        block_on(async {
            let raw = crate::raw::fixture::bayer_dng();
            let request = SourceRequest::new(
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
        let request = SourceRequest::new(path.clone(), identity.clone(), as_shot);
        let loader = SourceLoader::new();
        let scope = std::sync::Arc::new(crate::source::SourceCache::new(1 << 20));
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
            block_on(viewer.inspect(SourceRequest::new(path, identity, unity))).is_err(),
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
        let request = SourceRequest::new(
            raw.path().to_owned(),
            FileKey::new(raw.path()),
            DevelopmentRequest::new(DevelopmentWhiteBalance::AsShot)
                .with_white_balance(Some([1.; 4])),
        );
        let loader = SourceLoader::new();
        let provider = loader.provider(None);
        let header = block_on(provider.inspect(request)).unwrap();
        assert_eq!(header.orientation.unwrap(), Orientation::default());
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
        let request = SourceRequest::new(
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
