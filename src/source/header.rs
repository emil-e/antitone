use super::{
    CaptureTime, Development, DevelopmentRequest, FileKey, SourceKey, identity::SourceFile,
};
use crate::{Error, geometry::Orientation, raw::SourcePreview};
use std::path::PathBuf;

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
}

/// Decoder facts obtained without unpacking or developing the RAW.
#[derive(Debug)]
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
pub async fn inspect(request: SourceRequest) -> Result<InspectedHeader, Error> {
    read(
        request.file.locator,
        Some(request.file.key),
        request.development,
    )
    .await
}

/// A reference outside the document has no captured canonical identity yet.
pub(crate) async fn inspect_reference(
    locator: PathBuf,
    development: DevelopmentRequest,
) -> Result<InspectedHeader, Error> {
    read(locator, None, development).await
}

async fn read(
    locator: PathBuf,
    identity: Option<FileKey>,
    request: DevelopmentRequest,
) -> Result<InspectedHeader, Error> {
    crate::background::run(move |_| {
        let path = identity.as_ref().map_or(locator.as_path(), FileKey::path);
        let (raw, development) = Development::read_header_with(path, identity.as_ref(), request)?;
        let metadata = raw.metadata();
        let viewing = metadata.source_preview(development.white_balance);
        let file = SourceFile::new(locator, raw.file);
        Ok(InspectedHeader {
            key: SourceKey::from_file(file, development),
            capture_time: metadata.capture_time(),
            orientation: metadata.photo_orientation(),
            viewing,
        })
    })
    .await
    .map_err(|_| Error::UnusableSample("source header worker panicked"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{DevelopmentWhiteBalance, Priority, SourceLoader};
    use futures_lite::future::block_on;

    #[test]
    fn inspected_development_drives_the_provider_without_reapplying_as_shot_gains() {
        let raw = crate::raw::fixture::bayer_dng_with_as_shot([8000, 16000, 24000], [2, 1, 3]);
        let request = SourceRequest::new(
            raw.path().to_owned(),
            FileKey::new(raw.path()),
            DevelopmentRequest::new(DevelopmentWhiteBalance::AsShot)
                .with_white_balance(Some([1.; 4])),
        );
        let header = block_on(inspect(request)).unwrap();
        assert_eq!(header.orientation.unwrap(), Orientation::default());
        assert_eq!(
            header.key.development().mode,
            DevelopmentWhiteBalance::AsShot
        );
        assert_eq!(header.key.development().white_balance, [1.; 4]);

        let loader = SourceLoader::new();
        let provider = loader.provider(None);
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
        let header = block_on(inspect(request)).unwrap();
        assert_eq!(header.key().file(), &identity);
        assert_eq!(header.key().path(), locator);

        let loader = SourceLoader::new();
        let provider = loader.provider(None);
        assert!(block_on(provider.load_source(header.into_key(), Priority::Foreground)).is_err());
        loader.close_and_wait().unwrap();
    }
}
