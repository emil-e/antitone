//! A pair of viewers sharing camera inputs without a filmstrip or a workspace.
use super::Browser;
use crate::{
    acquisition::Acquisition,
    application::test_support::{TestApplication, with_application},
    canvas::Canvas,
    capture::capture_proxies::disk::DiskCache,
    capture::{CaptureLoader, PixelCache, Priority},
    editor::{
        Document,
        canvas::preview::Display,
        editing::session::Editing,
        kittest_tests::offscreen_renderer,
        source::provider_fixture::ProviderFixture,
        tests::{camera_proxy, fixture_gpu},
    },
    photographic::stages::look::Looks,
    project_fixtures::ProjectFixture,
    rendering::{
        OutputTarget,
        preview::{PhotographRequest, PreviewRenderer},
    },
    scan::LoadedCapture,
};
use egui_kittest::TestRenderer;
use std::{cell::RefCell, path::PathBuf, sync::Arc, time::Duration};

const WAIT: Duration = Duration::from_secs(30);

fn paint_selection(app: &mut TestApplication<'_, ()>, viewer: &Browser) {
    let (device, queue) = fixture_gpu();
    let renderer = RefCell::new(offscreen_renderer(device, queue));
    let context = egui::Context::default();
    let executor = app.access().executor();
    let request = PhotographRequest::Recipe(Arc::new(viewer.photograph().unwrap()));
    let native = viewer.loaded();
    app.run_until(WAIT, |_| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(320., 240.),
            )),
            ..Default::default()
        };
        let mut painted = None;
        let mut output = context.run_ui(input, |ui| {
            let (_, response) =
                ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
            let mut canvas = Canvas::new(ui, &response, None, OutputTarget::Srgb);
            let layout =
                viewer.navigate(&mut canvas, viewer.handle().drawable_composition().unwrap());
            let image = viewer.handle().paint(&mut canvas, layout.view(), &executor);
            let requested = image.requested.unwrap();
            assert_eq!(requested.is_proxy(), native.is_none());
            assert!(requested.capture() == &request);
            painted = image.displayed;
        });
        let mut renderer = renderer.borrow_mut();
        renderer.handle_delta(&mut output.textures_delta);
        let Some(painted) = painted else { return false };
        assert!(painted.view().matches_photograph(&request));
        assert!(
            output
                .shapes
                .iter()
                .any(|s| matches!(s.shape, egui::Shape::Callback(_)))
        );
        renderer.render(&context, &output).unwrap();
        native
            .as_ref()
            .is_none_or(|photo| painted.view().matches_camera(&photo.capture))
    });
}

#[test]
fn a_disk_preview_survives_browsing_in_another_viewer_and_hands_off_to_native() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw");
    let paths = [root.join("roll-0.dng"), root.join("roll-1.dng")];
    let mut document = Document::default();
    document.import(&paths).unwrap();
    document.project.set_dmin(Some([3000. / 4031.; 3]));
    let [a, b] = [0, 1].map(|i| document.project.photos[i].id);
    let native_key = document.capture_key(a).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let disk = DiskCache::at(directory.path().join("previews"));
    {
        let scan = LoadedCapture::open(&paths[0]).unwrap();
        disk.store(&native_key, &camera_proxy(&scan)).unwrap();
    }

    let loader = CaptureLoader::new();
    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);
    let cache = Arc::new(PixelCache::new(0));
    let previews = Acquisition::new(provider, cache.clone(), Some(disk));
    let editing = Editing::new(document).unwrap();
    let (device, queue) = fixture_gpu();
    let display = Display::new(PreviewRenderer::new(
        crate::evaluation::Context::new(device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ));
    let new_viewer = || {
        Browser::new(
            editing.writer(),
            display.photo_preview(),
            Some(previews.clone()),
        )
    };
    let mut left = new_viewer();
    let mut right = new_viewer();

    with_application((), |app| {
        let executor = app.access().executor();
        let select = |viewer: &mut Browser, id| {
            viewer
                .select(id, &executor, |result| {
                    result.unwrap();
                })
                .unwrap();
        };
        select(&mut left, a);
        let original = control.wait_in(app, WAIT);
        assert_eq!(original.key, native_key);
        assert_eq!(original.priority, Priority::Foreground);
        app.run_until(WAIT, |_| left.pending_proxy().is_some());
        assert!(left.loading() && left.loaded().is_none());
        let upload = Arc::downgrade(&left.pending_proxy().unwrap());
        assert_eq!(cache.charges().retained, 0);
        assert!(cache.get_proxy(&native_key).is_none());
        paint_selection(app, &left);
        assert!(
            control.take().is_none(),
            "a disk hit needs no second capture"
        );

        // No disk or optional CPU retention can help on the return visit.
        std::fs::remove_dir_all(directory.path().join("previews")).unwrap();
        select(&mut right, a);
        assert!(right.pending_proxy().is_some());
        let peer = control.wait_in(app, WAIT);
        select(&mut left, b);
        assert!(left.pending_proxy().is_none());
        let away = control.wait_in(app, WAIT);
        assert_eq!(away.key, editing.accepted().capture_key(b).unwrap());
        assert!(Arc::ptr_eq(
            &right.pending_proxy().unwrap(),
            &upload.upgrade().unwrap()
        ));
        select(&mut left, a);
        let pending = left
            .pending_proxy()
            .expect("memory hit before the next executor turn");
        let returning = control.wait_in(app, WAIT);
        assert_eq!(returning.key, native_key);
        right.reset(None);
        app.run_until(WAIT, |_| {
            original.is_retired() && away.is_retired() && peer.is_retired()
        });
        assert!(Arc::ptr_eq(&pending, &upload.upgrade().unwrap()));

        assert!(returning.resume());
        app.run_until(WAIT, |_| !left.loading());
        let native = left.loaded().unwrap();
        assert_eq!(native.key, native_key);
        assert!(
            left.preview()
                .developed_proxy()
                .unwrap()
                .same_source(&pending)
        );
        paint_selection(app, &left);
        assert!(left.pending_proxy().is_none());
        assert!(cache.get_proxy(&native_key).is_none());

        // The native lease is reusable even when the optional byte budget is zero.
        select(&mut right, a);
        app.run_until(WAIT, |_| {
            assert!(
                control.take().is_none(),
                "the native source is already leased"
            );
            !right.loading()
        });
        assert!(Arc::ptr_eq(
            &native.capture,
            &right.loaded().unwrap().capture
        ));
        drop(left);
        drop(right);
        drop(pending);
        assert!(upload.upgrade().is_none());
        assert_eq!(cache.charges().retained, 0);
    });
    loader.close();
}

#[test]
fn switching_visits_reuses_resident_samples_without_reserving_cpu_space() {
    let files = [12000, 18000]
        .map(|level| crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |_, _| [level; 3]));
    let mut document = Document::default();
    document
        .import(&files.each_ref().map(|file| file.path().to_owned()))
        .unwrap();
    let [a, b] = [0, 1].map(|i| document.project.photos[i].id);
    let [first, next] = [a, b].map(|id| document.capture_key(id).unwrap());
    let [left, right] = files
        .each_ref()
        .map(|file| Arc::new(camera_proxy(&LoadedCapture::open(file.path()).unwrap())));
    let cache = Arc::new(PixelCache::new(right.retained_bytes()));
    let loader = CaptureLoader::new();
    let previews = Acquisition::new(loader.provider(None), cache.clone(), None);
    let editing = Editing::new(document).unwrap();
    let mut viewer = Browser::new(
        editing.writer(),
        super::tests::display().photo_preview(),
        Some(previews),
    );
    with_application((), |app| {
        let executor = app.access().executor();
        let select = |viewer: &mut Browser, id| {
            viewer
                .select(id, &executor, |_| panic!("no native request should run"))
                .unwrap();
            assert!(
                viewer.pending_proxy().is_some(),
                "expected an immediate hit for {id:?}"
            );
        };
        cache.publish_proxy(first.clone(), left).unwrap();
        select(&mut viewer, a);
        cache.publish_proxy(next.clone(), right).unwrap();
        assert!(
            cache.get_proxy(&first).is_none(),
            "A's upload needs no CPU copy"
        );
        select(&mut viewer, b);
        let upload = Arc::downgrade(&viewer.pending_proxy().unwrap());
        cache.set_budget(0);
        assert!(cache.get_proxy(&next).is_none());
        select(&mut viewer, b);
        assert!(Arc::ptr_eq(
            &viewer.pending_proxy().unwrap(),
            &upload.upgrade().unwrap()
        ));
        viewer.reset(None);
        assert!(upload.upgrade().is_none());
    });
    loader.close();
}

#[test]
fn a_warm_digital_preview_cannot_supply_another_registrations_starting_exposure() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let input = crate::processing::InputSettings::Digital {};
    let (photo, info) = crate::editor::document::open_photo(file.path()).unwrap();
    let register = |starting_ev| {
        let mut document = Document::default();
        document.project.input = input.clone();
        let mut photo = photo.clone();
        let crate::project::Source::Capture(capture) = &mut photo.source;
        capture.starting_ev = starting_ev;
        let id = document.register_resolved(photo, info.clone()).unwrap();
        (Editing::new(document).unwrap(), id)
    };
    let (recorded, a) = register(Some(1.75));
    let (fresh, b) = register(None);
    let native = recorded.accepted().capture_key(a).unwrap();
    assert_eq!(native, fresh.accepted().capture_key(b).unwrap());
    let pixels = Arc::new(camera_proxy(&LoadedCapture::open(file.path()).unwrap()));
    let cache = Arc::new(PixelCache::new(pixels.retained_bytes()));
    cache.publish_proxy(native, pixels).unwrap();
    let loader = CaptureLoader::new();
    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);
    let previews = Acquisition::new(provider, cache, None);
    let display = super::tests::display();
    let mut left = Browser::new(
        recorded.writer(),
        display.photo_preview(),
        Some(previews.clone()),
    );
    let mut right = Browser::new(fresh.writer(), display.photo_preview(), Some(previews));
    with_application((), |app| {
        let executor = app.access().executor();
        left.select(a, &executor, |_| panic!("retired visit"))
            .unwrap();
        let upload = left.pending_proxy().unwrap();
        left.reset(None);
        right
            .select(b, &executor, |result| {
                result.unwrap();
            })
            .unwrap();
        let original = control.wait_in(app, WAIT);
        assert!(right.pending_proxy().is_none());
        assert!(right.handle().drawable_composition().is_none());
        assert!(
            right
                .photograph()
                .unwrap()
                .neutral
                .starting_exposure()
                .is_none()
        );
        assert!(original.resume());
        app.run_until(WAIT, |_| !right.loading());
        app.run_until(WAIT, |_| right.preview().developed_proxy().is_some());
        assert!(Arc::ptr_eq(
            &upload,
            right.preview().developed_proxy().unwrap()
        ));
        let reference = right.loaded().unwrap().reference.unwrap();
        assert_eq!(
            right.photograph().unwrap().neutral.starting_exposure(),
            Some(&reference)
        );
        assert_ne!(
            right.photograph().unwrap().neutral.starting_exposure(),
            recorded
                .accepted()
                .image_recipe(a)
                .unwrap()
                .neutral
                .starting_exposure()
        );
    });
    loader.close();
}
