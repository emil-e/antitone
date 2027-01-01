use crate::{
    application::Application,
    editor::{
        Activities, Document, NativePhoto, context::Context, correction, dialogs::Dialogs,
        editing::session::Editing, flat::FlatField, fullscreen, measurement, status::Status,
        tests::captured_fixture, tool::ToolHost, ui, viewer::Viewer,
        workspace_input::WorkspaceInput,
    },
    project::Photo,
    project_fixtures::ProjectFixture,
    rendering::OutputTarget,
};
use egui_kittest::{Harness, kittest::Queryable};

#[test]
fn controls_navigate_and_inspect_a_laid_out_photo_before_pixels_arrive() {
    let mut document = Document::default();
    let id = document
        .register_fixture(Photo::from_capture("one.dng".into()), [0, 0, 1800, 1200])
        .unwrap();
    document.project.set_dmin(Some([0.75; 3]));
    let key = document.source_key(id).unwrap();
    let editing = Editing::new(document).unwrap();
    let correction = correction::State::default();
    let tools = ToolHost::default();
    let mut viewer = Viewer::new(
        editing.writer(),
        Default::default(),
        None,
        correction.failures(),
        &tools,
        measurement::Services::new(correction.handle(None), None, None),
    );
    viewer.reset(Some(id));
    viewer.view().set_loaded(Some(NativePhoto {
        reference: None,
        capture: crate::source_recipe::LoadedSource::capture(captured_fixture()),
        key,
    }));
    let flat = FlatField::new(
        viewer.settings(),
        editing.writer(),
        tools.handle(),
        correction.publisher(),
    );
    let app = Application::new(|| {}, || {});
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input.clone());
    let status = Status::default();
    let cx = Context::new(app.executor(), &activities, &dialogs, &status);
    let mut h = Harness::builder()
        .with_size(egui::vec2(850., 500.))
        .build_ui_state(
            |ui, viewer: &mut Viewer| {
                if ui.ctx().cumulative_pass_nr() == 0 {
                    ui::configure_fonts(ui.ctx());
                    ui.ctx().request_repaint();
                    return;
                }
                let mut photo = viewer.visit.single_photo(&flat, &input);
                let controls = ui::ToolBar::VIEWER.show(ui, |ui| {
                    photo.controls(
                        ui,
                        fullscreen::Button {
                            active: false,
                            enabled: false,
                        },
                        None,
                        &editing.effective().input,
                        &correction.handle(None),
                        &cx,
                    )
                });
                photo.show(ui, controls.zoom, OutputTarget::Srgb.into(), &cx);
            },
            viewer,
        );
    h.run_steps(3);
    let frame = &h.state().visit.canvas_frame;
    assert!(frame.input_id.is_some() && frame.image.displayed.is_none());
    assert!(frame.layout.unwrap().0.scale < 1.);
    h.get_by_label("100%").click();
    h.run_steps(2);
    assert_eq!(h.state().view().viewport().zoom, Some(1.));
    h.get_by_label("View source").click();
    h.run_steps(2);
    assert!(h.state().view().showing_source());
    h.key_press(egui::Key::Z);
    h.run_steps(2);
    assert_eq!(h.state().view().viewport().zoom, None);
}
