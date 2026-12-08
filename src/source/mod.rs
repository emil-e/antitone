//! Immutable source acquisition, native execution and optional pixel retention.
pub(crate) mod camera_basis;
pub(crate) use camera_basis::validate_camera_matrix;

/// Continuous-source admission envelope, covering the full signed Sony shading table (< 2^8).
pub const MAX_SOURCE_GAIN: f64 = 256.;
pub const MAX_CAMERA_SOURCE_CODE: f32 = 65535. * MAX_SOURCE_GAIN as f32;

#[cfg(feature = "raw")]
pub(crate) mod identity;
#[cfg(feature = "raw")]
pub use identity::FileKey;

#[cfg(feature = "project")]
mod capture_time;
#[cfg(feature = "project")]
pub use capture_time::CaptureTime;

#[cfg(feature = "project")]
mod development;
#[cfg(feature = "project")]
pub(crate) use development::validate_white_balance;
#[cfg(feature = "project")]
pub use development::{
    Development, DevelopmentRequest, DevelopmentWhiteBalance, SourceLayout, UNITY_WB,
};
#[cfg(all(feature = "raw", feature = "project"))]
mod key;
#[cfg(all(feature = "raw", feature = "project"))]
pub use key::SourceKey;

#[cfg(all(feature = "raw", feature = "project"))]
mod cache;
#[cfg(all(feature = "raw", feature = "project"))]
pub use cache::{Charges, SourceCache};

#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
mod preview;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub(crate) use preview::PreviewLoader;

#[cfg(all(feature = "raw", feature = "project"))]
pub type PreviewResult = Result<Option<std::sync::Arc<crate::embedded_preview::Preview>>, String>;

#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
mod loader;
#[cfg(all(test, feature = "gpu", feature = "raw", feature = "project"))]
pub(crate) use loader::NativePhase;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub use loader::{Priority, SourceLoader};
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
mod header;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub use header::{InspectedHeader, SourceRequest};

#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
use futures_util::future::BoxFuture;

/// Acquires an owning source lease. Dropping the future retires that request;
/// a native call already in progress keeps its inputs until it finishes.
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub trait SourceProvider: Send + Sync {
    fn inspect(
        &self,
        request: SourceRequest,
    ) -> BoxFuture<'_, Result<InspectedHeader, crate::Error>> {
        Box::pin(header::read(request))
    }

    fn load_source(&self, key: SourceKey, priority: Priority) -> SourceFuture<'_>;

    fn known_viewing(&self, _key: &SourceKey) -> Option<crate::raw::SourcePreview> {
        None
    }

    #[cfg(test)]
    fn camera_capture_observer(&self) -> Option<std::sync::Arc<dyn Fn() + Send + Sync>> {
        None
    }

    fn available_proxy(
        &self,
        _key: &SourceKey,
    ) -> Option<std::sync::Arc<crate::scan::CameraPixels>> {
        None
    }

    fn load_proxy(
        &self,
        key: SourceKey,
        priority: Priority,
    ) -> BoxFuture<'_, Result<std::sync::Arc<crate::scan::CameraPixels>, crate::Error>> {
        Box::pin(provider::proxy(self, None, key, priority))
    }

    fn load_preview(&self, key: SourceKey) -> PreviewFuture<'_> {
        Box::pin(async move { provider::preview(&PreviewLoader::default(), key).await })
    }
}

#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub type SourceFuture<'a> =
    BoxFuture<'a, Result<std::sync::Arc<crate::scan::DevelopedSource>, crate::Error>>;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub type PreviewFuture<'a> = BoxFuture<'a, PreviewResult>;

#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
mod provider;
