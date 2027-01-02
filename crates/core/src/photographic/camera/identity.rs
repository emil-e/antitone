//! Captured sample provenance; neither visit epochs nor publication tickets are content.

#[cfg(test)]
use super::ProcessingSource;
use crate::{capture::ProxyStorageIdentity, scan::CameraIdentity};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) enum Identity {
    Camera(Arc<CameraIdentity>),
    Source(crate::source_recipe::SourceKey),
    #[cfg(test)]
    Resident(std::sync::Weak<ProcessingSource>),
    Proxy(ProxyStorageIdentity),
    Unbound(Arc<()>),
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Camera(a), Self::Camera(b)) => a == b,
            (Self::Source(a), Self::Source(b)) => a == b,
            #[cfg(test)]
            (Self::Resident(a), Self::Resident(b)) => a.ptr_eq(b),
            (Self::Proxy(a), Self::Proxy(b)) => a == b,
            (Self::Unbound(a), Self::Unbound(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Identity {
    pub fn camera(identity: CameraIdentity) -> Self {
        Self::Camera(Arc::new(identity))
    }

    pub fn original(pixels: &impl crate::source_recipe::SourcePixels) -> Self {
        match pixels.source_inputs() {
            crate::source_recipe::Inputs::Capture(capture) => Self::camera(capture.identity()),
            crate::source_recipe::Inputs::Rgb(_) => Self::Source(pixels.source_key()),
        }
    }

    pub fn unbound() -> Self {
        Self::Unbound(Arc::new(()))
    }

    pub fn captured(&self) -> bool {
        !matches!(self, Self::Unbound(_))
    }

    pub fn matches_info(&self, info: &crate::capture::CaptureInfo) -> bool {
        match self {
            Self::Camera(camera) => camera.matches_info(info),
            _ => true,
        }
    }

    pub fn file(&self) -> Option<&crate::capture::FileKey> {
        match self {
            Self::Camera(camera) => Some(camera.file()),
            Self::Proxy(storage) => storage.file(),
            _ => None,
        }
    }

    pub fn proxy(proxy: &crate::scan::CaptureProxy) -> Self {
        proxy
            .identity()
            .cloned()
            .map(Self::camera)
            .unwrap_or_else(|| Self::Proxy(proxy.storage_identity()))
    }
}
