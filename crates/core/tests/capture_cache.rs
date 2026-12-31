#![cfg(all(feature = "raw", feature = "project"))]
use antitone::{
    capture::{CaptureInfo, CaptureKey, Charges, PixelCache},
    project::{Photo, PhotoId},
    raw::capture,
    scan::{CaptureProxy, LoadedCapture},
};
use std::sync::Arc;

#[path = "../../../tests/support/raw_fixture.rs"]
mod fixture;
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[path = "../../../tests/support/sony_ycc_fixture.rs"]
mod sony_ycc;

fn proxy(source: &LoadedCapture) -> Arc<CaptureProxy> {
    let [width, height] = CaptureProxy::dimensions_for(source.area()).unwrap();
    let samples = vec![[-0.25, 0.5, 1.5, 0.]; (width * height) as usize];
    Arc::new(CaptureProxy::from_samples(source, samples).unwrap())
}

struct Input {
    file: crate::fixture::FixturePath,
    record: Photo,
    key: CaptureKey,
}

impl Input {
    fn new() -> Self {
        Self::from_file(fixture::bayer_dng())
    }

    fn from_file(file: fixture::FixturePath) -> Self {
        let header = capture::inspect(file.path()).unwrap();
        let info = CaptureInfo::from(&header);
        let record = Photo {
            starting_ev: None,
            id: PhotoId(1),
            path: file.path().into(),
            adjustment_layers: Some(antitone::project::AdjustmentLayers::with_default_global()),
            repairs: Default::default(),
            crop: None,
            orientation: Some(Default::default()),
        };
        let key = CaptureKey::capture(file.path(), &info).unwrap();
        Self { file, record, key }
    }

    fn source(&self) -> Arc<LoadedCapture> {
        LoadedCapture::open(self.file.path()).unwrap()
    }
}

#[test]
fn allocation_snapshot_is_stable_across_consumers_and_charged_once() {
    let input = Input::new();
    let source = input.source();
    let bytes = source.retained_bytes();
    let capture::Samples::Mosaic { sites, .. } = source.raw().samples() else {
        panic!("expected mosaic");
    };
    assert_eq!(sites.len(), (fixture::SIDE * fixture::SIDE) as usize);
    assert!(bytes >= size_of_val(&**sites) as u64);
    let store = PixelCache::new(bytes);
    let accepted = store
        .publish_capture(input.key.clone(), source.clone())
        .unwrap();
    assert!(Arc::ptr_eq(&accepted, &source));
    store
        .publish_capture(input.key.clone(), source.clone())
        .unwrap();
    assert_eq!(
        store.charges(),
        Charges {
            retained: bytes,
            leased_only: 0
        }
    );
    store.set_budget(bytes - 1);
    assert_eq!(
        store.charges(),
        Charges {
            retained: 0,
            leased_only: bytes
        }
    );
    assert!(Arc::ptr_eq(&store.get(&input.key).unwrap(), &source));
    store.set_budget(0);
    assert_eq!(source.retained_bytes(), bytes);
    assert!(store.get(&input.key).is_some());
}

#[test]
fn native_and_proxy_ownership_compete_in_one_byte_lru() {
    let input = Input::new();
    let scan = input.source();
    let source = scan.clone();
    let proxy = proxy(&scan);
    let n = source.retained_bytes();
    let p = proxy.retained_bytes();
    let store = Arc::new(PixelCache::new(n + p - 1));
    store
        .publish_capture(input.key.clone(), source.clone())
        .unwrap();
    store
        .publish_proxy(input.key.clone(), proxy.clone())
        .unwrap();
    assert_eq!(
        store.charges(),
        Charges {
            retained: p,
            leased_only: n
        }
    );
    assert!(Arc::ptr_eq(&store.get(&input.key).unwrap(), &source));
    assert_eq!(
        store.charges(),
        Charges {
            retained: n,
            leased_only: p
        }
    );
    assert!(Arc::ptr_eq(&store.get_proxy(&input.key).unwrap(), &proxy));
    assert_eq!(
        store.charges(),
        Charges {
            retained: p,
            leased_only: n
        }
    );
    store.set_budget(0);
    assert_eq!(
        store.charges(),
        Charges {
            retained: 0,
            leased_only: n + p
        }
    );
    assert!(store.get(&input.key).is_some());
    assert!(store.get_proxy(&input.key).is_some());
    assert_eq!(store.charges().retained, 0);
    let access = Arc::downgrade(&store);
    let owner = Arc::downgrade(&store);
    let native = Arc::downgrade(&source);
    let pixels = Arc::downgrade(&proxy);
    drop(store);
    assert!(owner.upgrade().is_none());
    assert!(
        access
            .upgrade()
            .and_then(|cache| cache.get_proxy(&input.key))
            .is_none()
    );
    assert!(
        access
            .upgrade()
            .and_then(|cache| cache.get(&input.key))
            .is_none()
    );
    drop((proxy, source, scan));
    assert!(native.upgrade().is_none());
    assert!(pixels.upgrade().is_none());
}

#[test]
fn an_oversized_capture_does_not_displace_a_proxy_or_keep_it_alive() {
    // Interleaved 16-bit RGB plus decoder facts occupies more than its binary16 proxy.
    let input = Input::from_file(sony_ycc::source());
    let source = input.source();
    let proxy = proxy(&source);
    let proxy_bytes = proxy.retained_bytes();
    let native_charge = source.retained_bytes();
    assert!(native_charge > proxy_bytes);
    let store = PixelCache::new(proxy_bytes);
    store.publish_proxy(input.key.clone(), proxy).unwrap();
    store
        .publish_capture(input.key.clone(), source.clone())
        .unwrap();
    assert_eq!(
        store.charges(),
        Charges {
            retained: proxy_bytes,
            leased_only: native_charge,
        }
    );

    let lease = store.get_proxy(&input.key).unwrap();
    store.set_budget(0);
    assert_eq!(
        store.charges(),
        Charges {
            retained: 0,
            leased_only: native_charge + proxy_bytes,
        }
    );
    assert!(Arc::ptr_eq(&store.get_proxy(&input.key).unwrap(), &lease));
    drop(lease);
    assert!(store.get_proxy(&input.key).is_none());
    assert!(Arc::ptr_eq(&store.get(&input.key).unwrap(), &source));
    drop(source);
    assert_eq!(store.charges(), Charges::default());
}

#[test]
fn proxy_leases_survive_cache_destruction_without_retaining_the_cache() {
    let input = Input::new();
    let proxy = proxy(&input.source());
    let pixels = Arc::downgrade(&proxy);
    let store = Arc::new(PixelCache::new(proxy.retained_bytes()));
    let owner = Arc::downgrade(&store);
    store.publish_proxy(input.key.clone(), proxy).unwrap();
    let lease = store.get_proxy(&input.key).unwrap();

    drop(store);
    assert!(owner.upgrade().is_none());
    assert!(!lease.encoded().is_empty());
    drop(lease);
    assert!(pixels.upgrade().is_none());
}

#[test]
fn concurrent_mixed_publications_never_exceed_one_optional_limit() {
    use std::sync::Barrier;
    let input = Input::new();
    let scan = input.source();
    let source = scan.clone();
    let proxy = proxy(&scan);
    let budget = source.retained_bytes() + proxy.retained_bytes() - 1;
    let store = Arc::new(PixelCache::new(budget));
    let barrier = Arc::new(Barrier::new(5));
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let store = store.clone();
            let source = source.clone();
            let proxy = proxy.clone();
            let key = input.key.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..16 {
                    store.publish_capture(key.clone(), source.clone()).unwrap();
                    store.publish_proxy(key.clone(), proxy.clone()).unwrap();
                    assert!(store.charges().retained <= budget);
                }
            })
        })
        .collect();
    barrier.wait();
    for worker in workers {
        worker.join().unwrap();
    }
    assert!(store.charges().retained <= budget);
    let access = Arc::downgrade(&store);
    let owner = Arc::downgrade(&store);
    drop(store);
    assert!(owner.upgrade().is_none());
    assert!(
        access
            .upgrade()
            .map(|cache| cache.publish_proxy(input.key.clone(), proxy))
            .is_none()
    );
}

#[test]
fn proxy_basis_rejection_does_not_replace_a_working_entry() {
    let input = Input::new();
    let scan = input.source();
    let proxy = proxy(&scan);
    let store = PixelCache::new(proxy.retained_bytes());
    store
        .publish_proxy(input.key.clone(), proxy.clone())
        .unwrap();
    let mut expected = input.key.info().clone();
    expected.transforms.unity.x_axis.x += 0.01;
    let wrong = CaptureKey::capture(input.file.path(), &expected).unwrap();
    assert!(store.publish_proxy(wrong, proxy.clone()).is_err());
    assert!(Arc::ptr_eq(&store.get_proxy(&input.key).unwrap(), &proxy));
}

#[test]
fn exact_keys_follow_the_locator_and_frame_not_the_grade() {
    let mut input = Input::new();
    let before = input.key.clone();
    input.record.id = PhotoId(99);
    let layers = input.record.adjustment_layers.as_mut().unwrap();
    layers
        .edit(layers.records()[0].id, |layer| layer.grade.exposure = 2.0)
        .unwrap();
    assert_eq!(
        CaptureKey::capture(&input.record.path, input.key.info()).unwrap(),
        before
    );
    let directory = tempfile::tempdir().unwrap();
    assert_ne!(
        CaptureKey::new(&directory.path().join("missing.dng"), input.key.info()),
        before
    );
    #[cfg(unix)]
    {
        let alias = directory.path().join("alias.dng");
        std::os::unix::fs::symlink(input.file.path(), &alias).unwrap();
        assert_eq!(
            CaptureKey::capture(&alias, input.key.info()).unwrap(),
            before
        );
    }
}

#[test]
fn mismatched_camera_basis_frame_or_viewing_white_do_not_replace_working_entries() {
    let input = Input::new();
    let source = input.source();
    let bytes = source.retained_bytes();
    let store = PixelCache::new(bytes);
    store
        .publish_capture(input.key.clone(), source.clone())
        .unwrap();
    let mut shifted = input.key.info().clone();
    shifted.area[0] += 1;
    let mut resized = input.key.info().clone();
    resized.area[2] -= 1;
    let mut wrong_basis = input.key.info().clone();
    wrong_basis.transforms.unity.x_axis.x += 0.01;
    let mut wrong_view = input.key.info().clone();
    wrong_view.transforms.as_shot = None;
    for info in [shifted, resized, wrong_basis, wrong_view] {
        let key = CaptureKey::new(input.file.path(), &info);
        assert!(store.publish_capture(key, source.clone()).is_err());
    }
    assert_eq!(
        store.charges(),
        Charges {
            retained: bytes,
            leased_only: 0
        }
    );
    assert!(Arc::ptr_eq(&store.get(&input.key).unwrap(), &source));
}

#[test]
fn byte_lru_evicts_ownership_not_active_leases_and_zero_limits_keep_live_reuse() {
    let a = Input::new();
    let b = Input::new();
    let c = Input::new();
    let first = a.source();
    let second = b.source();
    let third = c.source();
    let bytes = first.retained_bytes();
    assert_eq!(bytes, second.retained_bytes());
    assert_eq!(bytes, third.retained_bytes());
    let store = PixelCache::new(2 * bytes);
    store.publish_capture(a.key.clone(), first.clone()).unwrap();
    store
        .publish_capture(b.key.clone(), second.clone())
        .unwrap();
    assert!(Arc::ptr_eq(&store.get(&a.key).unwrap(), &first));
    store.publish_capture(c.key.clone(), third.clone()).unwrap();
    assert_eq!(
        store.charges(),
        Charges {
            retained: 2 * bytes,
            leased_only: bytes
        }
    );
    let dead = Arc::downgrade(&second);
    drop(second);
    assert!(
        dead.upgrade().is_none(),
        "B was oldest and should have lost optional ownership"
    );
    assert!(store.get(&b.key).is_none());
    assert!(store.get(&a.key).is_some());
    store.set_budget(0);
    assert_eq!(
        store.charges(),
        Charges {
            retained: 0,
            leased_only: 2 * bytes
        }
    );
    let leased = store.get(&a.key).unwrap();
    assert!(Arc::ptr_eq(&leased, &first));
    drop(leased);
    drop(first);
    drop(third);
    assert_eq!(store.charges(), Charges::default());
    assert!(store.get(&a.key).is_none());
}

#[test]
fn oversized_weak_only_publication_does_not_evict_and_can_be_readmitted_later() {
    let a = Input::new();
    let b = Input::from_file(sony_ycc::source());
    let first = a.source();
    let second = b.source();
    let bytes = first.retained_bytes();
    let larger = second.retained_bytes();
    assert!(larger > bytes);
    let store = PixelCache::new(bytes);
    store.publish_capture(a.key.clone(), first.clone()).unwrap();
    store
        .publish_capture(b.key.clone(), second.clone())
        .unwrap();
    assert_eq!(
        store.charges(),
        Charges {
            retained: bytes,
            leased_only: larger
        }
    );
    drop(first);
    assert!(store.get(&a.key).is_some());
    store.set_budget(bytes + larger);
    store
        .publish_capture(b.key.clone(), second.clone())
        .unwrap();
    assert_eq!(
        store.charges(),
        Charges {
            retained: bytes + larger,
            leased_only: 0
        }
    );
    drop(second);
    assert!(store.get(&b.key).is_some());
}

#[test]
fn demanded_weak_hits_are_readmitted_only_when_the_explicit_limit_fits() {
    let input = Input::new();
    let source = input.source();
    let bytes = source.retained_bytes();
    let store = PixelCache::new(0);
    store
        .publish_capture(input.key.clone(), source.clone())
        .unwrap();
    assert_eq!(
        store.charges(),
        Charges {
            retained: 0,
            leased_only: bytes
        }
    );
    store.set_budget(bytes - 1);
    assert!(store.get(&input.key).is_some());
    assert_eq!(store.charges().retained, 0);
    store.set_budget(bytes);
    assert!(store.get(&input.key).is_some());
    assert_eq!(
        store.charges(),
        Charges {
            retained: bytes,
            leased_only: 0
        }
    );
    drop(source);
    assert!(store.get(&input.key).is_some());
}

#[test]
fn concurrent_duplicate_publications_preserve_one_charge_and_leases_outlive_the_cache() {
    use std::sync::Barrier;
    let input = Input::new();
    let source = input.source();
    let bytes = source.retained_bytes();
    let store = Arc::new(PixelCache::new(bytes));
    let barrier = Arc::new(Barrier::new(5));
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let store = store.clone();
            let source = source.clone();
            let key = input.key.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                for _ in 0..16 {
                    let other = store.publish_capture(key.clone(), source.clone()).unwrap();
                    assert!(Arc::ptr_eq(&other, &source));
                    assert!(Arc::ptr_eq(&store.get(&key).unwrap(), &source));
                }
            })
        })
        .collect();
    barrier.wait();
    for worker in workers {
        worker.join().unwrap();
    }
    assert_eq!(
        store.charges(),
        Charges {
            retained: bytes,
            leased_only: 0
        }
    );
    let access = Arc::downgrade(&store);
    let owner = Arc::downgrade(&store);
    let pixels = Arc::downgrade(&source);
    drop(store);
    assert!(owner.upgrade().is_none());
    assert!(
        access
            .upgrade()
            .and_then(|cache| cache.get(&input.key))
            .is_none()
    );
    assert!(pixels.upgrade().is_some());
    drop(source);
    assert!(pixels.upgrade().is_none());
}

#[test]
fn duplicate_completions_share_one_charge_and_reject_alias() {
    let input = Input::new();
    let other = Input::new();
    let first = input.source();
    let duplicate = input.source();
    let bytes = first.retained_bytes();
    let store = PixelCache::new(2 * bytes);
    store
        .publish_capture(input.key.clone(), first.clone())
        .unwrap();
    let old = Arc::downgrade(&duplicate);
    let retained = store.publish_capture(input.key.clone(), duplicate).unwrap();
    assert!(old.upgrade().is_none());
    assert!(Arc::ptr_eq(&retained, &first));
    assert_eq!(
        store.charges(),
        Charges {
            retained: bytes,
            leased_only: 0
        }
    );
    assert!(
        store
            .publish_capture(other.key.clone(), first.clone())
            .is_err()
    );
    assert_eq!(
        store.charges(),
        Charges {
            retained: bytes,
            leased_only: 0
        }
    );
}

#[test]
fn cache_reuses_the_same_immutable_source_and_preserves_its_active_lease() {
    let input = Input::new();
    let source = input.source();
    let bytes = source.retained_bytes();
    let store = PixelCache::new(bytes);
    store
        .publish_capture(input.key.clone(), source.clone())
        .unwrap();
    let reopened = CaptureKey::new(input.file.path(), input.key.info());
    assert!(Arc::ptr_eq(&store.get(&reopened).unwrap(), &source));
    assert!(Arc::ptr_eq(
        &store
            .publish_capture(input.key.clone(), source.clone())
            .unwrap(),
        &source
    ));
    store.set_budget(0);
    assert_eq!(
        store.charges(),
        Charges {
            retained: 0,
            leased_only: bytes
        }
    );
    drop(source);
    assert_eq!(store.charges(), Charges::default());
}

#[cfg(unix)]
#[test]
fn alias_identity_is_captured_when_opened_not_reinterpreted_by_the_store() {
    let a = Input::new();
    let b = Input::new();
    let directory = tempfile::tempdir().unwrap();
    let alias = directory.path().join("alias.dng");
    std::os::unix::fs::symlink(a.file.path(), &alias).unwrap();
    let captured = CaptureKey::capture(&alias, a.key.info()).unwrap();
    let source = a.source();
    let bytes = source.retained_bytes();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(b.file.path(), &alias).unwrap();
    let reopened = CaptureKey::capture(&alias, b.key.info()).unwrap();
    assert_ne!(captured, reopened);
    let store = PixelCache::new(bytes);
    store
        .publish_capture(captured.clone(), source.clone())
        .unwrap();
    assert!(Arc::ptr_eq(&store.get(&captured).unwrap(), &source));
    assert!(store.get(&reopened).is_none());
}

#[test]
fn dropping_one_document_cache_ignores_late_publication_without_revoking_other_leases() {
    let input = Input::new();
    let source = input.source();
    let bytes = source.retained_bytes();
    let other = PixelCache::new(bytes);
    let retiring = Arc::new(PixelCache::new(bytes));
    let closed = Arc::downgrade(&retiring);
    other
        .publish_capture(input.key.clone(), source.clone())
        .unwrap();
    retiring
        .publish_capture(input.key.clone(), source.clone())
        .unwrap();
    let owner = Arc::downgrade(&retiring);
    drop(retiring);
    assert!(owner.upgrade().is_none());
    assert!(
        closed
            .upgrade()
            .and_then(|cache| cache.get(&input.key))
            .is_none()
    );
    assert!(
        closed
            .upgrade()
            .map(|cache| cache.publish_capture(input.key.clone(), source.clone()))
            .is_none()
    );
    assert!(Arc::ptr_eq(&other.get(&input.key).unwrap(), &source));
    other.evict(&input.key);
    assert_eq!(
        other.charges(),
        Charges {
            retained: 0,
            leased_only: bytes
        }
    );
    assert!(other.get(&input.key).is_some());
    let capture::Samples::Mosaic { sites, .. } = source.raw().samples() else {
        panic!("expected mosaic")
    };
    assert_eq!(sites[8 * fixture::SIDE as usize + 8], 8000);
}
