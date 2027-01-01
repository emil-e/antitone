//! Physical RAW acquisition, immutable camera samples and optional retention.
pub use antitone_raw::acquisition;
pub mod camera_basis;
mod error;
mod sample_grid;
pub use camera_basis::validate_camera_matrix;
pub use error::Error;
pub use sample_grid::SampleGrid;

/// Continuous-source admission envelope, covering the full signed Sony shading table (< 2^8).
pub const MAX_SOURCE_GAIN: f64 = 256.;

#[cfg(feature = "native")]
pub mod raw;

#[cfg(feature = "metadata")]
mod identity;
#[cfg(feature = "native")]
pub use identity::CaptureFile;
#[cfg(feature = "metadata")]
pub use identity::FileKey;

#[cfg(feature = "metadata")]
mod capture_time;
#[cfg(feature = "metadata")]
pub use capture_time::CaptureTime;
mod info;
pub use info::CaptureInfo;

#[cfg(feature = "native")]
mod cache;
#[cfg(feature = "native")]
pub mod capture_proxies;
#[cfg(all(test, feature = "dng-sdk"))]
#[path = "../../../tests/support/dng_fixture.rs"]
mod dng_fixture;
#[cfg(feature = "native")]
pub mod embedded_preview;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[cfg(feature = "native")]
mod header;
#[cfg(feature = "native")]
mod key;
#[cfg(feature = "native")]
mod loader;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/panasonic_fixture.rs"]
mod panasonic_fixture;
#[cfg(feature = "native")]
mod pixels;
#[cfg(feature = "native")]
mod preview;
#[cfg(feature = "native")]
mod provider;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/raw_fixture.rs"]
mod raw_fixture;
#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/sony_fixture.rs"]
mod sony_fixture;
#[cfg(feature = "native")]
mod source_preview;

#[cfg(feature = "native")]
pub use cache::{Charges, PixelCache};
#[cfg(feature = "native")]
pub use capture_proxies::CaptureProxies;
#[cfg(feature = "native")]
pub use header::{InspectedHeader, InspectionRequest};
#[cfg(feature = "native")]
pub use key::CaptureKey;
#[cfg(feature = "native")]
pub use loader::{CaptureLoader, Priority};
#[cfg(feature = "native")]
pub use pixels::{CameraIdentity, CaptureProxy, LoadedCapture, ProxyStorageIdentity};
#[cfg(feature = "native")]
use preview::PreviewLoader;
#[cfg(feature = "native")]
pub use source_preview::{SourcePreview, SourceWhiteBalance};

#[cfg(all(test, feature = "native"))]
#[path = "../../../tests/support/preview_fixture.rs"]
mod preview_fixture;

#[cfg(feature = "native")]
use futures_util::future::BoxFuture;
#[cfg(feature = "native")]
pub type PreviewResult = Result<Option<std::sync::Arc<embedded_preview::Preview>>, String>;

/// Keep an already acquired capture available to the caller without requiring
/// another decode when optional retention is disabled. A cache hit needs no lease.
#[cfg(feature = "native")]
pub struct ProxyLoad {
    pub lookup: capture_proxies::Lookup,
    pub pixels: std::sync::Arc<CaptureProxy>,
    pub capture: Option<std::sync::Arc<LoadedCapture>>,
}

/// Acquire RAW headers, sensor samples and embedded camera previews. Dropping a future
/// retires that request; a native call in progress keeps its inputs until it finishes.
/// [CaptureProxies] acquires sampled camera RGB separately from these capture leases.
#[cfg(feature = "native")]
pub trait CaptureProvider: Send + Sync {
    fn inspect(
        &self,
        request: InspectionRequest,
    ) -> BoxFuture<'_, Result<InspectedHeader, crate::Error>> {
        Box::pin(header::read(request))
    }

    fn load_capture(&self, key: CaptureKey, priority: Priority) -> CaptureFuture<'_>;

    fn load_preview(&self, key: CaptureKey) -> PreviewFuture<'_> {
        Box::pin(async move { provider::preview(&PreviewLoader::default(), key).await })
    }
}

#[cfg(feature = "native")]
pub type CaptureFuture<'a> =
    BoxFuture<'a, Result<std::sync::Arc<crate::LoadedCapture>, crate::Error>>;
#[cfg(feature = "native")]
pub type PreviewFuture<'a> = BoxFuture<'a, PreviewResult>;

#[cfg(feature = "native")]
async fn run_blocking<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> std::thread::Result<T> {
    blocking::unblock(move || std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))).await
}
