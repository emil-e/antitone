//! Sampling policy and acquisition needs derived from complete photographic intent.

#[cfg(feature = "gpu")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Quality {
    Originals,
    CameraProxy,
}

#[cfg(feature = "gpu")]
impl Quality {
    pub fn includes_repairs(self) -> bool {
        self == Self::Originals
    }
}

/// Navigation coverage temporarily fills missing sharp detail.
#[cfg(all(feature = "gpu", feature = "render", feature = "raw"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PreviewQuality {
    Detail,
    Navigation,
}
