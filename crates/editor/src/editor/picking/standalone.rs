use super::{Display, Picker};
use crate::{
    application::test_support::with_application,
    canvas::Canvas,
    editor::{
        Activities, Document, canvas,
        context::Context,
        dialogs::Dialogs,
        editing::session::Editing,
        status::Status,
        tests::fixture_gpu,
        tool::{Action, Tool, ToolHost},
        ui::test_support::pointer,
        viewer::Browser,
        workspace_input::WorkspaceInput,
    },
    photographic::stages::look::Looks,
    project_fixtures::ProjectFixture,
    rendering::{
        OutputTarget,
        preview::{PhotographRequest, PreviewRenderer},
    },
    source::SourceLoader,
};
use egui_kittest::TestRenderer;
use std::{rc::Rc, sync::Arc, time::Duration};

fn start<F: Future>(future: F) -> std::pin::Pin<Box<F>> {
    let mut future = Box::pin(future);
    assert!(pollster::block_on(futures_lite::future::poll_once(&mut future)).is_none());
    future
}

#[test]
fn the_measurement_picker_samples_an_independent_egui_surface() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |_, _| [12000; 3]);
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    document.project.set_dmin(Some([48000. / 65535.; 3]));
    let id = document.project.sources[0].id;
    let editing = Editing::new(document).unwrap();
    let loader = SourceLoader::new();
    let (device, queue) = fixture_gpu();
    let display = canvas::preview::Display::new(PreviewRenderer::new(
        crate::evaluation::Context::new(device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ));
    let mut viewer = Browser::new(
        editing.reader(),
        display.photo_preview(),
        Some(crate::acquisition::Acquisition::new(
            loader.provider(None),
            Arc::new(crate::source::PixelCache::new(0)),
            None,
        )),
    );
    let host = ToolHost::<dyn Tool>::default();
    let tools = host.handle();
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input);
    let status = Status::default();

    with_application((), |app| {
        let executor = app.access().executor();
        let cx = Context::new(executor.clone(), &activities, &dialogs, &status);
        viewer
            .select(id, &executor, |photo| {
                photo.unwrap();
            })
            .unwrap();
        app.run_until(Duration::from_secs(30), |_| {
            !viewer.loading() && !viewer.preview().preparing_proxy()
        });

        let picker = Picker::new(viewer.handle(), tools.clone());
        let photograph = viewer.handle();
        let sample = start(picker.pick(&cx, Display::sample("Grey swatch"), move || {
            photograph.photograph().unwrap()
        }));
        assert_eq!(tools.presentation().unwrap().identity.title, "Grey swatch");

        // Neither the grade at installation nor the one on resumption is the
        // photograph under the pointer when the user submits.
        let mut edit = editing
            .edit_photo("Exposure", viewer.edit_target())
            .unwrap();
        edit.update(|project| project.input.film_baseline_mut().unwrap().exposure = 0.75)
            .unwrap();
        let expected = viewer.photograph().unwrap();
        let ctx = egui::Context::default();
        let mut renderer = crate::editor::kittest_tests::offscreen_renderer(device, queue);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640., 480.));
        let mut frame = |events| {
            let mut layout = None;
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(screen),
                    events,
                    ..Default::default()
                },
                |ui| {
                    let (_, response) =
                        ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                    let mut canvas = Canvas::new(ui, &response, None, OutputTarget::Srgb);
                    let paint = tools.canvas(&mut canvas, &cx).unwrap();
                    if let Some(painted) = paint.displayed {
                        let request = PhotographRequest::Recipe(Arc::new(expected.clone()));
                        assert!(painted.view().matches_photograph(&request));
                        layout = Some(paint.layout);
                    }
                },
            );
            renderer.handle_delta(&mut output.textures_delta);
            renderer.render(&ctx, &output).unwrap();
            layout
        };
        let layout = frame(vec![]).unwrap_or_else(|| {
            app.run_until(Duration::from_secs(30), |_| {
                !viewer.preview().fallback.pending()
            });
            frame(vec![]).expect("painted picker after preview delivery")
        });
        let point = layout.image.center();
        frame(pointer(point, true)).unwrap();
        frame(pointer(point, false)).unwrap();
        assert!(!host.occupied());
        assert_eq!(picker.display(), None);
        drop(edit);
        assert_ne!(viewer.photograph().unwrap(), expected);
        let (patch, captured) = pollster::block_on(sample).unwrap();
        assert_eq!(patch, layout.pick_patch(point, 32));
        assert_eq!(patch.area(), 1024.);
        assert_eq!(captured, expected);
        assert!(viewer.viewport().zoom.is_none());

        // The host can outlive a visit in an independent composition.
        let stale = start(picker.pick(&cx, Display::sample("Old visit"), || {
            panic!("retired capture")
        }));
        picker.set_region(Some(patch));
        viewer.reset(Some(id));
        tools.action(Action::Primary, &cx);
        assert!(pollster::block_on(stale).is_none());
        assert!(!host.occupied());
    });
    loader.close();
}

#[test]
fn submitting_a_measurement_can_install_the_next_picker() {
    let editing = Editing::new(Document::default()).unwrap();
    let viewer = Browser::new(editing.reader(), Default::default(), None);
    let host = ToolHost::<dyn Tool>::default();
    let tools = host.handle();
    let picker = Rc::new(Picker::new(viewer.handle(), tools.clone()));
    let next = picker.clone();
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input);
    let status = Status::default();
    with_application((), |app| {
        let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);
        let first = start(picker.pick(&cx, Display::sample("First patch"), move || {
            next.install(Display::sample("Second patch"), |_| {})
                .unwrap();
        }));
        picker.set_region(Some(crate::coverage::Coverage::rectangle(
            crate::raw::Rect {
                x: 0,
                y: 0,
                width: 32,
                height: 32,
            },
        )));
        tools.action(Action::Primary, &cx);
        assert_eq!(picker.display(), Some(Display::sample("Second patch")));
        assert!(pollster::block_on(first).is_some());
        assert_eq!(tools.presentation().unwrap().identity.title, "Second patch");
    });
}
