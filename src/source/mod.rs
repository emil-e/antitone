//! Immutable source acquisition, native execution and optional pixel retention.
#[cfg(feature = "raw")]
mod identity;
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
pub use development::{Development, DevelopmentWhiteBalance, ResolvedSource, SourceLayout};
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
mod metadata;
#[cfg(all(test, feature = "gpu", feature = "raw", feature = "project"))]
pub(crate) use metadata::developed_record;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub use metadata::open_source;

/// Acquires an owning source lease. Dropping the future retires that request;
/// a native call already in progress keeps its inputs until it finishes.
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub trait SourceProvider: Send + Sync {
    fn load_source(&self, key: SourceKey, priority: Priority) -> SourceFuture<'_>;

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
    ) -> Acquisition<'_, std::sync::Arc<crate::scan::CameraPixels>> {
        Box::pin(provider::proxy(self, None, key, priority))
    }

    fn load_preview(&self, key: SourceKey) -> PreviewFuture<'_> {
        Box::pin(async move { provider::preview(&PreviewLoader::default(), key).await })
    }
}

#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub type Acquisition<'a, T> =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<T, crate::Error>> + Send + 'a>>;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub type SourceFuture<'a> = Acquisition<'a, std::sync::Arc<crate::scan::DevelopedSource>>;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub type PreviewFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = PreviewResult> + Send + 'a>>;

#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub(crate) mod input;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
mod provider;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub use input::CameraSamples;
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
pub use input::{Acquired, Input};
#[cfg(all(feature = "gpu", feature = "raw", feature = "project"))]
mod initialization;
#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    any(all(feature = "gpu", feature = "raw", feature = "project"), test)
))]
pub use initialization::Initialization;
