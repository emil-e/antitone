//! A Layers panel and a mask canvas sharing a photograph, without a workspace.
use super::{Layers, Target};
use crate::{
    adjustment_layers::AdjustmentLayerCoverage,
    application::test_support::with_application,
    canvas::Canvas,
    editor::{
        Activities, Document, canvas,
        context::Context,
        dialogs::Dialogs,
        editing::{controls::Control, session::Editing},
        history::Direction::Undo,
        kittest_tests::offscreen_renderer,
        status::Status,
        tests::fixture_gpu,
        tool::ToolHost,
        ui::{self, test_support::pointer},
        viewer::Browser,
        workspace_input::WorkspaceInput,
    },
    photographic::stages::look::Looks,
    project::{AdjustmentLayers, SourceId},
    project_fixtures::ProjectFixture,
    rendering::{OutputTarget, preview::PreviewRenderer},
    source::SourceLoader,
};
use egui_kittest::{Harness, kittest::Queryable};
use std::{sync::Arc, time::Duration};

struct Surface {
    layers: Layers,
    control: Control,
    paint: Option<canvas::Paint>,
}

fn stack(document: &Document, photo: SourceId) -> &AdjustmentLayers {
    document
        .project
        .source(photo)
        .unwrap()
        .adjustment_layers
        .as_ref()
        .unwrap()
}

fn hold_drag(h: &mut Harness<'_, Surface>, start: egui::Pos2, end: egui::Pos2) {
    pointer_button(h, start, true);
    h.hover_at(end);
    h.step();
}

fn pointer_button(h: &mut Harness<'_, Surface>, point: egui::Pos2, pressed: bool) {
    h.input_mut().events.extend(pointer(point, pressed));
    h.step();
}

#[test]
fn the_layer_list_hosts_a_gradient_and_refinement_preserves_an_intervening_grade() {
    let file = crate::raw_fixture::bayer_dng_with_as_shot_samples([1; 3], |_, _| [12000; 3]);
    let mut document = Document::default();
    document.import(&[file.path().to_owned()]).unwrap();
    document.project.set_dmin(Some([48000. / 65535.; 3]));
    let photo = document.project.sources[0].id;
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
    let host = ToolHost::default();
    let tools = host.handle();
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let mut dialogs = Dialogs::new(input.clone());
    let status = Status::default();

    with_application((), |app| {
        let executor = app.access().executor();
        let cx = Context::new(executor.clone(), &activities, &dialogs, &status);
        viewer
            .select(photo, &executor, |result| {
                result.unwrap();
            })
            .unwrap();
        app.run_until(Duration::from_secs(30), |_| {
            !viewer.loading() && !viewer.preview().preparing_proxy()
        });

        let surface = Surface {
            layers: Layers::new(viewer.handle(), editing.writer(), tools.clone()),
            control: Control::default(),
            paint: None,
        };

        let mut h = Harness::builder()
            .with_size(egui::vec2(840., 480.))
            .renderer(offscreen_renderer(device, queue))
            .build_ui_state(
                |ui, surface: &mut Surface| {
                    if ui.ctx().cumulative_pass_nr() == 0 {
                        ui::configure_fonts(ui.ctx());
                        ui.ctx().request_repaint();
                        return;
                    }
                    let (interrupted, released) = ui.input(|input| {
                        (
                            ui::control_interrupted(input),
                            input.pointer.primary_released(),
                        )
                    });
                    surface.control.begin_pass(interrupted);
                    egui::Panel::right("layers")
                        .exact_size(320.)
                        .show(ui, |ui| {
                            ui::inspector_spacing(ui);
                            surface.layers.show(ui, &cx, &input, &mut surface.control);
                        });
                    surface
                        .control
                        .end_pass(released, &editing.writer(), &cx.status_handle());
                    let (_, response) =
                        ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
                    let mut canvas = Canvas::new(ui, &response, None, OutputTarget::Srgb);
                    surface.paint = tools.canvas(&mut canvas, &cx);
                    dialogs.paint(ui.ctx(), false);
                },
                surface,
            );

        h.get_by_label("Add global").click();
        h.step();
        let globals = editing.accepted();
        let rows = stack(&globals, photo).records();
        assert_eq!(rows.len(), 2);
        let global = &rows[1];
        assert_eq!(h.state().layers.target(), Target::Layer(global.id));

        h.get_by_label("Add linear").click();
        h.step();
        let layout = h
            .state()
            .paint
            .as_ref()
            .expect("the list installed a canvas tool")
            .layout;
        let source = |pos| layout.composition.frame_to_source(layout.frame_point(pos));
        let full = layout.image.center() - egui::vec2(80., 0.);
        let fade = layout.image.center() + egui::vec2(80., 0.);
        hold_drag(&mut h, full, fade);
        assert_eq!(editing.accepted().project, globals.project);
        pointer_button(&mut h, fade, false);
        let gradient = h.state().layers.mask_target().unwrap();
        assert_eq!(h.state().layers.target(), Target::Layer(gradient));
        let adjustment = || {
            stack(&editing.accepted(), photo)
                .get(gradient)
                .unwrap()
                .adjustment
        };
        let original = adjustment();
        assert_eq!(
            original.mask,
            AdjustmentLayerCoverage::Linear {
                start: source(fade),
                end: source(full),
            }
        );

        let moved = full + egui::vec2(0., 64.);
        hold_drag(&mut h, full, moved);
        assert_eq!(adjustment(), original);

        // A separate writer edits the same layer while the canvas owns only geometry.
        let writer = editing.writer();
        let mut grade = writer.edit_photo("Exposure", viewer.edit_target()).unwrap();
        grade
            .try_update(|project| {
                project
                    .source_mut(photo)?
                    .adjustment_layers
                    .as_mut()
                    .unwrap()
                    .edit(gradient, |layer| layer.grade.exposure = 0.75)
            })
            .unwrap();
        writer.commit(grade).unwrap();
        let graded = editing.accepted();
        assert_eq!(adjustment().mask, original.mask);
        let mut expected = original;
        expected.grade.exposure = 0.75;
        expected.mask = AdjustmentLayerCoverage::Linear {
            start: source(fade),
            end: source(moved),
        };
        h.step();
        app.run_until(Duration::from_secs(30), |_| {
            !viewer.preview().fallback.pending()
        });
        h.step();
        h.render().unwrap();
        let paint = h.state().paint.as_ref().unwrap();
        let painted = paint.displayed.as_ref().unwrap().view();
        assert_eq!(
            painted.capture().recipe().unwrap().grade.layers().last(),
            Some(&expected)
        );
        assert_eq!(editing.accepted().project, graded.project);

        pointer_button(&mut h, moved, false);
        assert_eq!(adjustment(), expected);
        assert!(editing.restore(Undo).unwrap().is_some());
        assert_eq!(editing.accepted().project, graded.project);
        assert_eq!(editing.label(Undo), Some("Exposure"));

        h.get_by_label(&global.name).click();
        h.step();
        assert_eq!(h.state().layers.target(), Target::Layer(global.id));
        assert!(!host.occupied());
        h.key_press(egui::Key::Delete);
        h.run();
        assert!(input.is_blocked());
        h.get_by_label("Delete layer").click();
        h.step();
        app.run_until(Duration::from_secs(5), |_| {
            stack(&editing.accepted(), photo).get(global.id).is_none()
        });
        assert!(!input.is_blocked());
        assert_eq!(h.state().layers.target(), Target::Layer(gradient));
        assert!(editing.restore(Undo).unwrap().is_some());
        assert_eq!(editing.accepted().project, graded.project);

        // A retained panel and a live host cannot carry the first visit's
        // interaction into a later visit to the same photograph.
        h.get_by_label("Add radial").click();
        h.step();
        assert!(host.occupied());
        let selection = h.state().layers.hold_selection();
        assert_eq!(selection.target(), Target::Layer(gradient));
        viewer.reset(Some(photo));
        assert_eq!(selection.target(), Target::None);
        h.step();
        assert!(!host.occupied());
        assert_eq!(editing.accepted().project, graded.project);
    });
    loader.close();
}
