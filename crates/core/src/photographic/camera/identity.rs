//! Captured sample provenance; neither visit epochs nor publication tickets are content.

#[cfg(test)]
use super::ProcessingSource;
use crate::{scan::CameraIdentity, source::ProxyStorageIdentity};
use std::sync::Arc;

#[derive(Clone)]
pub(crate) enum Identity {
    Camera(Arc<CameraIdentity>),
    #[cfg(test)]
    Resident(std::sync::Weak<ProcessingSource>),
    Proxy(ProxyStorageIdentity),
    Unbound(Arc<()>),
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Camera(a), Self::Camera(b)) => a == b,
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

    pub fn unbound() -> Self {
        Self::Unbound(Arc::new(()))
    }

    pub fn captured(&self) -> bool {
        !matches!(self, Self::Unbound(_))
    }

    pub fn matches_development(&self, development: &crate::source::Development) -> bool {
        match self {
            Self::Camera(camera) => camera.matches_development(development),
            _ => true,
        }
    }

    pub fn file(&self) -> Option<&std::path::Path> {
        match self {
            Self::Camera(camera) => Some(camera.file()),
            Self::Proxy(storage) => storage.file(),
            _ => None,
        }
    }

    pub fn proxy(proxy: &crate::scan::CameraPixels) -> Self {
        proxy
            .identity()
            .cloned()
            .map(Self::camera)
            .unwrap_or_else(|| Self::Proxy(proxy.storage_identity()))
    }
}
