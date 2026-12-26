//! The Photo inspector and its interactions for one visit.
use super::{
    adjustment_layers::Layers,
    context::Context,
    editing::{controls::Control, session::Writer},
    photo_grade,
    tool::Tools,
    viewer::PhotoHandle,
    white_balance::WhiteBalance,
    workspace_input::WorkspaceInput,
};

pub(super) struct PhotoPanel {
    pub layers: Layers,
    pub control: Control,
    white_balance: Option<crate::application::Task<()>>,
}

impl PhotoPanel {
    pub(super) fn new(photo: PhotoHandle, writer: Writer, tools: Tools) -> Self {
        Self {
            layers: Layers::new(photo, writer, tools),
            control: Control::default(),
            white_balance: None,
        }
    }

    pub(super) fn show(
        &mut self,
        ui: &mut egui::Ui,
        cx: &Context<'_>,
        input: &WorkspaceInput,
        balance: WhiteBalance,
    ) {
        self.layers.show(ui, cx, input, &mut self.control);

        // A layer command can reserve input or change selection in this pass.
        if input.is_blocked() {
            ui.disable();
        }
        let pick = photo_grade::show(
            ui,
            &mut self.control,
            self.layers.selected(),
            &cx.status_handle(),
        );
        if pick {
            self.pick_white_balance(cx, balance);
        }
    }

    pub(super) fn pick_white_balance(&mut self, cx: &Context<'_>, balance: WhiteBalance) {
        self.white_balance = balance.start_layer(cx, self.layers.hold_selection());
        if self.white_balance.is_none() {
            cx.status_handle().set("Application stopped");
        }
    }

    #[cfg(test)]
    pub(super) fn white_balance_task(&self) -> Option<&crate::application::Task<()>> {
        self.white_balance.as_ref()
    }

    pub(super) fn cancel_white_balance(&mut self) {
        self.white_balance = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application::Application,
        editor::{
            Activities, Document,
            adjustment_layers::Target,
            correction,
            dialogs::Dialogs,
            editing::session::Editing,
            history::Direction::Undo,
            picking::Picker,
            source,
            status::Status,
            tool::ToolHost,
            ui::{self, test_support::pointer},
            viewer::Browser,
        },
        project::Source,
    };
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use std::cell::Cell;

    #[test]
    fn standalone_panel_routes_layer_and_grade_gestures_and_holds_the_pick_target() {
        let mut document = Document::default();
        let photo = document.register(Source::new("photo.dng".into())).unwrap();
        let editing = Editing::new(document).unwrap();
        let mut viewer = Browser::new(editing.reader(), Default::default(), None);
        viewer.reset(Some(photo));
        let host = ToolHost::default();
        let panel = PhotoPanel::new(viewer.handle(), editing.writer(), host.handle());
        let original = panel.layers.selected().unwrap();
        let mut app = Application::new(|| {}, || {});
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let dialogs = Dialogs::new(input.clone());
        let status = Status::default();
        let cx = Context::new(app.executor(), &activities, &dialogs, &status);
        let visible = Cell::new(true);
        let picker = std::rc::Rc::new(Picker::new(viewer.handle(), host.handle()));
        let correction = correction::State::default();
        let mut h = Harness::builder()
            .with_size(egui::vec2(340., 950.))
            .build_ui_state(
                |ui, panel: &mut PhotoPanel| {
                    if ui.ctx().cumulative_pass_nr() == 0 {
                        ui::configure_fonts(ui.ctx());
                        ui.ctx().request_repaint();
                        return;
                    }
                    panel.control.begin_pass(ui.input(ui::control_interrupted));
                    if visible.get() {
                        ui::inspector_spacing(ui);
                        let balance = WhiteBalance {
                            picker: picker.clone(),
                            viewer: viewer.handle(),
                            source: source::Capture::new(
                                viewer.handle(),
                                editing.reader(),
                                None,
                                correction.handle(None),
                            ),
                            writer: editing.writer(),
                            gpu: None,
                            gate: None,
                        };
                        panel.show(ui, &cx, &input, balance);
                    }
                    let released = ui.input(|input| input.pointer.primary_released());
                    panel
                        .control
                        .end_pass(released, &editing.writer(), &status.handle());
                },
                panel,
            );

        h.get_by_label("Add global").click();
        h.step();
        h.step();
        let added = editing.accepted();
        let stack = added
            .project
            .source(photo)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap();
        let id = stack.records()[1].id;
        let mut drag = |label: &str, hide_on_release: bool| {
            let track = h.get_by_role_and_label(Role::Slider, label).rect();
            let start = track.center();
            let end = start + egui::vec2(track.width() * 0.2, 0.);
            let before = editing.accepted();
            h.input_mut().events.extend(pointer(start, true));
            h.step();
            h.hover_at(end);
            h.step();
            let preview = editing.effective();
            assert_ne!(preview, before.project);
            assert_eq!(editing.accepted().project, before.project);

            visible.set(!hide_on_release);
            h.input_mut().events.extend(pointer(end, false));
            h.step();
            assert_eq!(editing.accepted().project, preview);
            assert!(!editing.busy());
            visible.set(true);
            h.step();
        };
        drag("Strength", false);
        let strength = editing.accepted();
        drag("Exposure", true);
        let graded = editing.accepted();
        let stack = graded
            .project
            .source(photo)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap();
        assert_eq!(
            stack.get(original.id).unwrap().adjustment,
            original.adjustment
        );
        let changed = stack.get(id).unwrap().adjustment;
        assert!(changed.strength > 0. && changed.strength < 1.);
        assert!(changed.grade.exposure > 0.);

        h.get_by_label("Pick neutral for white balance").click();
        h.step();
        assert_eq!(picker.display(), Some(crate::editor::white_balance::LAYER));
        h.get_by_label("Global").click();
        h.step();
        assert_eq!(h.state().layers.target(), Target::Layer(id));
        host.end();
        app.drive();
        assert!(!host.occupied());
        h.run_steps(40); // A double-click would start renaming.
        h.get_by_label("Global").click();
        h.step();
        assert_eq!(h.state().layers.target(), Target::Layer(original.id));
        editing.restore(Undo).unwrap().unwrap();
        assert_eq!(editing.accepted().project, strength.project);
        editing.restore(Undo).unwrap().unwrap();
        assert_eq!(editing.accepted().project, added.project);
    }
}
