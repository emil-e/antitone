//! Physical RAW acquisition, immutable camera samples and optional retention.
pub mod camera_basis;
mod error;
mod sample_grid;
pub use camera_basis::validate_camera_matrix;
pub use error::Error;
pub use sample_grid::SampleGrid;

/// Continuous-source admission envelope, covering the full signed Sony shading table (< 2^8).
pub const MAX_SOURCE_GAIN: f64 = 256.;
pub const MAX_CAMERA_SOURCE_CODE: f32 = 65535. * MAX_SOURCE_GAIN as f32;

#[cfg(feature = "native")]
pub mod raw;

#[cfg(feature = "metadata")]
mod identity;
#[cfg(feature = "metadata")]
pub use identity::FileKey;
#[cfg(feature = "native")]
pub use identity::SourceFile;

#[cfg(feature = "metadata")]
mod capture_time;
#[cfg(feature = "metadata")]
pub use capture_time::CaptureTime;
#[cfg(feature = "metadata")]
mod development;
#[cfg(feature = "metadata")]
pub use development::{
    Development, DevelopmentRequest, DevelopmentWhiteBalance, SourceLayout, UNITY_WB,
    validate_white_balance,
};

#[cfg(feature = "native")]
mod cache;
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
mod transmission;

#[cfg(feature = "native")]
pub use cache::{Charges, SourceCache};
#[cfg(feature = "native")]
pub use header::{InspectedHeader, InspectionRequest};
#[cfg(feature = "native")]
pub use key::SourceKey;
#[cfg(feature = "native")]
pub use loader::{Priority, SourceLoader};
#[cfg(feature = "native")]
pub use pixels::{CameraGrid, CameraIdentity, CameraPixels, DevelopedSource, ProxyStorageIdentity};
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

/// Keep an already acquired development available to the caller without requiring
/// another decode when optional retention is disabled. A cache hit needs no lease.
#[cfg(feature = "native")]
pub struct ProxyLoad {
    pub pixels: std::sync::Arc<CameraPixels>,
    pub developed: Option<std::sync::Arc<DevelopedSource>>,
}

/// Acquires an owning source lease. Dropping the future retires that request;
/// a native call already in progress keeps its inputs until it finishes.
#[cfg(feature = "native")]
pub trait SourceProvider: Send + Sync {
    fn inspect(
        &self,
        request: InspectionRequest,
    ) -> BoxFuture<'_, Result<InspectedHeader, crate::Error>> {
        Box::pin(header::read(request))
    }

    fn load_source(&self, key: SourceKey, priority: Priority) -> SourceFuture<'_>;

    fn known_viewing(&self, _key: &SourceKey) -> Option<SourcePreview> {
        None
    }

    fn available_proxy(&self, _key: &SourceKey) -> Option<std::sync::Arc<crate::CameraPixels>> {
        None
    }

    fn load_proxy(
        &self,
        key: SourceKey,
        priority: Priority,
    ) -> BoxFuture<'_, Result<ProxyLoad, crate::Error>> {
        Box::pin(provider::proxy(self, None, key, priority))
    }

    fn load_preview(&self, key: SourceKey) -> PreviewFuture<'_> {
        Box::pin(async move { provider::preview(&PreviewLoader::default(), key).await })
    }
}

#[cfg(feature = "native")]
pub type SourceFuture<'a> =
    BoxFuture<'a, Result<std::sync::Arc<crate::DevelopedSource>, crate::Error>>;
#[cfg(feature = "native")]
pub type PreviewFuture<'a> = BoxFuture<'a, PreviewResult>;

#[cfg(feature = "native")]
async fn run_blocking<T: Send + 'static>(
    job: impl FnOnce() -> T + Send + 'static,
) -> std::thread::Result<T> {
    blocking::unblock(move || std::panic::catch_unwind(std::panic::AssertUnwindSafe(job))).await
}
