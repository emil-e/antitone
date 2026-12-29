use super::CapturedSource;
use crate::{FileKey, SourceInfo};
use glam::DMat3;

/// Registered RAWs are immutable. Retain the sampling frame and unity basis for
/// compatibility checks without retaining the sensor, profile or sampled pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraIdentity {
    file: FileKey,
    area: [u32; 4],
    matrix: DMat3,
}

impl std::hash::Hash for CameraIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.file.hash(state);
        self.area.hash(state);
    }
}

impl CameraIdentity {
    pub fn file(&self) -> &std::path::Path {
        self.file.path()
    }

    pub fn matches_info(&self, info: &SourceInfo) -> bool {
        self.area == info.area && self.matrix == info.transforms.unity
    }

    pub(super) fn heap_bytes(&self) -> u64 {
        self.file.retained_path_bytes() as u64
    }
}

impl CapturedSource {
    pub fn identity(&self) -> CameraIdentity {
        CameraIdentity {
            file: self.file().clone(),
            area: self.info().area,
            matrix: self.info().transforms.unity,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn fingerprint(identity: &CameraIdentity) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut state = DefaultHasher::new();
        identity.hash(&mut state);
        state.finish()
    }

    #[test]
    fn bayer_identity_is_shared_with_proxies_and_reloads() {
        let file = crate::raw_fixture::bayer_dng();
        let other = crate::raw_fixture::bayer_dng();
        check_reuse(file.path(), other.path());
    }

    #[cfg(feature = "dng-sdk")]
    #[test]
    fn linear_raw_identity_is_shared_with_proxies_and_reloads() {
        let fixture = crate::dng_fixture::Fixture::lossless_linear_rgb();
        let file = fixture.write();
        let other = fixture.write();
        check_reuse(file.path(), other.path());
    }

    fn check_reuse(file: &std::path::Path, other: &std::path::Path) {
        let scan = CapturedSource::open(file).unwrap();
        let identity = scan.identity();
        let native = Arc::downgrade(scan.capture());
        let proxy = crate::pixels::fixture_proxy(scan.clone()).unwrap();
        assert!(proxy.identity() == Some(&identity));
        let reloaded = CapturedSource::open(file).unwrap();
        let reloaded_identity = reloaded.identity();
        assert!(identity == reloaded_identity);
        assert_eq!(fingerprint(&identity), fingerprint(&reloaded_identity));
        let mut shifted = scan.info().clone();
        shifted.area[0] += 1;
        assert!(!identity.matches_info(&shifted));
        let other = CapturedSource::open(other).unwrap();
        assert!(
            identity != other.identity(),
            "same measurements is not the same capture"
        );
        drop(scan);
        assert!(
            native.upgrade().is_none(),
            "source identity and a proxy do not keep original storage alive"
        );
        assert!(proxy.identity() == Some(&identity));
    }
}
