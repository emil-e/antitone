use super::*;

impl Editor {
    pub(in crate::editor) fn mask_edit(&self) -> Option<Rc<RefCell<MaskEdit>>> {
        self.document.visit.adjustment_layers.masks.active()
    }

    pub(in crate::editor) fn mask_creation(&self) -> Option<Rc<RefCell<MaskEdit>>> {
        self.mask_edit().filter(|edit| edit.borrow().creating())
    }

    pub(in crate::editor) fn creating_mask(&self) -> bool {
        self.mask_edit()
            .is_some_and(|edit| edit.borrow().creating())
    }

    pub(in crate::editor) fn masking(&self) -> bool {
        self.mask_edit().is_some()
    }

    pub(in crate::editor) fn mask_dragging(&self) -> bool {
        self.mask_edit()
            .is_some_and(|edit| edit.borrow().dragging())
    }

    pub(in crate::editor) fn mask_target(&self) -> Option<AdjustmentLayerId> {
        self.document.visit.adjustment_layers.masks.target()
    }

    pub(in crate::editor) fn selected_mask(&self) -> Option<AdjustmentLayer> {
        selected_mask(&self.document.visit.adjustment_layers.stack)
    }

    pub(in crate::editor) fn begin_linear_mask(&mut self, id: Option<AdjustmentLayerId>) {
        self.begin_layer_mask(Kind::Linear, id);
    }

    pub(in crate::editor) fn begin_radial_mask(&mut self, id: Option<AdjustmentLayerId>) {
        self.begin_layer_mask(Kind::Radial, id);
    }

    pub(in crate::editor) fn cancel_mask(&mut self) {
        self.document.visit.adjustment_layers.masks.cancel();
    }

    pub(in crate::editor) fn finish_mask(&mut self, accept: bool) {
        if !accept {
            self.cancel_mask();
        } else if let Some(edit) = self.mask_edit() {
            hosted::finish(
                &edit,
                &self.document.visit.adjustment_layers.stack,
                &self.document.visit.adjustment_layers.masks.installation,
                &self.status.handle(),
            );
        }
    }

    pub(in crate::editor) fn mask_preview_source(&self) -> Option<Source> {
        if self.inspector_tab != crate::editor::ui::InspectorTab::Photo {
            return None;
        }
        let project = self.document.project_snapshot();
        let source = project.source(self.document.viewer.id()?).ok()?;
        self.mask_edit()?.borrow().preview_source(source)
    }

    pub(in crate::editor) fn test_mask_preview(&mut self, mask: AdjustmentLayerCoverage) {
        let active = self.mask_edit().expect("active mask tool");
        let composition = Composition::with_crop(
            self.document.viewer.area().expect("source area"),
            self.document.accepted().project.input.scan_orientation(),
            self.photo_orientation(),
            self.photo_crop(),
        )
        .unwrap();
        let layout = Viewport::default().layout_composition(
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.)),
            composition,
            1.,
        );
        let original = self.selected_mask().map(|layer| layer.mask);
        let mut edit = active.borrow_mut();
        edit.begin_drag(layout, layout.image.center(), original);
        edit.propose(mask);
    }

    pub(in crate::editor) fn mask_preview_geometry(&self) -> Option<AdjustmentLayerCoverage> {
        self.mask_edit()?.borrow().gesture.as_ref()?.mask
    }

    pub(in crate::editor) fn paint_mask(&self, ui: &egui::Ui, layout: CanvasLayout) {
        if self.document.viewer.showing_source()
            || self.inspector_tab != crate::editor::ui::InspectorTab::Photo
        {
            return;
        }
        if let Some(edit) = self.mask_edit() {
            edit.borrow().paint(
                ui,
                layout,
                self.selected_mask(),
                self.document.visit.adjustment_layers.show_coverage(),
            );
        }
    }
}
