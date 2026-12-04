use super::*;

/// Reuse key for camera pixels and their sampling basis. Registered RAWs are immutable,
/// so embedded decoder inputs follow the source locator. The key does not retain pixels.
#[derive(Clone)]
pub struct CameraIdentity {
    capture: crate::source::FileKey,
    white_balance: [f64; 4],
    lens_correction: bool,
    area: Rect,
    matrix: DMat3,
    scale: f64,
}

impl PartialEq for CameraIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.capture == other.capture
            && self.white_balance == other.white_balance
            && self.lens_correction == other.lens_correction
            && self.area == other.area
            && self.matrix == other.matrix
            && self.scale == other.scale
    }
}

impl std::hash::Hash for CameraIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.capture.hash(state);
        self.area.hash(state);
        self.lens_correction.hash(state);
        for value in self.white_balance {
            crate::float_hash::f64(value, state);
        }
        crate::float_hash::f64(self.scale, state);
    }
}

impl CameraIdentity {
    #[cfg(all(feature = "gpu", feature = "project", feature = "render"))]
    pub(crate) fn file(&self) -> &std::path::Path {
        self.capture.path()
    }

    #[cfg(all(feature = "gpu", feature = "project", feature = "render"))]
    pub(crate) fn matches_development(
        &self,
        development: &crate::project::SourceDevelopment,
    ) -> bool {
        self.white_balance == development.decode.white_balance
            && self.area == development.active_area.into()
            && self.matrix.to_cols_array_2d() == development.camera_to_ap1
    }

    pub(super) fn heap_bytes(&self) -> u64 {
        self.capture.path.capacity() as u64
    }
}

impl DevelopedSource {
    pub fn identity(&self) -> CameraIdentity {
        CameraIdentity {
            capture: self.file.clone(),
            white_balance: self.white_balance,
            lens_correction: self.metadata().lens_correction_enabled(),
            area: self.area,
            matrix: self.camera_to_ap1,
            scale: self.source_scale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fingerprint(identity: &CameraIdentity) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut state = DefaultHasher::new();
        identity.hash(&mut state);
        state.finish()
    }

    #[test]
    fn bayer_identity_is_shared_with_proxies_and_reloads() {
        let file = crate::raw::fixture::bayer_dng();
        let other = crate::raw::fixture::bayer_dng();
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
        let scan = DevelopedSource::open(file, Some([1.; 4])).unwrap();
        let identity = scan.identity();
        let native = Arc::downgrade(&scan.raw);
        let proxy = CameraPixels::from_source(&scan).unwrap();
        assert!(proxy.identity() == Some(&identity));
        let reloaded = DevelopedSource::open(file, Some([1.; 4])).unwrap();
        let reloaded_identity = reloaded.identity();
        assert!(identity == reloaded_identity);
        assert_eq!(fingerprint(&identity), fingerprint(&reloaded_identity));
        let rebalanced = DevelopedSource::open(file, Some([2., 1., 1., 1.])).unwrap();
        assert!(
            identity != rebalanced.identity(),
            "different development choices cannot reuse the same camera pixels"
        );
        let other = DevelopedSource::open(other, Some([1.; 4])).unwrap();
        assert!(
            identity != other.identity(),
            "same development is not the same capture"
        );
        drop(scan);
        assert!(
            native.upgrade().is_none(),
            "source identity and a proxy do not keep original storage alive"
        );
        assert!(proxy.identity() == Some(&identity));
    }
}
