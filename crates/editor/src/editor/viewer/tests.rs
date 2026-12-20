use super::*;
use crate::{
    application::test_support::with_application,
    canvas::Zoom,
    editor::{Document, canvas::preview::Display, editing::session::Editing, tests::fixture_gpu},
    photographic::stages::look::Looks,
    project_fixtures::ProjectFixture,
    rendering::{OutputTarget, preview::PreviewRenderer},
    source::SourceLoader,
};
use egui_kittest::TestRenderer;
use std::time::Duration;

fn display() -> Display {
    let (device, queue) = fixture_gpu();
    Display::new(PreviewRenderer::new(
        crate::evaluation::Context::new(device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ))
}

fn paint(display: &Display, executor: &Executor<'_>, left: &Viewer, right: &Viewer) {
    let (device, queue) = fixture_gpu();
    let context = egui::Context::default();
    let mut renderer = crate::editor::kittest_tests::offscreen_renderer(device, queue);
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(128., 64.),
            )),
            ..Default::default()
        },
        |ui| {
            ui.horizontal(|ui| {
                for (viewer, zoom) in [(left, None), (right, Some(Zoom::ActualSize))] {
                    let (_, response) =
                        ui.allocate_exact_size(egui::vec2(40., 40.), egui::Sense::click_and_drag());
                    let mut canvas = Canvas::new(ui, &response, zoom);
                    let layout = viewer.navigate(&mut canvas, viewer.composition().unwrap());
                    let request = PhotographRequest::Recipe(Arc::new(viewer.photograph().unwrap()));
                    let painted = viewer
                        .image(
                            canvas.ui.ctx(),
                            layout.view(),
                            None,
                            request.clone(),
                            display.output(OutputTarget::Srgb, false, executor.clone()),
                        )
                        .unwrap()
                        .unwrap()
                        .paint(&canvas, std::convert::identity)
                        .unwrap();
                    assert!(painted.view().matches_photograph(&request));
                }
            });
        },
    );
    renderer.handle_delta(&mut output.textures_delta);
    assert_eq!(
        output
            .shapes
            .iter()
            .filter(|s| matches!(s.shape, egui::Shape::Callback(_)))
            .count(),
        2
    );
    renderer.render(&context, &output).unwrap();
}

#[test]
fn viewers_share_edits_but_browse_paint_and_retire_independently() {
    let files = [12000, 18000]
        .map(|level| crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |_, _| [level; 3]));
    let mut document = Document::default();
    document
        .import(&files.each_ref().map(|file| file.path().to_owned()))
        .unwrap();
    document.project.set_dmin(Some([48000. / 65535.; 3]));
    let [a, b] = [0, 1].map(|i| document.project.sources[i].id);
    let editing = Editing::new(document).unwrap();
    let loader = SourceLoader::new();
    let display = display();
    let [mut left, mut right] =
        [a, b].map(|_| Viewer::new(editing.reader(), display.photo_preview()));
    let handle = left.handle();
    with_application((), |app| {
        let executor = app.access().executor();
        let select = |viewer: &mut Viewer, id| {
            viewer
                .select(
                    id,
                    Some(loader.provider(None)),
                    &executor,
                    |result| {
                        result.unwrap();
                        None
                    },
                    |_, _| {},
                )
                .unwrap();
        };
        select(&mut left, a);
        select(&mut right, a);
        assert!(left.loading() && right.loading());
        let ready = |viewer: &Viewer| !viewer.loading() && !viewer.updating(false);
        app.run_until(Duration::from_secs(30), |_| ready(&left) && ready(&right));
        let original = handle.photograph().unwrap();
        assert_eq!(original, right.photograph().unwrap());
        let first = left.lifetime();
        let mut drag = editing.edit_photo("Exposure", a, first.clone()).unwrap();
        drag.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.75)
            .unwrap();
        let changed = handle.photograph().unwrap();
        assert_eq!(changed.baseline.exposure, 0.75);
        assert_eq!(right.photograph().unwrap(), changed);
        assert_eq!(editing.accepted().image_recipe(a).unwrap(), original);

        paint(&display, &executor, &left, &right);
        assert!(left.viewport().zoom.is_none());
        assert_eq!(right.viewport().zoom, Some(1.));

        select(&mut left, b);
        assert!(first.upgrade().is_none());
        assert!(editing.writer().commit(drag).is_err());
        assert_eq!(right.photograph().unwrap(), original);
        app.run_until(Duration::from_secs(30), |_| ready(&left));
        assert_eq!(left.loaded().unwrap().key.path(), files[1].path());
        assert_eq!(
            handle.photograph().unwrap(),
            editing.accepted().image_recipe(b).unwrap()
        );
        select(&mut left, a);
        assert_eq!(handle.photograph().unwrap(), original);
        assert!(editing.edit_photo("Expired", a, first).is_err());
        assert_eq!(right.viewport().zoom, Some(1.));
        assert_eq!(right.loaded().unwrap().key.path(), files[0].path());
        drop(left);
        assert!(matches!(handle.photograph(), Err(Error::Cancelled)));
        assert_eq!(right.photograph().unwrap(), original);
    });
    loader.close();
}

#[test]
fn retiring_the_visit_from_its_arrival_callback_cannot_start_a_proxy_for_its_successor() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    let id = document.project.sources[0].id;
    let editing = Editing::new(document).unwrap();
    let loader = SourceLoader::new();
    let viewer = Viewer::new(editing.reader(), display().photo_preview());
    with_application(viewer, |app| {
        let access = app.access();
        app.update(|viewer| {
            viewer
                .select(
                    id,
                    Some(loader.provider(None)),
                    &access.executor(),
                    move |result| {
                        result.unwrap();
                        access.update(|viewer| viewer.reset(None)).unwrap();
                        None
                    },
                    |_, _| panic!("retired visit sampled a proxy"),
                )
                .unwrap();
        });
        app.run_until(Duration::from_secs(30), |viewer| viewer.id().is_none());
        app.read(|viewer| {
            assert!(viewer.loaded().is_none());
            assert!(!viewer.updating(false));
            assert!(viewer.preview().developed_proxy().is_none());
        });
    });
    loader.close();
}

#[test]
fn only_the_current_visit_can_deliver_an_acquisition_failure() {
    let mut document = Document::default();
    let id = document
        .register_with_development(
            crate::project::Source::new("negative.dng".into()),
            [0, 0, 900, 600],
            [1.; 4],
        )
        .unwrap();
    let editing = Editing::new(document).unwrap();
    let mut viewer = Viewer::new(editing.reader(), PhotoPreview::default());
    with_application((), |app| {
        let executor = app.access().executor();
        viewer
            .select(
                id,
                None,
                &executor,
                |_| panic!("retired visit"),
                |_, _| unreachable!(),
            )
            .unwrap();
        let failed = Rc::new(std::cell::Cell::new(false));
        let notification = failed.clone();
        viewer
            .select(
                id,
                None,
                &executor,
                move |result| {
                    assert!(result.is_err());
                    notification.set(true);
                    None
                },
                |_, _| unreachable!(),
            )
            .unwrap();
        app.run_until(Duration::from_secs(5), |_| !viewer.loading());
        assert!(failed.get());
        assert!(viewer.loaded().is_none());
    });
}
