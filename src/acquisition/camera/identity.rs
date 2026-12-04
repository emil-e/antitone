//! Captured sample provenance; neither visit epochs nor publication tickets are content.

use crate::{acquisition::camera::ProcessingSource, scan::CameraIdentity};
use std::sync::{Arc, Weak};

#[derive(Clone)]
pub(crate) enum Identity {
    Camera(Arc<CameraIdentity>),
    Resident(Weak<ProcessingSource>),
    Proxy(Weak<Vec<[f32; 4]>>, Option<crate::source::FileKey>),
    Unbound(Arc<()>),
}

impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Camera(a), Self::Camera(b)) => a == b,
            (Self::Resident(a), Self::Resident(b)) => a.ptr_eq(b),
            (Self::Proxy(a, _), Self::Proxy(b, _)) => a.ptr_eq(b),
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

    pub fn matches_development(&self, development: &crate::project::SourceDevelopment) -> bool {
        match self {
            Self::Camera(camera) => camera.matches_development(development),
            _ => true,
        }
    }

    pub fn file(&self) -> Option<&std::path::Path> {
        match self {
            Self::Camera(camera) => Some(camera.file()),
            Self::Proxy(_, file) => file.as_ref().map(crate::source::FileKey::path),
            _ => None,
        }
    }

    pub fn proxy(proxy: &crate::scan::CameraPixels) -> Self {
        proxy
            .identity()
            .cloned()
            .map(Self::camera)
            .unwrap_or_else(|| {
                Self::Proxy(Arc::downgrade(&proxy.pixels), proxy.cached_file.clone())
            })
    }
}
