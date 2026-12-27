//! Rendering controls and unfinished LUT preparation for one document.
use super::{editing::session::Writer, file_picker::FilePicker, treatments, ui};
use crate::rendering::preview::PreviewRenderer;
use std::sync::Arc;

mod target;
mod texture;

const CONTROL_LABEL: &str = "Rendering settings";

#[derive(Clone, Default)]
pub(super) struct Session {
    pub(super) renderer: Option<Arc<PreviewRenderer>>,
    pub(super) library: treatments::Library,
}

pub(super) struct RenderingPanel {
    pub(super) writer: Writer,
    pub(super) session: Session,
    pub(super) picker: Option<crate::application::Task<()>>,
    pub(super) preparation: std::rc::Rc<std::cell::RefCell<Option<treatments::Operation>>>,
    #[cfg(test)]
    pub(super) prepared: Option<treatments::PreparedObserver>,
}

impl RenderingPanel {
    pub(super) fn new(writer: Writer, session: Session) -> Self {
        if let Ok(document) = writer.reader().accepted()
            && let Some(lut) = &document.project.rendering.lut
        {
            session.library.remember(lut.clone());
        }
        Self {
            writer,
            session,
            picker: None,
            preparation: Default::default(),
            #[cfg(test)]
            prepared: None,
        }
    }

    pub(super) fn show(&mut self, ui: &mut egui::Ui, pass: &ui::Pass<'_>, picker: &mut FilePicker) {
        let Ok(project) = self.writer.reader().effective() else {
            return;
        };
        if pass.input.is_blocked() || pass.cx.has_modal() {
            ui.disable();
        }
        let lead = if project.input.capabilities().grain {
            self.film_texture_controls(ui, pass);
            ui::SectionLead::Following
        } else {
            ui::SectionLead::First
        };
        self.imported_lut_controls(ui, pass, lead, picker);
        self.reproduction_controls(ui, pass);
        self.preview_target_controls(ui, pass);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        application::test_support::with_application,
        colour_treatments::{Lut3D, LutAsset},
        editor::{
            Activities, Document, context::Context, dialogs::Dialogs, display::DisplayFixture,
            editing::session::Editing, history::Direction::Undo, status::Status,
            tests::fixture_gpu, workspace_input::WorkspaceInput,
        },
        rendering::OutputTarget,
    };
    use egui::accesskit::Role;
    use egui_kittest::{Harness, kittest::Queryable};
    use std::time::Duration;

    #[test]
    fn standalone_rendering_reuses_a_lut_across_documents_and_applies_it_without_repainting() {
        let (device, queue) = fixture_gpu();
        let session = Session {
            renderer: Some(DisplayFixture::for_device(device).renderer(queue)),
            library: Default::default(),
        };
        let asset = Arc::new(LutAsset::new(
            "Comparison".into(),
            Arc::new(Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4; 3]; 8]).unwrap()),
        ));
        {
            let mut first = Document::default();
            first.project.rendering.lut = Some(asset.clone());
            let editing = Editing::new(first).unwrap();
            let _panel = RenderingPanel::new(editing.writer(), session.clone());
        }

        let editing = Editing::new(Document::default()).unwrap();
        let input = WorkspaceInput::default();
        let activities = Activities::new(input.clone());
        let dialogs = Dialogs::new(input.clone());
        let status = Status::default();
        let widgets = ui::Widgets::default();
        let mut picker = FilePicker::new(input.clone());
        with_application((), |app| {
            let cx = Context::new(app.access().executor(), &activities, &dialogs, &status);
            let mut h = Harness::builder()
                .with_size(egui::vec2(340., 1100.))
                .build_ui_state(
                    |ui, panel: &mut RenderingPanel| {
                        if ui.ctx().cumulative_pass_nr() == 0 {
                            ui::configure_fonts(ui.ctx());
                            ui.ctx().request_repaint();
                            return;
                        }
                        ui::inspector_spacing(ui);
                        panel.show(ui, &widgets.pass(cx.clone(), &input), &mut picker);
                    },
                    RenderingPanel::new(editing.writer(), session),
                );

            h.get_by_role_and_label(Role::ComboBox, "Target").click();
            h.run();
            h.get_by_label("sRGB").click();
            h.run();
            assert_eq!(
                editing.accepted().project.rendering.display_target,
                OutputTarget::Srgb
            );

            h.get_by_role_and_label(Role::ComboBox, "LUT").click();
            h.run();
            h.get_by_label("Comparison").click();
            h.step();
            assert!(h.state().pending_lut().is_some());
            assert!(editing.accepted().project.rendering.lut.is_none());
            app.run_until(Duration::from_secs(15), |_| {
                h.state().pending_lut().is_none()
            });
            assert!(!dialogs.is_open());
            assert_eq!(editing.accepted().project.rendering.lut, Some(asset));
            assert_eq!(editing.label(Undo), Some("LUT"));
            editing.restore(Undo).unwrap().unwrap();
            assert!(editing.accepted().project.rendering.lut.is_none());
            assert_eq!(
                editing.accepted().project.rendering.display_target,
                OutputTarget::Srgb
            );
        });
    }
}
