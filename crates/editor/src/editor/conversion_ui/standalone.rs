use super::*;
use crate::{
    application::Application,
    editor::{
        Activities, Document, DocumentScope, context::Context, dialogs::Dialogs,
        history::Direction, status::Status, workspace_input::WorkspaceInput,
    },
    project::Photo,
};
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

#[test]
fn negative_edits_only_when_enabled_and_picks_from_each_presented_visit() {
    let mut document = Document::default();
    let id = document
        .register(Photo::from_capture("unavailable.dng".into()))
        .unwrap();
    let mut scope = DocumentScope::from(document);
    scope.viewer.reset(Some(id));
    let before = scope.view().handle();
    let app = Application::new(|| {}, || {});
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input.clone());
    let status = Status::default();
    let widgets = ui::Widgets::default();
    let mut picker = crate::editor::file_picker::FilePicker::new(input.clone());
    let cx = Context::new(app.executor(), &activities, &dialogs, &status);
    let mut h = Harness::builder()
        .with_size(egui::vec2(350., 1500.))
        .build_ui_state(
            |ui, scope: &mut DocumentScope| {
                if ui.ctx().cumulative_pass_nr() == 0 {
                    ui::configure_fonts(ui.ctx());
                    ui.ctx().request_repaint();
                    return;
                }
                ui::inspector_spacing(ui);
                scope.negative.show(
                    ui,
                    &widgets.pass(cx.clone(), &input),
                    &mut scope.viewer.visit.conversion,
                    &mut picker,
                );
            },
            scope,
        );

    h.run();
    assert!(h.query_by_label("Digital").is_none());
    let block = input.block();
    h.step();
    let bw = h.get_by_role_and_label(Role::RadioButton, "B&W");
    assert!(bw.accesskit_node().is_disabled());
    bw.click();
    h.run();
    assert!(
        h.state()
            .editing
            .accepted()
            .project
            .input
            .is_colour_negative()
    );
    assert_eq!(h.state().editing.label(Direction::Undo), None);
    drop(block);
    h.step();
    h.get_by_role_and_label(Role::RadioButton, "B&W").click();
    h.run();
    assert!(
        h.state()
            .editing
            .accepted()
            .project
            .input
            .is_black_and_white()
    );
    assert_eq!(
        h.state().editing.label(Direction::Undo),
        Some("Film material")
    );

    for _ in 0..2 {
        h.get_by_label("Pick Dmin (film base)").click();
        h.run();
        assert_eq!(
            h.state().viewer.visit.picker.display(),
            Some(negative::calibration::DMIN)
        );
        h.state_mut().viewer.reset(Some(id));
        assert!(!h.state().tools.occupied());
        h.run();
    }
    assert!(!before.is_live());
}
