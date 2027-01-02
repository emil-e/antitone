use super::*;
use crate::{
    application::test_support::with_application,
    canvas::Zoom,
    capture::CaptureLoader,
    editor::{Document, canvas::preview::Display, editing::session::Editing, tests::fixture_gpu},
    photographic::stages::look::Looks,
    project_fixtures::ProjectFixture,
    rendering::{OutputTarget, preview::PreviewRenderer},
};
use egui_kittest::TestRenderer;
use std::time::Duration;

/// Standalone composition: no document scope or workspace.
pub(in crate::editor) struct Browser {
    viewer: Viewer,
}

impl Browser {
    pub(in crate::editor) fn new(
        writer: Writer,
        preview: PhotoPreview,
        acquisition: Option<Acquisition>,
    ) -> Self {
        let correction = crate::editor::correction::State::default();
        let measurements =
            crate::editor::measurement::Services::new(correction.handle(None), None, None);
        let viewer = Viewer::new(
            writer,
            preview,
            acquisition,
            correction.failures(),
            &Default::default(),
            measurements,
        );
        Self { viewer }
    }

    pub(in crate::editor) fn select<'scope>(
        &mut self,
        id: PhotoId,
        executor: &Executor<'scope>,
        arrived: impl FnOnce(source::Completion<'_>) + 'scope,
    ) -> Result<(), Error> {
        self.viewer.selection.activate(id);
        self.viewer
            .start(executor, move |_, result| arrived(result))
    }

    pub(in crate::editor) fn following(&self) -> Handle {
        self.viewer.handle()
    }

    pub(in crate::editor) fn reset(&mut self, id: Option<PhotoId>) {
        self.viewer.reset(id);
    }
}

impl std::ops::Deref for Browser {
    type Target = PhotoView;

    fn deref(&self) -> &PhotoView {
        self.viewer.view()
    }
}

#[test]
fn navigation_replaces_only_the_active_visit_and_restart_keeps_selection() {
    use crate::editor::{
        Activities, context::Context, dialogs::Dialogs, status::Status,
        workspace_input::WorkspaceInput,
    };
    let mut document = Document::default();
    let [a, b] = ["a.dng", "b.dng"].map(|name| {
        document
            .register_fixture(Photo::from_capture(name.into()), [0, 0, 900, 600])
            .unwrap()
    });
    let editing = Editing::new(document).unwrap();
    let mut viewer = Browser::new(editing.writer(), PhotoPreview::default(), None).viewer;
    let following = viewer.handle();
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input);
    let status = Status::default();
    with_application((), |app| {
        let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);
        viewer.navigate(Navigation::Browse(a), &cx);
        let first = following.current();
        let input_id = egui::Id::new("canvas");
        viewer.visit.canvas_frame.input_id = Some(input_id);
        let tools = viewer.visit.tools.handle();
        let edit = editing.edit_photo("Exposure", first.edit_target()).unwrap();
        viewer.navigate(Navigation::Select(1, Gesture::Toggle), &cx);
        assert_eq!(viewer.visit.canvas_frame.input_id, Some(input_id));
        assert!(tools.is_live() && first.same_view(&following.current()));
        viewer.navigate(Navigation::Select(0, Gesture::Toggle), &cx);
        assert!(!first.is_live() && !tools.is_live());
        assert_eq!(viewer.visit.canvas_frame.input_id, None);
        assert!(editing.writer().commit(edit).is_err());
        assert_eq!(viewer.selection().active(), Some(b));
        let second = following.current();
        assert_eq!(second.id(), Some(b));
        assert!(viewer.view().loading());
        // Plain selection moves just the anchor from A to B.
        viewer.navigate(Navigation::Select(1, Gesture::Plain), &cx);
        assert_eq!(viewer.selection().anchor(), Some(b));
        assert!(second.is_live());
        app.run_until(Duration::from_secs(5), |_| !viewer.view().loading());
        assert!(viewer.view().loaded().is_none());
        viewer.navigate(Navigation::Browse(b), &cx);
        assert!(second.is_live());
        viewer.navigate(Navigation::Select(0, Gesture::Toggle), &cx);
        assert!(second.is_live());
        viewer.visit.canvas_frame.input_id = Some(input_id);
        viewer.restart(&cx);
        assert_eq!(viewer.visit.canvas_frame.input_id, None);
        assert!(!second.is_live());
        assert_eq!(following.current().id(), Some(b));
        assert_eq!(viewer.selection().ids(), &[b, a]);
        assert_eq!(viewer.selection().anchor(), Some(b));
    });
}

pub(super) fn display() -> Display {
    let (device, queue) = fixture_gpu();
    Display::new(PreviewRenderer::new(
        crate::evaluation::Context::new(device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ))
}

fn paint(executor: &Executor<'_>, left: &Browser, right: &Browser) -> usize {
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
                    let mut canvas = Canvas::new(ui, &response, zoom, OutputTarget::Srgb);
                    let layout = viewer.navigate(&mut canvas, viewer.composition().unwrap());
                    let request = PhotographRequest::Recipe(Arc::new(viewer.photograph().unwrap()));
                    let image = viewer.handle().paint(&mut canvas, layout.view(), executor);
                    let requested = image
                        .requested
                        .expect("live edits even before the first draw");
                    assert!(requested.capture() == &request);
                    let Some(painted) = image.displayed else {
                        continue;
                    };
                    assert!(painted.view().matches_photograph(&request));
                }
            });
        },
    );
    renderer.handle_delta(&mut output.textures_delta);
    renderer.render(&context, &output).unwrap();
    output
        .shapes
        .iter()
        .filter(|s| matches!(s.shape, egui::Shape::Callback(_)))
        .count()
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
    let [a, b] = [0, 1].map(|i| document.project.photos[i].id);
    let editing = Editing::new(document).unwrap();
    let loader = CaptureLoader::new();
    let display = display();
    let [mut left, mut right] = [a, b].map(|_| {
        Browser::new(
            editing.writer(),
            display.photo_preview(),
            Some(crate::acquisition::Acquisition::new(
                loader.provider(None),
                Arc::new(crate::capture::PixelCache::new(0)),
                None,
            )),
        )
    });
    drop(display);
    let handle = left.following();
    let settings = left.viewer.settings();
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
        select(&mut right, a);
        assert!(left.loading() && right.loading());
        let ready = |viewer: &Browser| !viewer.loading() && !viewer.updating(false);
        app.run_until(Duration::from_secs(30), |_| ready(&left) && ready(&right));
        let original = handle.current().photograph().unwrap();
        assert_eq!(original, right.photograph().unwrap());
        let first = left.handle();
        let target = first.edit_target();
        assert!(first.same_view(&handle.current()));
        let mut drag = editing.edit_photo("Exposure", target.clone()).unwrap();
        drag.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.75)
            .unwrap();
        let changed = handle.current().photograph().unwrap();
        assert_eq!(changed.baseline.exposure, 0.75);
        assert_eq!(right.photograph().unwrap(), changed);
        assert_eq!(editing.accepted().image_recipe(a).unwrap(), original);

        assert_eq!(paint(&executor, &left, &right), 0);
        app.run_until(Duration::from_secs(30), |_| {
            [&left, &right]
                .iter()
                .all(|viewer| viewer.preview().working.support_ready())
        });
        assert_eq!(paint(&executor, &left, &right), 2);
        assert!(left.viewport().zoom.is_none());
        assert_eq!(right.viewport().zoom, Some(1.));

        left.set_source(true);
        left.set_source_exposure(1.25);
        assert!(!right.showing_source());
        assert_eq!(right.viewing().exposure, 0.);
        select(&mut left, b);
        assert_eq!(left.viewing().exposure, 1.25);
        assert_eq!(settings.get().exposure, 1.25);
        assert!(!first.is_live());
        assert_eq!(first.id(), None);
        assert!(first.loaded().is_none());
        assert!(matches!(first.photograph(), Err(Error::Cancelled)));
        assert_eq!(handle.current().id(), Some(b));
        assert_eq!(first.viewport(), None);
        first.set_viewport(right.viewport());
        assert!(left.viewport().zoom.is_none());
        assert!(editing.writer().commit(drag).is_err());
        assert_eq!(right.photograph().unwrap(), original);
        app.run_until(Duration::from_secs(30), |_| ready(&left));
        assert_eq!(
            left.loaded().unwrap().key().file(),
            &crate::capture::FileKey::new(files[1].path())
        );
        assert_eq!(
            handle.current().photograph().unwrap(),
            editing.accepted().image_recipe(b).unwrap()
        );
        select(&mut left, a);
        assert_eq!(handle.current().photograph().unwrap(), original);
        assert!(!first.same_view(&handle.current()));
        assert!(first.selected().is_none());
        assert!(editing.edit_photo("Expired", target).is_err());
        assert_eq!(right.viewport().zoom, Some(1.));
        assert_eq!(
            right.loaded().unwrap().key().file(),
            &crate::capture::FileKey::new(files[0].path())
        );
        drop(left);
        assert!(matches!(
            handle.current().photograph(),
            Err(Error::Cancelled)
        ));
        assert_eq!(right.photograph().unwrap(), original);
    });
    loader.close();
}

#[test]
fn one_viewer_paints_source_on_different_surfaces_without_switching_the_normal_view() {
    use crate::canvas::Destination;
    use glam::DMat3;

    let file = crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |_, _| [18000; 3]);
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    document.project.set_dmin(Some([48000. / 65535.; 3]));
    let id = document.project.photos[0].id;
    let editing = Editing::new(document).unwrap();
    let loader = CaptureLoader::new();
    let mut viewer = Browser::new(
        editing.writer(),
        display().photo_preview(),
        Some(Acquisition::new(
            loader.provider(None),
            Arc::new(crate::capture::PixelCache::new(0)),
            None,
        )),
    );
    viewer.set_source_exposure(0.5);
    with_application((), |app| {
        let executor = app.access().executor();
        viewer
            .select(id, &executor, |result| {
                result.unwrap();
            })
            .unwrap();
        app.run_until(Duration::from_secs(30), |_| {
            !viewer.loading() && !viewer.updating(false)
        });
        let handle = viewer.handle();
        let (input, preview) = handle.inspection_input().unwrap();
        let source =
            PhotographRequest::inspection(viewer.viewing().parameters(&input, preview).unwrap())
                .unwrap();
        let positive = PhotographRequest::Recipe(Arc::new(viewer.photograph().unwrap()));
        let context = egui::Context::default();
        let (device, queue) = fixture_gpu();
        let mut renderer = crate::editor::kittest_tests::offscreen_renderer(device, queue);
        let surfaces = [
            (OutputTarget::Srgb, DMat3::IDENTITY, true),
            (OutputTarget::Srgb, DMat3::ZERO, true),
            (OutputTarget::Rec2020_1000, DMat3::IDENTITY, true),
            (OutputTarget::Srgb, DMat3::IDENTITY, false),
        ];
        let mut paint = |surfaces: &[(OutputTarget, DMat3, bool)]| {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            let (image, centres) = loop {
                app.pump();
                let mut centres = Vec::new();
                let mut output = context.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(240., 64.),
                        )),
                        ..Default::default()
                    },
                    |ui| {
                        ui.horizontal(|ui| {
                            for &(target, transform, inspect) in surfaces {
                                let (rect, response) = ui.allocate_exact_size(
                                    egui::vec2(40., 40.),
                                    egui::Sense::hover(),
                                );
                                let mut canvas = Canvas::new(
                                    ui,
                                    &response,
                                    None,
                                    Destination {
                                        target,
                                        linear_srgb_to_composite: transform,
                                    },
                                );
                                let layout =
                                    viewer.navigate(&mut canvas, viewer.composition().unwrap());
                                let image = if inspect {
                                    handle.paint_source(&mut canvas, layout.view(), &executor)
                                } else {
                                    handle.paint(&mut canvas, layout.view(), &executor)
                                };
                                let requested = image.requested.unwrap();
                                assert_eq!(requested.target(), target);
                                assert_eq!(requested.capture().is_inspection(), inspect);
                                let Some(frame) = image.displayed else {
                                    continue;
                                };
                                centres.push(rect.center());
                                assert_eq!(frame.view().target(), target);
                                assert!(frame.view().matches_photograph(if inspect {
                                    &source
                                } else {
                                    &positive
                                }));
                                assert!(!viewer.showing_source());
                            }
                        });
                    },
                );
                renderer.handle_delta(&mut output.textures_delta);
                let image = renderer.render(&context, &output).unwrap();
                if centres.len() == surfaces.len() {
                    break (image, centres);
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "only {centres:?} painted"
                );
                std::thread::sleep(Duration::from_millis(5));
            };
            centres
                .into_iter()
                .map(|p| image.get_pixel(p.x as u32, p.y as u32)[1])
                .collect::<Vec<_>>()
        };

        // One working view follows the current request without needing a proxy.
        let sequential = surfaces
            .each_ref()
            .map(|surface| paint(std::slice::from_ref(surface))[0]);
        assert!(sequential[0] > 0);
        assert_eq!(sequential[1], 0);
        assert!(viewer.preview().developed_proxy().is_none());

        // Concurrent inspection and positive surfaces share the provisional upload.
        viewer.clear();
        viewer.supply_camera_proxy();
        let simultaneous = paint(&surfaces);
        assert!(simultaneous[0] > 0);
        assert_eq!(
            simultaneous[1], 0,
            "the second surface uses its own transform"
        );
    });
    loader.close();
}

#[test]
fn retiring_the_visit_from_its_arrival_callback_cannot_start_a_proxy_for_its_successor() {
    let file = crate::raw_fixture::bayer_dng_with_rgb([350, 600, 450]);
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    let id = document.project.photos[0].id;
    let editing = Editing::new(document).unwrap();
    let loader = CaptureLoader::new();
    let viewer = Browser::new(
        editing.writer(),
        display().photo_preview(),
        Some(crate::acquisition::Acquisition::new(
            loader.provider(None),
            Arc::new(crate::capture::PixelCache::new(0)),
            None,
        )),
    );
    with_application(viewer, |app| {
        let access = app.access();
        app.update(|viewer| {
            viewer
                .select(id, &access.executor(), move |result| {
                    result.unwrap();
                    access.update(|viewer| viewer.reset(None)).unwrap();
                })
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
        .register_fixture(
            crate::project::Photo::from_capture("negative.dng".into()),
            [0, 0, 900, 600],
        )
        .unwrap();
    let editing = Editing::new(document).unwrap();
    let mut viewer = Browser::new(editing.writer(), PhotoPreview::default(), None);
    with_application((), |app| {
        let executor = app.access().executor();
        viewer
            .select(id, &executor, |_| panic!("retired visit"))
            .unwrap();
        let failed = Rc::new(std::cell::Cell::new(false));
        let notification = failed.clone();
        viewer
            .select(id, &executor, move |result| {
                assert!(result.is_err());
                notification.set(true);
            })
            .unwrap();
        app.run_until(Duration::from_secs(5), |_| !viewer.loading());
        assert!(failed.get());
        assert!(viewer.loaded().is_none());
    });
}
