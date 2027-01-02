use super::*;
use crate::editor::{Document, document_scope::DocumentScope};
use std::path::Path;

mod development_reopen;
#[cfg(target_os = "macos")]
mod exposure;
mod panasonic;
#[cfg(target_os = "macos")]
mod raw_formats;

use super::provider_fixture::ProviderFixture;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

fn fixture(name: &str) -> PathBuf {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw")
        .join(name)
}

fn gpu() -> (wgpu::Device, crate::gpu::submission::Queue) {
    pollster::block_on(async {
        let instance = crate::gpu::instance();
        let adapter = instance.request_adapter(&Default::default()).await.unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    })
}

fn camera_cells(scan: &LoadedCapture) -> Vec<[f32; 4]> {
    let area = scan.area();
    crate::photographic::camera::read(
        crate::editor::tests::fixture_evaluation(),
        &crate::editor::tests::fixture_gpu().1,
        crate::photographic::camera::camera_source(scan).unwrap(),
        area,
        [area.width, area.height],
        || false,
    )
    .unwrap()
}

fn fixture_document(name: &str) -> (DocumentScope, crate::project::PhotoId) {
    let path = fixture(name);
    let mut document = Document::default();
    document.import(std::slice::from_ref(&path)).unwrap();
    let document: DocumentScope = document.into();
    let id = document.accepted().project.photos[0].id;
    (document, id)
}

#[test]
fn source_scope_cancellation_retires_the_continuation_before_publication() {
    for polled in [false, true] {
        for reply_ready in [false, true] {
            for retirement in 0..4 {
                let editor = crate::editor::tests::fixture();
                let published = Arc::new(AtomicBool::new(false));
                let cancelled = crate::cancellation::Cancellation::default();
                let (reply, result) = futures_channel::oneshot::channel();
                crate::application::test_support::with_application(editor, |app| {
                    app.enter(|editor, cx| {
                        let published = published.clone();
                        let retire = cancelled.cancel_on_drop();
                        editor.document.view().acquisition_mut().task =
                            cx.spawn(move |cx| async move {
                                let _retire = retire;
                                let result = result.await.expect("source reply retained");
                                published.store(true, Ordering::SeqCst);
                                cx.update(|editor| editor.source_result(result));
                                None
                            });
                    });
                    if polled {
                        app.pump();
                    }
                    let mut reply = Some(reply);
                    if reply_ready {
                        assert!(
                            reply
                                .take()
                                .unwrap()
                                .send(Err("completed source request".into()))
                                .is_ok()
                        );
                    }
                    app.update(|editor| match retirement {
                        0 => {}
                        1 => {
                            editor.replace_photo_scope(editor.document.view().id());
                        }
                        2 => {
                            editor.reinterpret_photo();
                        }
                        3 => editor.new_project(),
                        _ => unreachable!(),
                    });
                    if let Some(reply) = reply {
                        let _ = reply.send(Err("completed source request".into()));
                    }
                    app.pump();
                    assert_eq!(
                        published.load(Ordering::SeqCst),
                        retirement == 0,
                        "polled={polled}, reply_ready={reply_ready}, retirement={retirement}"
                    );
                    assert!(cancelled.is_cancelled());
                    app.read(|editor| {
                        assert!(!editor.document.view().loading());
                        if retirement == 0 {
                            assert_eq!(editor.status.get(), "completed source request");
                        } else {
                            assert_ne!(editor.status.get(), "completed source request");
                        }
                    });
                });
            }
        }
    }
}

#[test]
fn acquisition_preserves_source_identity_and_authored_samples_outside_the_editor() {
    let (document, id) = fixture_document("patches.dng");
    let scheduler = capture_loading::CaptureLoader::new();
    let load = acquire(
        &document.accepted(),
        id,
        scheduler.provider(Some(document.cache.clone())),
    )
    .unwrap();
    let photo = pollster::block_on(load).unwrap();
    assert_eq!(document.cache.charges().retained, 0);
    assert_eq!(photo.key(), &document.accepted().source_key(id).unwrap());
    assert_eq!(
        photo.key().file(),
        &capture_loading::FileKey::new(&document.accepted().capture_path(id).unwrap())
    );
    let scan = photo.inputs().first().clone();
    let shared = pollster::block_on(capture_loading::CaptureProvider::load_capture(
        &scheduler,
        photo.key().inputs().first().clone(),
        capture_loading::Priority::Foreground,
    ))
    .unwrap();
    assert!(
        Arc::ptr_eq(&scan, &shared),
        "acquisition leases the loader's physical capture"
    );
    let cache = Arc::downgrade(&document.cache);
    drop(document);
    assert!(cache.upgrade().is_none());
    let measured = crate::sampling::camera::reference(
        &scan,
        None,
        crate::raw::Rect {
            x: 24,
            y: 24,
            width: 16,
            height: 16,
        },
        crate::editor::tests::fixture_evaluation(),
        &crate::editor::tests::fixture_gpu().1,
    )
    .unwrap();
    // Authored 12-bit patch: black 64, white 4095, film-base code 3064.
    assert!(
        (measured - glam::DVec3::splat(3000. / 4031.))
            .abs()
            .max_element()
            <= 2. / 65535.
    );
    scheduler.close();
}

#[cfg(unix)]
#[test]
fn acquisition_follows_registered_pixels_until_the_project_is_reopened() {
    use crate::project::{Photo, Save, Source};
    use std::os::unix::fs::symlink;

    let [red, green, blue, replacement] =
        [1000, 2000, 3000, 4000].map(|code| crate::raw_fixture::bayer_dng_with_rgb([code; 3]));
    let directory = tempfile::tempdir().unwrap();
    let alias = directory.path().join("chosen.dng");
    symlink(green.path(), &alias).unwrap();

    let mut document = Document::default();
    let single = document
        .register(Photo::from_capture(alias.clone()))
        .unwrap();
    let mut rgb = Photo::from_capture(red.path().into());
    rgb.source = Source::Rgb {
        inputs: Box::new(
            [red.path(), &alias, blue.path()].map(|path| Source::capture(path.into())),
        ),
    };
    let composite = document.register(rgb).unwrap();
    std::fs::remove_file(&alias).unwrap();
    symlink(replacement.path(), &alias).unwrap();

    let project = directory.path().join("roll.antitone");
    let saved = document.save(&project, Save::New).unwrap();
    let read = |document: &Document, id| {
        let photos = Photos {
            captures: capture_loading::CaptureLoader::new().provider(None),
        };
        let request = document.originals(id).unwrap();
        let pixels = pollster::block_on(photos.acquire(&request, None)).unwrap();
        pixels
            .inputs()
            .leaves()
            .map(|capture| {
                let crate::raw::capture::Samples::Mosaic { sites, .. } = capture.raw().samples()
                else {
                    panic!("expected mosaic");
                };
                sites[0]
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(read(&saved, single), [2000]);
    assert_eq!(read(&saved, composite), [1000, 2000, 3000]);

    let reopened = Document::open(&project).unwrap();
    assert_eq!(reopened.capture_path(single).unwrap(), alias);
    assert_eq!(read(&reopened, single), [4000]);
    assert_eq!(read(&reopened, composite), [1000, 4000, 3000]);
}

#[test]
fn incompatible_requests_reject_without_rewriting_document_authority() {
    let (document, id) = fixture_document("patches.dng");
    let accepted = document.accepted().project.clone();
    let other = LoadedCapture::open(&fixture("roll-0.dng")).unwrap();

    let loader = capture_loading::CaptureLoader::new();

    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);
    let load = acquire(&document.accepted(), id, provider).unwrap();
    let waiter = std::thread::spawn(move || pollster::block_on(load));
    let held = control.wait(Duration::from_secs(5));
    assert!(held.complete(Ok(other)));
    let result = waiter.join().unwrap();
    assert!(
        matches!(result, Err(Error::Project(ref message)) if message.contains("differs")),
        "{:?}",
        result.err()
    );
    assert_eq!(document.accepted().project, accepted);
    assert_eq!(document.cache.charges().retained, 0);
}

#[test]
fn dropping_the_operation_owner_retires_held_source_and_releases_document_retention() {
    for retire_document in [false, true] {
        let (document, id) = fixture_document("patches.dng");
        let cache = Arc::downgrade(&document.cache);
        let scheduler = capture_loading::CaptureLoader::new();
        let (provider, control) = ProviderFixture::holding(scheduler.provider(None), |_, _| true);
        let mut load =
            Box::pin(acquire(&document.accepted(), id, document.cache.provider(provider)).unwrap());
        assert!(pollster::block_on(futures_lite::future::poll_once(&mut load)).is_none());
        let mut document = Some(document);
        let held = control.wait(Duration::from_secs(5));
        if retire_document {
            drop(document.take());
        }
        drop(load);
        assert_eq!(cache.upgrade().is_none(), retire_document);
        assert!(held.is_retired());
    }
}

#[test]
fn original_requests_reuse_the_same_capture_without_a_viewer() {
    let mut document = Document::default();
    document.import(&[fixture("patches.dng")]).unwrap();
    let id = document.project.photos[0].id;
    let cache = Arc::new(capture_loading::PixelCache::new(0));
    let loader = capture_loading::CaptureLoader::new();
    let photos = Photos {
        captures: loader.provider(Some(cache.clone())),
    };
    let request = document.originals(id).unwrap();
    let acquire = || photos.acquire(&request, None);
    let (a, b) = pollster::block_on(futures_lite::future::zip(acquire(), acquire()));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(Arc::ptr_eq(a.inputs().first(), b.inputs().first()));
    let weak = Arc::downgrade(a.inputs().first());
    let deferred = document.originals(id).unwrap().deferred(&cache);
    drop((a, b, cache));
    let pixels = pollster::block_on(photos.acquire(&deferred, None)).unwrap();
    drop(deferred);
    assert!(Arc::ptr_eq(
        pixels.inputs().first(),
        &weak.upgrade().unwrap()
    ));
    drop(pixels);
    assert!(weak.upgrade().is_none(), "registrations do not own pixels");
}

#[test]
fn cacheless_acquisition_is_lazy_and_drops_its_waiter_with_the_future() {
    for poll in [false, true] {
        let (document, id) = fixture_document("patches.dng");
        let scheduler = capture_loading::CaptureLoader::new();
        let (provider, control) = ProviderFixture::holding(scheduler.provider(None), |_, _| true);
        let mut load = Box::pin(acquire(&document.accepted(), id, provider.clone()).unwrap());
        let cache = Arc::downgrade(&document.cache);
        drop(document);
        assert!(cache.upgrade().is_none());
        if poll {
            assert!(pollster::block_on(futures_lite::future::poll_once(&mut load)).is_none());
        }
        drop(load);
        if poll {
            assert!(control.wait(Duration::from_secs(5)).is_retired());
        } else {
            assert!(control.take().is_none());
        }
    }
}
