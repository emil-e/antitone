use super::*;

impl DocumentScope {
    pub(in crate::editor) fn dust_preview(
        &self,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        match self.visit.dust.interaction() {
            Some(interaction) => interaction.photograph(self),
            None => self.photograph(),
        }
    }

    pub(in crate::editor) fn clear_dust(&mut self) {
        self.visit.dust.cleanup.dismiss();
    }
}

impl Editor {
    pub(in crate::editor) fn dust_render_state(&self) -> &'static str {
        let Some(session) = self.dust_session() else {
            return "Repairs";
        };
        if self.document.source {
            return "Repairs hidden";
        }
        let Some(source) = self.document.visit.current_source else {
            return "Repairs pending";
        };
        let Ok(capture) = session.photograph(&self.document) else {
            return "Repairs pending";
        };
        let mut pending = session.searches.borrow().masks(source).next().is_some();
        for repair in &capture.repairs {
            match session.feedback.borrow().repair(&capture, repair) {
                RepairFeedback::Failed => return "Repair failed",
                RepairFeedback::Pending => pending = true,
                RepairFeedback::Ready => {}
            }
        }
        if pending {
            "Repairs pending"
        } else {
            "Repairs"
        }
    }

    pub(in crate::editor) fn set_dust_outlines(&mut self, value: bool) {
        self.dust_session().unwrap().edit.borrow_mut().show_masks = value;
    }

    pub(in crate::editor) fn finish_dust_cleanup(&mut self) {
        if self.dusting() {
            self.end_tool();
        }
    }

    pub(in crate::editor) fn begin_dust_mask(&mut self, target: Option<RepairId>) {
        if !self.dusting() {
            self.begin_dust_cleanup();
        }
        self.dust_session().unwrap().begin_dust_mask(self, target);
    }

    pub(in crate::editor) fn cancel_dust_mask(&mut self) {
        self.dust_session().unwrap().cancel_dust_mask();
    }

    pub(in crate::editor) fn commit_dust_mask(&mut self, cx: &UiContext<'_, Self>) {
        self.dust_session().unwrap().commit_dust_mask(self, cx);
    }

    pub(in crate::editor) fn begin_dust_stroke(&mut self) {
        self.dust_session().unwrap().begin_dust_stroke();
    }

    pub(in crate::editor) fn paint_dust_stroke(
        &mut self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
        erase: bool,
    ) {
        self.dust_session()
            .unwrap()
            .paint_dust_stroke(self, layout, point, erase);
    }

    pub(in crate::editor) fn select_dust_repair(&mut self, id: RepairId) {
        if let Some(session) = self.dust_session() {
            session.select_dust_repair(self, id);
        } else {
            let source = self
                .document
                .visit
                .current_source
                .expect("selected repair has a source");
            assert!(
                self.document
                    .accepted()
                    .dust_repairs(source)
                    .is_some_and(|set| set.repairs().iter().any(|repair| repair.id == id))
            );
            self.document.dust.selected.insert(source, id);
        }
    }

    pub(in crate::editor) fn delete_selected_dust_repair(&mut self) {
        self.dust_session()
            .unwrap()
            .delete_selected_dust_repair(self);
    }

    pub(in crate::editor) fn dust_repair_at(
        &self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> Option<RepairId> {
        self.dust_session()
            .expect("Dust fixture installed")
            .dust_repair_at(self, layout, point)
    }

    pub(in crate::editor) fn dust_canvas_cursor(
        &self,
        layout: crate::viewport::CanvasLayout,
        point: Option<egui::Pos2>,
        modifying: bool,
    ) -> egui::CursorIcon {
        self.dust_session()
            .expect("Dust fixture installed")
            .dust_canvas_cursor(self, layout, point, modifying)
    }

    pub(in crate::editor) fn dust_donor_regions(&self) -> Vec<DonorRegion> {
        self.dust_session()
            .expect("Dust fixture installed")
            .dust_donor_regions(self)
    }

    pub(in crate::editor) fn dust_donor_hit(
        &self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> Option<DonorRegion> {
        self.dust_session()
            .expect("Dust fixture installed")
            .dust_donor_hit(self, layout, point)
    }

    pub(in crate::editor) fn dust_donor_at(
        &self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> bool {
        self.dust_session()
            .expect("Dust fixture installed")
            .dust_donor_at(self, layout, point)
    }

    pub(in crate::editor) fn dust_donor_dragging(&self) -> bool {
        self.dust_session()
            .expect("Dust fixture installed")
            .dust_donor_dragging()
    }

    pub(in crate::editor) fn begin_dust_donor_drag(
        &mut self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) {
        self.dust_session()
            .unwrap()
            .begin_dust_donor_drag(self, layout, point);
    }

    pub(in crate::editor) fn drag_dust_donor(
        &mut self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) {
        self.dust_session()
            .unwrap()
            .drag_dust_donor(self, layout, point);
    }

    pub(in crate::editor) fn end_dust_donor_drag(&mut self) {
        self.dust_session().unwrap().end_dust_donor_drag(self);
    }
}
