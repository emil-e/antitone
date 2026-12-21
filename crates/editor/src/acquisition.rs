//! Photographic and camera acquisition over the same document-scoped provider.
use crate::{
    photo_acquisition::Photos,
    source::{CameraPreviews, PixelCache, SourceProvider, camera_previews::disk::DiskCache},
};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) struct Acquisition {
    pub(crate) photos: Photos,
    pub(crate) previews: CameraPreviews,
}

impl Acquisition {
    pub(crate) fn new(
        backend: Arc<dyn SourceProvider>,
        cache: Arc<PixelCache>,
        disk: Option<DiskCache>,
    ) -> Self {
        let sources = cache.provider(backend);
        Self {
            previews: CameraPreviews::new(sources.clone(), cache, disk),
            photos: Photos { sources },
        }
    }
}
