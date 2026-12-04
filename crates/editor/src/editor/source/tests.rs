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
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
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

fn request(name: &str) -> (DocumentScope, Request) {
    let path = fixture(name);
    let mut document = Document::default();
    document.import(std::slice::from_ref(&path)).unwrap();
    let document: DocumentScope = document.into();
    let request = Request {
        source: document
            .source_input(document.project.sources[0].id)
            .unwrap(),
        sources: None,
        correction: Default::default(),
    };
    (document, request)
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
                        editor.document.visit.source.task = cx.spawn(move |cx| async move {
                            let _retire = retire;
                            let result = result.await.expect("source reply retained");
                            published.store(true, Ordering::SeqCst);
                            cx.update(|editor| editor.source_result(result));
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
                            editor.replace_photo_scope(editor.document.visit.current_source);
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
                        assert!(!editor.document.visit.source.pending());
                        if retirement == 0 {
                            assert_eq!(editor.status, "completed source request");
                        } else {
                            assert_ne!(editor.status, "completed source request");
                        }
                    });
                });
            }
        }
    }
}

#[test]
fn acquisition_preserves_source_identity_and_pixels_without_editor_or_gpu() {
    let (document, mut request) = request("patches.dng");
    let scheduler = source_loading::SourceLoader::new();
    request.sources = Some(scheduler.provider(Some(document.cache.clone())));
    let developed = request.load(&scheduler, &|| false).unwrap();
    let context = developed.context;
    assert_eq!(document.cache.charges().retained, 0);
    assert_eq!(developed.record.source, document.project.sources[0]);
    let scan = context.source.clone();
    assert!(
        Arc::ptr_eq(&scan, &context.source),
        "a job context must lease, not copy, the source"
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

#[test]
fn incompatible_requests_reject_without_rewriting_document_authority() {
    for conflicting_wb in [false, true] {
        let (document, mut request) = request("patches.dng");
        let accepted = document.project.clone();
        let id = accepted.sources[0].id;
        let correct = accepted.source(id).unwrap();
        let developed =
            DevelopedSource::open(request.source.path(), Some(correct.white_balance)).unwrap();
        let mut conflicting = document.state.clone();
        let record = conflicting.project.source_mut(id).unwrap();
        if conflicting_wb {
            record.white_balance = [2., 1., 1., 1.];
        } else {
            record.active_area[2] += 1;
        }
        request.source = DocumentScope::from(conflicting).source_input(id).unwrap();

        let loader = source_loading::SourceLoader::new();
        if !conflicting_wb {
            let result = request.load(&loader, &|| false);
            assert!(
                matches!(result, Err(Error::Raw(message)) if message.contains("source geometry differs"))
            );
            assert_eq!(document.project, accepted);
            loader.close();
            continue;
        }
        let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);
        request.sources = Some(provider);
        let waiter = std::thread::spawn(move || request.load(&loader, &|| false));
        let held = control.wait(Duration::from_secs(5));
        assert!(held.complete(Ok(developed)));
        let result = waiter.join().unwrap();
        assert!(
            matches!(result, Err(Error::Project(ref message)) if message.contains("differs from requested development")),
            "{:?}",
            result.err()
        );
        assert_eq!(document.project, accepted);
        assert_eq!(document.cache.charges().retained, 0);
    }
}

#[test]
fn dropping_the_operation_owner_retires_held_source_and_releases_document_retention() {
    for retire_document in [false, true] {
        let (document, mut request) = request("patches.dng");
        let cache = Arc::downgrade(&document.cache);
        let mut document = Some(document);
        let scheduler = source_loading::SourceLoader::new();
        let (provider, control) = ProviderFixture::holding(scheduler.provider(None), |_, _| true);
        request.sources = Some(document.as_ref().unwrap().cache.provider(provider));
        let cancel = crate::cancellation::Cancellation::default();
        let owner = cancel.cancel_on_drop();
        let (returned, returns) = mpsc::channel();
        let waiter = std::thread::spawn(move || {
            returned
                .send(request.load(&scheduler, &|| cancel.is_cancelled()))
                .unwrap();
        });
        let held = control.wait(Duration::from_secs(5));
        if retire_document {
            drop(document.take());
        }
        drop(owner);
        let result = returns
            .recv_timeout(Duration::from_secs(5))
            .expect("source waiter did not retire");
        assert!(matches!(result, Err(Error::UnusableSample(_))));
        assert_eq!(cache.upgrade().is_none(), retire_document);
        assert!(held.is_retired());
        waiter.join().unwrap();
    }
}

#[test]
fn cacheless_acquisition_still_obeys_operation_cancellation() {
    for cancelled in [false, true] {
        let (document, mut request) = request("patches.dng");
        let entered = Arc::new(AtomicBool::new(false));
        let observed = entered.clone();
        let scheduler = source_loading::SourceLoader::new();
        request.sources = Some(ProviderFixture::observing(
            scheduler.provider(None),
            move |_, _| observed.store(true, Ordering::Relaxed),
        ));
        let cache = Arc::downgrade(&document.cache);
        drop(document);
        assert!(cache.upgrade().is_none());
        assert_eq!(request.load(&scheduler, &|| cancelled).is_err(), cancelled);
        assert_eq!(entered.load(Ordering::Relaxed), !cancelled);
    }
}

#[test]
fn async_acquisition_retires_its_waiter_when_the_operation_owner_drops() {
    let (_document, request) = request("patches.dng");
    let loader = source_loading::SourceLoader::new();
    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);
    let mut services = crate::editor::tests::authored_fixture(&[])
        .source_services
        .take()
        .unwrap();
    services.sources = provider;
    let cancelled = crate::cancellation::Cancellation::default();
    let owner = cancelled.cancel_on_drop();
    let (returned, returns) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        let result = futures_lite::future::block_on(services.acquire(request, cancelled));
        returned.send(result).unwrap();
    });
    let held = control.wait(Duration::from_secs(5));
    drop(owner);
    assert!(
        returns
            .recv_timeout(Duration::from_secs(5))
            .expect("async waiter must wake before source delivery")
            .is_err()
    );
    assert!(held.is_retired());
    waiter.join().unwrap();
}
