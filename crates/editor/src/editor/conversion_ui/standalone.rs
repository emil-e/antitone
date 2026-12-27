use super::*;
use crate::{
    application::Application,
    editor::{
        Activities, Document, DocumentScope, context::Context, dialogs::Dialogs,
        history::Direction, status::Status, workspace_input::WorkspaceInput,
    },
    project::Source,
};
use egui::accesskit::Role;
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};

#[test]
fn the_panel_follows_visits_and_confirmation_redevelops_without_another_pass() {
    let mut document = Document::default();
    let id = document
        .register(Source::new("unavailable.dng".into()))
        .unwrap();
    document.project.input.film_baseline_mut().unwrap().exposure = 0.25;
    let scope = DocumentScope::from(document);
    scope.reset_view(Some(id));
    let before = scope.view().handle();
    let mut app = Application::new(|| {}, || {});
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let mut dialogs = Dialogs::new(input.clone());
    let status = Status::default();
    let widgets = ui::Widgets::default();
    let mut picker = crate::editor::file_picker::FilePicker::new(input.clone());
    let cx = Context::new(app.executor(), &activities, &dialogs, &status);
    let mut h = Harness::builder()
        .with_size(egui::vec2(350., 1500.))
        .build_ui_state(
            |ui, panel: &mut InterpretationPanel| {
                if ui.ctx().cumulative_pass_nr() == 0 {
                    ui::configure_fonts(ui.ctx());
                    ui.ctx().request_repaint();
                    return;
                }
                ui::inspector_spacing(ui);
                panel.show(ui, &widgets.pass(cx.clone(), &input), &mut picker);
            },
            scope.interpretation,
        );

    let block = input.block();
    h.step();
    let bw = h.get_by_role_and_label(Role::RadioButton, "B&W");
    assert!(bw.accesskit_node().is_disabled());
    bw.click();
    h.run();
    assert!(scope.editing.accepted().project.input.is_colour_negative());
    assert_eq!(scope.editing.label(Direction::Undo), None);
    drop(block);
    h.step();
    h.get_by_role_and_label(Role::RadioButton, "B&W").click();
    h.run();
    assert!(scope.editing.accepted().project.input.is_black_and_white());
    assert_eq!(scope.editing.label(Direction::Undo), Some("Film material"));

    for _ in 0..2 {
        h.get_by_label("Pick Dmin (film base)").click();
        h.run();
        assert_eq!(
            scope.photos.visit.borrow().picker.display(),
            Some(negative::calibration::DMIN)
        );
        scope.photos.reset(Some(id));
        assert!(!scope.photos.tools.occupied());
        h.run();
    }
    assert!(!before.is_live());
    let visit = scope.photos.visit.borrow().view.handle();
    h.get_by_role_and_label(Role::RadioButton, "Digital")
        .click();
    h.run();
    assert!(dialogs.is_open());
    assert!(scope.editing.accepted().project.input.is_negative());
    assert!(visit.is_live());
    dialogs.answer_for_test("Switch stage");
    app.drive();
    assert!(!visit.is_live());
    assert_eq!(scope.photos.visit.borrow().view.id(), Some(id));
    assert_eq!(
        scope.editing.accepted().project.input,
        InputSettings::Digital {}
    );
    assert_eq!(scope.editing.label(Direction::Undo), Some("Input stage"));
    h.run();
    assert!(h.query_by_label("Pick Dmin (film base)").is_none());
    h.get_by_role_and_label(Role::RadioButton, "Film negative")
        .click();
    h.run();
    assert!(scope.editing.accepted().project.input.is_negative());
    assert!(h.query_by_label("Pick Dmin (film base)").is_some());
}
