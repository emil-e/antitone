//! A pair of viewers sharing camera inputs without a filmstrip or a workspace.
use super::Viewer;
use crate::{
    acquisition::Acquisition,
    application::test_support::{TestApplication, with_application},
    canvas::Canvas,
    editor::{
        Document, canvas::preview::Display, editing::session::Editing,
        kittest_tests::offscreen_renderer, source::provider_fixture::ProviderFixture,
        tests::fixture_gpu,
    },
    photographic::stages::look::Looks,
    project_fixtures::ProjectFixture,
    rendering::{
        OutputTarget,
        preview::{PhotographRequest, PreviewRenderer},
    },
    scan::DevelopedSource,
    source::camera_previews::disk::DiskCache,
    source::{PixelCache, Priority, SourceLoader},
};
use egui_kittest::TestRenderer;
use std::{cell::RefCell, path::PathBuf, sync::Arc, time::Duration};

const WAIT: Duration = Duration::from_secs(30);

fn paint_selection(app: &mut TestApplication<'_, ()>, display: &Display, viewer: &Viewer) {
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
            let mut canvas = Canvas::new(ui, &response, None);
            let layout =
                viewer.navigate(&mut canvas, viewer.handle().drawable_composition().unwrap());
            let output = display.output(OutputTarget::Srgb, false, executor.clone());
            painted = viewer
                .image(canvas.ui.ctx(), layout.view(), request.clone(), output)
                .unwrap()
                .and_then(|image| image.paint(&canvas, std::convert::identity));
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
            .is_none_or(|photo| painted.view().matches_camera(&photo.developed))
    });
}

#[test]
fn a_disk_preview_survives_browsing_in_another_viewer_and_hands_off_to_native() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/raw");
    let paths = [root.join("roll-0.dng"), root.join("roll-1.dng")];
    let mut document = Document::default();
    document.import(&paths).unwrap();
    document.project.set_dmin(Some([3000. / 4031.; 3]));
    let [a, b] = [0, 1].map(|i| document.project.sources[i].id);
    let native_key = document.source_key(a).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let disk = DiskCache::at(directory.path().join("previews"));
    {
        let scan =
            DevelopedSource::open_fixture(&paths[0], document.project.acquisition_wb()).unwrap();
        disk.store(&native_key, &scan.camera_proxy().unwrap())
            .unwrap();
    }

    let loader = SourceLoader::new();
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
        Viewer::new(
            editing.reader(),
            display.photo_preview(),
            Some(previews.clone()),
        )
    };
    let mut left = new_viewer();
    let mut right = new_viewer();

    with_application((), |app| {
        let executor = app.access().executor();
        let select = |viewer: &mut Viewer, id| {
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
        let bytes = cache.get_proxy(&native_key).unwrap().retained_bytes();
        assert_eq!(cache.charges().retained, 0);
        assert_eq!(cache.protected_bytes(), bytes);
        paint_selection(app, &display, &left);
        assert!(
            control.take().is_none(),
            "a disk hit needs no second development"
        );

        // No disk or optional CPU retention can help on the return visit.
        std::fs::remove_dir_all(directory.path().join("previews")).unwrap();
        select(&mut right, a);
        assert!(right.pending_proxy().is_some());
        let peer = control.wait_in(app, WAIT);
        select(&mut left, b);
        assert!(left.pending_proxy().is_none());
        let away = control.wait_in(app, WAIT);
        assert_eq!(away.key, editing.accepted().source_key(b).unwrap());
        assert_eq!(
            cache.protected_bytes(),
            bytes,
            "the other viewer still needs A"
        );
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
        assert_eq!(
            cache.protected_bytes(),
            bytes,
            "the new visit now protects A"
        );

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
        paint_selection(app, &display, &left);
        assert!(left.pending_proxy().is_none());
        assert_eq!(cache.protected_bytes(), bytes);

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
            &native.developed,
            &right.loaded().unwrap().developed
        ));
        drop(left);
        drop(right);
        assert_eq!(cache.protected_bytes(), 0);
        assert_eq!(cache.charges().retained, 0);
    });
    loader.close();
}

#[test]
fn switching_protects_the_next_resident_hit_before_releasing_the_previous_one() {
    let files = [12000, 18000]
        .map(|level| crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |_, _| [level; 3]));
    let mut document = Document::default();
    document
        .import(&files.each_ref().map(|file| file.path().to_owned()))
        .unwrap();
    let [a, b] = [0, 1].map(|i| document.project.sources[i].id);
    let [first, next] = [a, b].map(|id| document.source_key(id).unwrap());
    let [left, right] = files.each_ref().map(|file| {
        DevelopedSource::open(file.path(), document.project.acquisition_wb())
            .unwrap()
            .camera_proxy()
            .unwrap()
    });
    let cache = Arc::new(PixelCache::new(right.retained_bytes()));
    let loader = SourceLoader::new();
    let previews = Acquisition::new(loader.provider(None), cache.clone(), None);
    let editing = Editing::new(document).unwrap();
    let mut viewer = Viewer::new(
        editing.reader(),
        super::tests::display().photo_preview(),
        Some(previews),
    );
    with_application((), |app| {
        let executor = app.access().executor();
        let select = |viewer: &mut Viewer, id| {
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
        // A is most recently used, so releasing it would evict B.
        assert!(cache.get_proxy(&first).is_some());
        select(&mut viewer, b);
        cache.set_budget(0);
        assert!(cache.get_proxy(&first).is_none());
        select(&mut viewer, b);
        viewer.reset(None);
        assert!(cache.get_proxy(&next).is_none());
    });
    loader.close();
}

#[test]
fn a_warm_digital_preview_cannot_supply_another_registrations_starting_exposure() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([2949, 11796, 5898]);
    let input = crate::processing::InputSettings::Digital {};
    let (source, development, _) = crate::editor::document::open_source(
        file.path(),
        crate::photo_acquisition::development_request(&input),
    )
    .unwrap();
    let register = |starting_ev| {
        let mut document = Document::default();
        document.project.input = input.clone();
        let mut source = source.clone();
        source.starting_ev = starting_ev;
        let id = document
            .register_resolved(source, development.clone())
            .unwrap();
        (Editing::new(document).unwrap(), id)
    };
    let (recorded, a) = register(Some(1.75));
    let (fresh, b) = register(None);
    let native = recorded.accepted().source_key(a).unwrap();
    assert_eq!(native, fresh.accepted().source_key(b).unwrap());
    let pixels = DevelopedSource::open(file.path(), None)
        .unwrap()
        .camera_proxy()
        .unwrap();
    let cache = Arc::new(PixelCache::new(pixels.retained_bytes()));
    cache.publish_proxy(native, pixels).unwrap();
    let loader = SourceLoader::new();
    let (provider, control) = ProviderFixture::holding(loader.provider(None), |_, _| true);
    let previews = Acquisition::new(provider, cache, None);
    let display = super::tests::display();
    let mut left = Viewer::new(
        recorded.reader(),
        display.photo_preview(),
        Some(previews.clone()),
    );
    let mut right = Viewer::new(fresh.reader(), display.photo_preview(), Some(previews));
    with_application((), |app| {
        let executor = app.access().executor();
        left.select(a, &executor, |_| panic!("retired visit"))
            .unwrap();
        assert!(left.pending_proxy().is_some());
        left.reset(None);
        right
            .select(b, &executor, |result| {
                result.unwrap();
            })
            .unwrap();
        let original = control.wait_in(app, WAIT);
        assert!(right.pending_proxy().is_none());
        assert!(right.handle().drawable_composition().is_none());
        assert!(right.photograph().unwrap().neutral.reference.is_none());
        assert!(original.resume());
        app.run_until(WAIT, |_| !right.loading());
        let reference = right.loaded().unwrap().reference.unwrap();
        assert_eq!(
            right.photograph().unwrap().neutral.reference,
            Some(reference)
        );
        assert_ne!(
            right.photograph().unwrap().neutral.reference,
            recorded
                .accepted()
                .image_recipe(a)
                .unwrap()
                .neutral
                .reference
        );
    });
    loader.close();
}
