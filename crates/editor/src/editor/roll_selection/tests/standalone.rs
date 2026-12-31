use crate::{
    application::Application,
    capture::PixelCache,
    editor::{
        Activities, Document,
        canvas::preview::Display,
        context::Context,
        correction,
        dialogs::Dialogs,
        editing::session::Editing,
        files,
        filmstrip::{Filmstrip, Options},
        lightbox::Lightbox,
        measurement,
        roll_order::RollOrder,
        roll_panel,
        status::Status,
        thumbnails::{Thumbnails, View},
        ui,
        viewer::Viewer,
        workspace_input::WorkspaceInput,
    },
    project::Photo,
};
use egui_kittest::{Harness, kittest::Queryable};
use std::sync::Arc;

#[test]
fn filmstrip_and_lightbox_browse_the_same_reordered_roll_without_a_workspace() {
    let mut document = Document::default();
    let [a, b, c] = ["c.dng", "b.dng", "a.dng"]
        .map(|name| document.register(Photo::from_capture(name.into())).unwrap());
    let editing = Editing::new(document).unwrap();
    let correction = correction::State::default();
    let mut viewer = Viewer::new(
        editing.writer(),
        Default::default(),
        None,
        correction.failures(),
        &Default::default(),
        measurement::Services::new(correction.handle(None), None, None),
    );
    let files = files::State::default();
    let mut strip = Filmstrip::default();
    let mut order = RollOrder::new(
        editing.writer(),
        Arc::new(PixelCache::new(0)),
        files.departure(),
    );
    let images = Thumbnails::new(editing.reader(), Default::default());
    let display = Display::default();
    let app = Application::new(|| {}, || {});
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input.clone());
    let status = Status::default();
    let cx = Context::new(app.executor(), &activities, &dialogs, &status);
    viewer.reset(Some(a));
    let first = viewer.view().handle();
    let show_toolbar = std::cell::Cell::new(false);
    let remove = std::cell::Cell::new(false);
    let show_grid = std::cell::Cell::new(false);
    let mut grid = Lightbox::default();
    grid.enter();
    let mut h = Harness::builder()
        .with_size(egui::vec2(900., 650.))
        .build_ui_state(
            |ui, viewer: &mut Viewer| {
                if ui.ctx().cumulative_pass_nr() == 0 {
                    ui::configure_fonts(ui.ctx());
                    ui.ctx().request_repaint();
                    return;
                }
                if show_toolbar.get() {
                    let toolbar = roll_panel::toolbar(ui, false, order.available(&cx));
                    if let Some(sort) = toolbar.sort {
                        order.sort(sort, &cx);
                    }
                    return;
                }
                let mut thumbnails = images.pass(
                    Default::default(),
                    &display,
                    View {
                        active: viewer.selection().active(),
                        viewing: viewer.view().viewing(),
                        correction: correction.handle(None),
                    },
                    ui.ctx(),
                    cx.executor(),
                );
                if show_grid.get() {
                    grid.show(ui, viewer, &mut thumbnails, &input, &cx);
                    return;
                }
                let response = strip.show(
                    ui,
                    viewer,
                    &mut thumbnails,
                    &input,
                    &cx,
                    Options {
                        layout: ui::ContactSheetLayout::new(120., false),
                        order: &order,
                        can_remove: !editing.busy(),
                        preview: &Default::default(),
                    },
                );
                if response.remove {
                    remove.set(true);
                }
            },
            viewer,
        );
    h.run_steps(3);
    h.get_by_label("b.dng")
        .click_modifiers(egui::Modifiers::COMMAND);
    h.step();
    assert!(first.is_live());
    assert_eq!(h.state().selection().ids(), &[a, b]);
    assert!(!remove.get());
    h.key_press(egui::Key::Delete);
    h.run_steps(2);
    assert!(remove.get());
    assert_eq!(editing.accepted().project.photos.len(), 3);

    show_toolbar.set(true);
    h.run_steps(3);
    h.get_by_label("Sort photos").click();
    h.run_steps(3);
    h.get_by_label("A to Z").click();
    h.run_steps(3);
    assert_eq!(
        editing.accepted().project.photo_ids().collect::<Vec<_>>(),
        [c, b, a]
    );
    assert!(first.is_live());
    show_toolbar.set(false);
    h.run_steps(3);
    h.get_by_label("b.dng").click();
    h.run_steps(2);
    assert_eq!(h.state().selection().active(), Some(b));
    assert!(!first.is_live());
    h.key_press(egui::Key::ArrowLeft);
    h.run_steps(2);
    assert_eq!(h.state().view().id(), Some(c));
    assert_eq!(h.state().selection().ids(), &[c]);

    let visit = h.state().view().handle();
    show_grid.set(true);
    h.run_steps(3);
    assert!(visit.is_live());
    // The grid has two columns: Down from the first tile selects the third.
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(3);
    assert_eq!(h.state().selection().active(), Some(a));
    assert!(!visit.is_live());
    let last = h.state().view().handle();
    h.get_by_label("a.dng")
        .click_modifiers(egui::Modifiers::SHIFT);
    h.run_steps(2);
    assert_eq!(h.state().selection().ids(), &[c, b, a]);
    assert!(last.is_live());

    show_grid.set(false);
    h.run_steps(3);
    h.get_by_label("b.dng").click();
    h.run_steps(2);
    assert_eq!(h.state().selection().ids(), &[c, b, a]);
    assert_eq!(h.state().view().id(), Some(b));
    assert!(!last.is_live());
}
