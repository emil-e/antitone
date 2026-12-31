//! The Photo inspector and its interactions for one visit.
use super::{adjustment_layers::Layers, context::Context, measurement::Visit, photo_grade, ui};
use std::rc::Rc;

pub(super) struct PhotoPanel {
    pub layers: Layers,
    measurements: Rc<Visit>,
    white_balance: Option<crate::application::Task<()>>,
}

impl PhotoPanel {
    pub(super) fn new(layers: Layers, measurements: Rc<Visit>) -> Self {
        Self {
            layers,
            measurements,
            white_balance: None,
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, pass: &ui::Pass<'_>) {
        self.layers.show(ui, pass);

        // A layer command can reserve input or change selection in this pass.
        if pass.input.is_blocked() {
            ui.disable();
        }
        if photo_grade::show(ui, pass, self.layers.selected()) {
            self.pick_white_balance(&pass.cx);
        }
    }

    fn pick_white_balance(&mut self, cx: &Context<'_>) {
        self.white_balance = self
            .measurements
            .clone()
            .start_layer(cx, self.layers.hold_selection());
        if self.white_balance.is_none() {
            cx.status_handle().set("Application stopped");
        }
    }

    #[cfg(test)]
    pub(super) fn white_balance_task(&self) -> Option<&crate::application::Task<()>> {
        self.white_balance.as_ref()
    }

    #[cfg(test)]
    pub(super) fn start_test_pick(&mut self, cx: &Context<'_>) {
        self.pick_white_balance(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application::{Application, test_support::with_application},
        capture::CaptureLoader,
        coverage::Coverage,
        editor::{
            Activities, Document, DocumentScope, GpuHandles,
            adjustment_layers::Target,
            correction,
            dialogs::Dialogs,
            editing::session::Editing,
            history::Direction::Undo,
            measurement,
            picking::Picker,
            status::Status,
            tests::fixture_gpu,
            tool::{Action, ToolHost},
            ui::{self, test_support::pointer},
            viewer::Browser,
            workspace_input::WorkspaceInput,
        },
        project::Photo,
        project_fixtures::ProjectFixture,
    };
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use std::cell::Cell;

    #[test]
    fn a_panel_built_before_source_and_gpu_setup_can_measure_without_a_loaded_preview() {
        let file = crate::raw_fixture::bayer_dng_with_rgb([7400, 8000, 8400]);
        let mut document = Document::default();
        document.import(&[file.path().to_owned()]).unwrap();
        document.project.set_dmin(Some([0.25; 3]));
        document.project.input.scan_mut().unwrap().illumination =
            crate::processing::Illumination::NarrowbandRgb {};
        let photo = document.project.photos[0].id;
        let mut scope = DocumentScope::from(document);
        scope.viewer.reset(Some(photo));
        let before = scope.accepted();
        let selected = scope.viewer.visit.panel.layers.selected().unwrap();

        let loader = CaptureLoader::new();
        let (device, queue) = fixture_gpu();
        scope.set_services(
            Some(crate::acquisition::Acquisition::new(
                loader.provider(None),
                scope.cache.clone(),
                None,
            )),
            Some(GpuHandles {
                evaluation: crate::evaluation::Context::new(device, Default::default()),
                queue: queue.clone(),
            }),
            None,
        );
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let dialogs = Dialogs::new(input);
        let status = Status::default();
        with_application((), |app| {
            let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);
            scope.viewer.visit.panel.pick_white_balance(&cx);
            assert!(scope.tools.occupied());
            scope
                .viewer
                .visit
                .picker
                .set_region(Some(Coverage::rectangle(crate::raw::Rect {
                    x: 16,
                    y: 16,
                    width: 32,
                    height: 32,
                })));
            scope.tools.handle().action(Action::Primary, &cx);
            assert!(!scope.tools.occupied());
            app.run_until(std::time::Duration::from_secs(10), |_| {
                scope
                    .viewer
                    .visit
                    .panel
                    .white_balance_task()
                    .unwrap()
                    .is_finished()
            });
        });
        assert!(scope.view().loaded().is_none());
        let result = scope.viewer.visit.panel.layers.selected().unwrap();
        assert_eq!(result.id, selected.id);
        assert_ne!(
            result.adjustment.grade.wb,
            selected.adjustment.grade.wb,
            "{}",
            status.get()
        );
        scope.editing.restore(Undo).unwrap().unwrap();
        assert_eq!(scope.accepted().project, before.project);
        loader.close();
    }

    #[test]
    fn standalone_panel_routes_layer_and_grade_gestures_and_holds_the_pick_target() {
        let mut document = Document::default();
        let photo = document
            .register(Photo::from_capture("photo.dng".into()))
            .unwrap();
        let editing = Editing::new(document).unwrap();
        let mut viewer = Browser::new(editing.writer(), Default::default(), None);
        viewer.reset(Some(photo));
        let host = ToolHost::default();
        let widgets = ui::Widgets::default();
        let picker = Rc::new(Picker::new(viewer.handle(), host.handle()));
        let correction = correction::State::default();
        let services = measurement::Services::new(correction.handle(None), None, None);
        let measurements = Rc::new(Visit {
            picker: picker.clone(),
            viewer: viewer.handle(),
            writer: editing.writer(),
            services,
            gate: Default::default(),
        });
        let layers = Layers::new(viewer.handle(), editing.writer(), host.handle());
        let panel = PhotoPanel::new(layers, measurements);
        let original = panel.layers.selected().unwrap();
        let mut app = Application::new(|| {}, || {});
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let dialogs = Dialogs::new(input.clone());
        let status = Status::default();
        let cx = Context::new(app.executor(), &activities, &dialogs, &status);
        let visible = Cell::new(true);
        let mut h = Harness::builder()
            .with_size(egui::vec2(340., 950.))
            .build_ui_state(
                |ui, panel: &mut PhotoPanel| {
                    if ui.ctx().cumulative_pass_nr() == 0 {
                        ui::configure_fonts(ui.ctx());
                        ui.ctx().request_repaint();
                        return;
                    }
                    let pass = widgets.pass(cx.clone(), &input);
                    if visible.get() {
                        ui::inspector_spacing(ui);
                        panel.show(ui, &pass);
                    }
                },
                panel,
            );

        h.get_by_label("Add global").click();
        h.step();
        h.step();
        let added = editing.accepted();
        let stack = added
            .project
            .photo(photo)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap();
        let id = stack.records()[1].id;

        // The same press must not resume when its widget returns or another
        // operation has already committed over the preview.
        for hide in [true, false] {
            let track = h.get_by_role_and_label(Role::Slider, "Exposure").rect();
            let start = track.center();
            let end = start + egui::vec2(track.width() * 0.2, 0.);
            h.input_mut().events.extend(pointer(start, true));
            h.step();
            h.hover_at(end);
            h.step();
            assert_ne!(editing.effective(), added.project);
            if hide {
                visible.set(false);
                h.step();
                assert_eq!(editing.effective(), added.project);
                visible.set(true);
            } else {
                let writer = editing.writer();
                let mut next = writer.edit("Another operation").unwrap();
                next.update(|project| project.grade.exposure = 0.7).unwrap();
                writer.commit(next).unwrap();
            }
            let accepted = editing.accepted();
            h.hover_at(start);
            h.step();
            assert!(!editing.busy());
            h.input_mut().events.extend(pointer(start, false));
            h.step();
            assert_eq!(editing.effective(), accepted.project);
            if !hide {
                assert_eq!(editing.label(Undo), Some("Another operation"));
                editing.restore(Undo).unwrap().unwrap();
            }
            assert_eq!(editing.accepted().project, added.project);
            h.step();
        }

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
            if hide_on_release {
                assert_eq!(editing.accepted().project, before.project);
                assert_eq!(editing.effective(), before.project);
            } else {
                assert_eq!(editing.accepted().project, preview);
            }
            assert!(!editing.busy());
            visible.set(true);
            h.step();
        };
        drag("Strength", false);
        let strength = editing.accepted();
        drag("Exposure", true);
        drag("Exposure", false);
        let graded = editing.accepted();
        let stack = graded
            .project
            .photo(photo)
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
