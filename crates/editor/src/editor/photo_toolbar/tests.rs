use super::*;
use crate::editor::{Editor, UiContext};

impl Editor {
    pub(in crate::editor) fn cropping(&self) -> bool {
        self.document.viewer.visit.crop.installation.is_active()
    }

    pub(in crate::editor) fn repairing(&self) -> bool {
        self.document.viewer.visit.repair.active()
    }

    pub(in crate::editor) fn finding_dust(&self) -> bool {
        self.document.viewer.visit.find_dust.is_active()
    }

    pub(in crate::editor) fn begin_crop(&mut self) {
        let status = self.status.handle();
        self.photo_toolbar().begin_crop(&status);
    }

    pub(in crate::editor) fn begin_repair(&mut self) {
        self.photo_toolbar().begin_repair();
    }

    pub(in crate::editor) fn begin_find_dust(&mut self, cx: &UiContext<'_, Self>) {
        let context = self.context(cx);
        self.photo_toolbar().begin_find_dust(&context);
    }

    pub(in crate::editor) fn apply_photo_action(
        &mut self,
        action: Action,
        cx: &UiContext<'_, Self>,
    ) {
        let context = self.context(cx);
        self.photo_toolbar().apply(action, &context);
    }
}

#[test]
fn the_toolbar_edits_and_replaces_visit_tools_without_a_workspace() {
    use crate::{
        application::Application,
        editor::{
            Activities, Document, correction, dialogs::Dialogs, history::Direction,
            source_sampling::SamplingInputs, spatial, status::Status, viewer::Viewer,
        },
        project::Photo,
        project_fixtures::ProjectFixture,
    };
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    let mut document = Document::default();
    let id = document
        .register_fixture(Photo::from_capture("one.dng".into()), [0, 0, 1800, 1200])
        .unwrap();
    document.project.set_dmin(Some([0.75; 3]));
    let sampling = SamplingInputs::for_document(&document, None);
    let editing = Editing::new(document).unwrap();
    let spatial = spatial::Service::new(&editing, sampling.access(), None);
    let correction = correction::State::default();
    let tools = tool::ToolHost::default();
    let measurements = measurement::Services::new(correction.handle(None), None, None);
    let mut viewer = Viewer::new(
        editing.writer(),
        Default::default(),
        None,
        correction.failures(),
        &tools,
        measurements.clone(),
    );
    viewer.reset(Some(id));
    let auto_crop = AutoCrop::new(
        viewer.handle(),
        editing.writer(),
        tools.handle(),
        spatial.handle(),
    );
    let repair_selection = repair::Selection::default();
    let detector = crate::inference::find_dust();
    let app = Application::new(|| {}, || {});
    let input = WorkspaceInput::default();
    let activities = Activities::new(input.clone());
    let dialogs = Dialogs::new(input.clone());
    let status = Status::default();
    let cx = Context::new(app.executor(), &activities, &dialogs, &status);
    let photo = viewer.view().handle();
    let before = photo.selected().unwrap().orientation;
    viewer.view().viewport_mut().zoom = Some(2.);
    let mut h = Harness::builder()
        .with_size(egui::vec2(500., 80.))
        .build_ui_state(
            |ui, viewer: &mut Viewer| {
                if ui.ctx().cumulative_pass_nr() == 0 {
                    ui::configure_fonts(ui.ctx());
                    ui.ctx().request_repaint();
                    return;
                }
                let mut toolbar = PhotoToolbar {
                    visit: &mut viewer.visit,
                    editing: &editing,
                    auto_crop: &auto_crop,
                    repair_selection: &repair_selection,
                    measurements: &measurements,
                    detector: &detector,
                    renderer: None,
                    input: &input,
                };
                if let Some(action) = toolbar.show(ui, Layout::Full, &cx) {
                    toolbar.apply(action, &cx);
                }
            },
            viewer,
        );
    h.run_steps(3);
    h.get_by_label("Turn right").click();
    h.run_steps(2);
    assert_ne!(photo.selected().unwrap().orientation, before);
    assert_eq!(h.state().view().viewport().zoom, None);
    assert_eq!(editing.label(Direction::Undo), Some("Photo orientation"));

    photo.set_source(true);
    h.get_by_label("Crop & straighten").click();
    h.run_steps(2);
    let crop = h.state().visit.crop.installation.clone();
    assert!(crop.is_active());
    assert!(h.get_by_label("Turn right").accesskit_node().is_disabled());

    // Failed admission must leave the preceding tool and inspection intact.
    h.get_by_label("Find dust").click();
    h.run_steps(2);
    assert_eq!(status.get(), "Missing camera evaluation services");
    assert!(crop.is_active() && photo.showing_source());

    h.get_by_label("Repair").click();
    h.run_steps(2);
    assert!(!crop.is_active() && h.state().visit.repair.active());
    assert!(!photo.showing_source());
    h.get_by_label("Repair").click();
    h.run_steps(2);
    assert!(!tools.occupied());
    editing.restore(Direction::Undo).unwrap();
    assert_eq!(photo.selected().unwrap().orientation, before);
}
