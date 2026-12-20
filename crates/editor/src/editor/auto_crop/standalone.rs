//! A two-photo application. The region producer and its acquisition services
//! live outside the UI model. Drive the review only through the public host.
use super::AutoCrop;
use crate::{
    application::{
        UiContext,
        test_support::{TestApplication, with_application},
    },
    canvas::Canvas,
    editor::{
        Activities, Document,
        canvas::{self, preview::Display},
        context::Context,
        crop_editor::CropTool,
        dialogs::Dialogs,
        editing::session::Editing,
        history::Direction,
        source_sampling::SamplingInputs,
        spatial,
        status::Status,
        tests::fixture_gpu,
        tool::{Action, Tool, ToolHost},
        ui::test_support::pointer,
        viewer::Viewer,
        workspace_input::WorkspaceInput,
    },
    photographic::stages::look::Looks,
    project::SourceId,
    project_fixtures::ProjectFixture,
    rendering::{
        OutputTarget,
        preview::{PhotographRequest, PreviewRenderer},
    },
    source::{SourceCache, SourceLoader, SourceProvider},
    viewport::CanvasLayout,
};
use egui_kittest::TestRenderer;
use std::{sync::Arc, time::Duration};

mod editing;

struct Album {
    editing: Editing,
    viewer: Viewer,
    display: Display,
    host: ToolHost<dyn Tool>,
    regions: spatial::Regions,
    input: WorkspaceInput,
    activities: Activities,
    dialogs: Dialogs,
    status: Status,
}

impl Album {
    fn context<'s>(&self, cx: &UiContext<'s, Self>) -> Context<'s> {
        Context::new(cx.executor(), &self.activities, &self.dialogs, &self.status)
    }
}

fn surface() -> impl FnMut(&TestApplication<'_, Album>, Vec<egui::Event>) -> CanvasLayout {
    let (device, queue) = fixture_gpu();
    let mut renderer = crate::editor::kittest_tests::offscreen_renderer(device, queue);
    let ctx = egui::Context::default();
    move |app, events| {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900., 650.),
            )),
            events,
            ..Default::default()
        };
        let mut layout = None;
        let mut output = ctx.run_ui(input, |ui| {
            let (_, response) =
                ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
            let mut canvas = Canvas::new(ui, &response, None);
            layout = app.enter(|album, cx| {
                let mut frame = canvas::Frame::default();
                let output = album
                    .display
                    .output(OutputTarget::Srgb, false, cx.executor());
                let layout = album.host.handle().canvas(
                    &mut canvas,
                    canvas::Target::new(output, &mut frame),
                    &album.context(cx),
                );
                let painted = frame.displayed.as_ref().unwrap_or_else(|| {
                    panic!(
                        "no review frame: {:?}, {}",
                        album.viewer.failure(false),
                        album.status.get()
                    )
                });
                let request =
                    PhotographRequest::Recipe(Arc::new(album.viewer.photograph().unwrap()));
                assert!(painted.view().matches_photograph(&request));
                layout
            });
        });
        assert!(
            output
                .shapes
                .iter()
                .any(|s| matches!(s.shape, egui::Shape::Callback(_)))
        );
        renderer.handle_delta(&mut output.textures_delta);
        renderer.render(&ctx, &output).unwrap();
        layout.unwrap()
    }
}

fn with_album(
    test: impl FnOnce(
        &mut TestApplication<'_, Album>,
        AutoCrop<dyn Tool>,
        &spatial::Service,
        Arc<dyn SourceProvider>,
    ),
) {
    let files = [12000, 18000].map(|level| {
        crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |x, y| {
            if (8..56).contains(&x) && (14..50).contains(&y) {
                [level; 3]
            } else {
                [48000; 3]
            }
        })
    });
    let mut document = Document::default();
    document
        .import(&files.each_ref().map(|file| file.path().to_owned()))
        .unwrap();
    document.project.set_dmin(Some([48000. / 65535.; 3]));

    let selected = document.project.sources[0].id;
    let loader = SourceLoader::new();
    let backend = loader.provider(None);
    let cache = Arc::new(SourceCache::new(0));
    let photos = cache.provider(backend.clone());
    let samples = SamplingInputs::for_document(&document);
    let editing = Editing::new(document).unwrap();
    let regions = spatial::Service::new(&editing, cache, samples.access());

    let input = WorkspaceInput::default();
    let display = display();
    let album = Album {
        viewer: Viewer::new(editing.reader(), display.photo_preview()),
        editing,
        display,
        host: Default::default(),
        regions: regions.handle(Some(backend)),
        activities: Activities::new(input.clone()),
        dialogs: Dialogs::new(input.clone()),
        input,
        status: Status::default(),
    };
    let crop = AutoCrop::new(
        album.viewer.handle(),
        album.editing.writer(),
        album.host.handle(),
    );
    with_application(album, |app| {
        browse(app, photos.clone(), selected);
        test(app, crop, &regions, photos);
    });
    loader.close();
}

fn display() -> Display {
    let (device, queue) = fixture_gpu();
    Display::new(PreviewRenderer::new(
        crate::evaluation::Context::new(device, Default::default()),
        queue.clone(),
        Arc::new(Looks::new(device)),
    ))
}

fn browse(app: &mut TestApplication<'_, Album>, photos: Arc<dyn SourceProvider>, id: SourceId) {
    app.enter(|album, cx| {
        album
            .viewer
            .select(
                id,
                Some(photos),
                &cx.executor(),
                |result| {
                    result.unwrap();
                    None
                },
                |_, _| {},
            )
            .unwrap();
    });
    app.run_until(Duration::from_secs(30), |album| {
        !album.viewer.loading() && !album.viewer.preview().preparing_proxy()
    });
    app.read(|album| {
        assert_eq!(album.viewer.id(), Some(id));
        assert!(album.viewer.loaded().is_some());
    });
}

#[test]
fn a_retired_host_cannot_start_a_modal_review_on_a_live_document() {
    with_album(|app, mut crop, regions, _| {
        app.enter(|album, cx| {
            let ids = album.editing.accepted().project.source_ids().collect();
            assert!(crop.review_available());
            album.host = ToolHost::default();
            assert!(!crop.review_available());
            assert!(
                crop.start_review(ids, album.regions.clone(), &album.context(cx))
                    .is_none()
            );
            assert!(!regions.preparing());
            assert!(!album.input.is_blocked());
            assert!(!album.host.occupied());
        });
    });
}

#[test]
fn dropping_a_photo_suggestion_leaves_preparation_available_for_the_next_request() {
    with_album(|app, crop, regions, _| {
        let (id, before) = app.read(|album| {
            (
                album.viewer.id().unwrap(),
                album.editing.accepted().project.clone(),
            )
        });
        let request = |album: &mut Album, cx: &UiContext<'_, Album>| {
            let suggestion = crop
                .suggestions(album.regions.clone())
                .propose_photo_crop(id, &album.context(cx))
                .unwrap();
            cx.spawn(move |_| suggestion).unwrap()
        };
        let first = app.enter(request);
        assert!(regions.preparing());
        drop(first);
        app.run_until(Duration::from_secs(30), |_| !regions.preparing());
        let prepared = regions.ready();
        let next = app.enter(request);
        app.run_until(Duration::from_secs(5), |_| next.is_finished());
        let proposal = next.get().unwrap().as_ref().unwrap().as_ref().unwrap();
        app.read(|album| {
            assert_ne!(
                proposal.size,
                crate::crop::Crop::from_region(album.viewer.loaded().unwrap().area()).size
            );
            assert!(Arc::ptr_eq(&prepared, &regions.ready()));
            assert!(!album.host.occupied());
            assert_eq!(album.editing.accepted().project, before);
            assert_eq!(album.editing.label(Direction::Undo), None);
        });
    });
}

#[test]
fn preparation_can_finish_without_access_to_the_album_and_only_the_batch_survives_browsing() {
    with_album(|app, mut crop, regions, _| {
        let ids = app.read(|album| {
            album
                .editing
                .accepted()
                .project
                .source_ids()
                .collect::<Vec<_>>()
        });

        // The workflow executor has no Album to borrow, even after a dialog.
        with_application((), |work| {
            let cx = app.read(|album| {
                Context::new(
                    work.access().executor(),
                    &album.activities,
                    &album.dialogs,
                    &album.status,
                )
            });
            app.update(|album| {
                crop.start_review(ids.clone(), album.regions.clone(), &cx)
                    .unwrap()
            });
            assert!(regions.preparing());
            let mut answer = cx.dialog(|_, _, _| Some(42));
            work.run_until(Duration::from_secs(30), |_| !regions.preparing());
            assert!(crop.active() && !crop.reviewing());
            app.update(|album| {
                assert!(album.input.is_blocked());
                album.viewer.reset(Some(ids[1]));
                album.dialogs.paint(&egui::Context::default(), false);
            });
            assert_eq!(answer.try_recv(), Ok(Some(42)));
            work.run_until(Duration::from_secs(5), |_| crop.reviewing());
            assert_eq!(crop.snapshot().unwrap().entries.len(), 2);

            let pending = app.update(|album| {
                album.host.end();
                let suggestion = crop
                    .suggestions(album.regions.clone())
                    .propose_photo_crop(ids[1], &cx)
                    .unwrap();
                // Returning to the same photo does not revive its previous visit.
                album.viewer.reset(Some(ids[0]));
                album.viewer.reset(Some(ids[1]));
                cx.spawn(async move |_| suggestion.await).unwrap()
            });
            work.run_until(Duration::from_secs(5), |_| pending.is_finished());
            assert!(pending.get().unwrap().is_none());
        });
    });
}

#[test]
fn a_live_host_and_identical_photos_do_not_retarget_a_retired_review_or_waiter() {
    with_album(|app, mut crop, regions, _| {
        let before = app.read(|album| album.editing.accepted());
        app.enter(|album, cx| {
            crop.start_review(
                before.project.source_ids().collect(),
                album.regions.clone(),
                &album.context(cx),
            )
            .unwrap()
        });
        let enabled = |album: &Album| {
            album
                .host
                .handle()
                .presentation()
                .unwrap()
                .actions
                .primary()
                .unwrap()
                .enabled
        };
        app.run_until(Duration::from_secs(30), enabled);
        let waiter = app.enter(|album, cx| {
            let ready = album.regions.prepare(&album.context(cx)).unwrap();
            assert!(!regions.preparing());
            let waiter = cx.spawn(move |_| ready).unwrap();
            album.editing = Editing::new((*before).clone()).unwrap();
            waiter
        });
        app.run_until(Duration::from_secs(5), |_| waiter.is_finished());
        assert!(waiter.get().unwrap().is_none());
        app.enter(|album, cx| {
            assert!(crop.active());
            assert!(!enabled(album));
            assert!(!crop.review_available());
            assert!(
                album
                    .host
                    .handle()
                    .roll_preview()
                    .images
                    .compositions
                    .is_empty()
            );
            album
                .host
                .handle()
                .action(Action::Primary, &album.context(cx));
            assert_eq!(album.editing.accepted().project, before.project);
            assert_eq!(album.editing.label(Direction::Undo), None);
        });
    });
}

#[test]
fn manual_crop_can_resize_cancel_and_apply_through_the_same_host() {
    with_album(|app, crop, _, _| {
        let before = app.read(|album| album.editing.accepted());
        let id = before.project.sources[0].id;
        let tools = app.read(|album| album.host.handle());
        let mut frame = surface();
        for action in [Action::Dismiss, Action::Primary] {
            let installation = app.read(|album| {
                let base = album.viewer.composition().unwrap();
                CropTool::new(
                    base,
                    album.viewer.handle(),
                    album.editing.writer(),
                    crop.suggestions(album.regions.clone()),
                )
                .install(&tools)
                .unwrap()
                .installation
            });
            assert_eq!(tools.presentation().unwrap().identity.title, "Crop");
            let initial = frame(app, vec![]);
            let edge = initial.image.right_center();
            let drag = edge.lerp(initial.image.center(), 0.4);
            frame(app, pointer(edge, true));
            frame(app, vec![egui::Event::PointerMoved(drag)]);
            let resized = frame(app, pointer(drag, false));
            assert!(resized.composition.crop().size[0] < initial.composition.crop().size[0]);
            app.enter(|album, cx| {
                assert_eq!(album.editing.accepted().project, before.project);
                assert_eq!(album.editing.label(Direction::Undo), None);
                tools.action(action, &album.context(cx));
                assert!(!installation.is_active());
                assert!(!album.host.occupied());
                if action == Action::Dismiss {
                    assert_eq!(album.editing.accepted().project, before.project);
                    assert_eq!(album.editing.label(Direction::Undo), None);
                } else {
                    assert_eq!(
                        album.editing.accepted().project.source(id).unwrap().crop,
                        Some(resized.composition.crop())
                    );
                    assert_eq!(album.editing.label(Direction::Undo), Some("Crop"));
                }
            });
        }
    });
}

#[test]
fn detect_browse_drag_and_apply_with_an_intervening_grade() {
    with_album(|app, mut crop, regions, photos| {
        let before = app.read(|album| album.editing.accepted().project.clone());
        let tools = app.read(|album| album.host.handle());
        app.enter(|album, cx| {
            crop.start_review(
                before.source_ids().collect(),
                album.regions.clone(),
                &album.context(cx),
            )
            .unwrap()
        });
        assert!(regions.preparing());
        app.enter(|album, cx| {
            assert!(album.activities.has_modal());
            assert!(
                !tools
                    .presentation()
                    .unwrap()
                    .actions
                    .primary()
                    .unwrap()
                    .enabled
            );
            tools.action(Action::Dismiss, &album.context(cx));
        });
        assert!(!crop.active());
        assert!(
            regions.preparing(),
            "closing a review did not cancel its producer"
        );
        app.run_until(Duration::from_secs(30), |_| !regions.preparing());
        let prepared = regions.ready();
        assert_eq!(prepared.sources().len(), 2);
        app.enter(|album, cx| {
            crop.start_review(
                before.source_ids().collect(),
                album.regions.clone(),
                &album.context(cx),
            )
            .unwrap()
        });
        app.run_until(Duration::from_secs(5), |_| crop.reviewing());
        app.read(|album| {
            assert!(
                tools
                    .presentation()
                    .unwrap()
                    .actions
                    .primary()
                    .unwrap()
                    .enabled,
                "{}: {:?}",
                album.status.get(),
                tools.roll_preview().warnings
            );
            assert!(Arc::ptr_eq(&prepared, &regions.ready()));
        });

        let mut frame = surface();
        frame(app, vec![]);
        let second = before.sources[1].id;
        app.update(|album| {
            assert_eq!(album.editing.accepted().project, before);
            assert_eq!(album.editing.label(Direction::Undo), None);
            let writer = album.editing.writer();
            let mut grade = writer.edit("Exposure").unwrap();
            grade
                .update(|project| project.grade.exposure = 0.75)
                .unwrap();
            writer.commit(grade).unwrap();
        });
        browse(app, photos, second);
        let graded = app.read(|album| album.editing.accepted().project.clone());
        let proposals = || tools.roll_preview().images.compositions;
        let initial = proposals();
        assert_eq!(initial.len(), 2);
        let layout = frame(app, vec![]);
        assert_eq!(initial[1].0, second);
        let corners = initial[1]
            .1
            .crop()
            .coverage()
            .unwrap()
            .corners()
            .map(|point| layout.screen_frame_point(layout.composition.source_to_frame(point)));
        let edge = corners[0].lerp(corners[1], 0.5);
        let drag = edge.lerp(corners[3].lerp(corners[2], 0.5), 0.03);

        frame(app, pointer(edge, true));
        frame(app, vec![egui::Event::PointerMoved(drag)]);
        frame(app, pointer(drag, false));
        let adjusted = proposals();
        assert_eq!(adjusted.len(), 2);
        for ((id, was), (now, change)) in initial.iter().zip(&adjusted) {
            assert_eq!(id, now);
            assert!(change.crop().size[0] < was.crop().size[0]);
            assert!(change.crop().size[1] < was.crop().size[1]);
            assert_eq!(change.crop().center, was.crop().center);
        }
        app.enter(|album, cx| {
            assert_eq!(album.editing.accepted().project, graded);
            assert_eq!(album.editing.label(Direction::Undo), Some("Exposure"));
            tools.action(Action::Primary, &album.context(cx));
            assert_eq!(album.editing.accepted().project.grade.exposure, 0.75);
            assert!(!crop.active());
            assert!(!album.host.occupied());
            assert_eq!(album.editing.label(Direction::Undo), Some("Auto-crop"));
            for (id, proposal) in adjusted {
                assert_eq!(
                    album.editing.accepted().project.source(id).unwrap().crop,
                    Some(proposal.crop())
                );
            }
        });
    });
}
