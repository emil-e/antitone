use super::*;

impl<T: ?Sized + tool::Surface> ManualRepair<T> {
    fn interaction(&self) -> Option<Rc<Interaction>> {
        if !self.active() {
            return None;
        }
        self.fixture.upgrade()
    }

    pub(in crate::editor) fn brush_size(&self) -> &Cell<u32> {
        self.brush.as_deref().expect("installed repair brush")
    }
}

impl Editor {
    pub(super) fn repair_session(&self) -> Option<Rc<Interaction>> {
        self.document.visit.repair.interaction()
    }

    pub(in crate::editor) fn repair_outlines(&self) -> bool {
        self.repair_session()
            .is_some_and(|session| session.edit.borrow().show_masks)
    }

    pub(in crate::editor) fn repairs_mut(&mut self, source: SourceId) -> RefMut<'_, RepairSet> {
        RefMut::map(self.document.fixture(), |document| {
            &mut document
                .project
                .source_mut(source)
                .expect("accepted source")
                .repairs
        })
    }

    pub(super) fn reset_repairs(&mut self, source: SourceId) {
        assert_eq!(self.document.view().id(), Some(source));
        if let Some(session) = self.repair_session() {
            session.reset().unwrap();
        } else {
            Photo {
                id: source,
                target: self.document.view().edit_target(),
                writer: self.document.editing.writer(),
                selection: self.document.repair_selection.clone(),
            }
            .reset()
            .unwrap();
        }
    }

    pub(in crate::editor) fn selected_repair(&self) -> Option<RepairId> {
        self.document
            .repair_selection
            .get(&self.document.accepted(), self.document.view().id()?)
    }

    pub(super) fn effective_repairs(&self, source: SourceId) -> Vec<Repair> {
        let document = self.document.accepted();
        let Ok(source) = document.project.source(source) else {
            return Vec::new();
        };
        let mut repairs = source.repairs.repairs().to_vec();
        if self.document.view().id() == Some(source.id)
            && let Some(session) = self.repair_session()
        {
            session.edit.borrow().apply_repairs(&mut repairs);
        }
        repairs
    }

    pub(super) fn effective_repair(&self, source: SourceId, id: RepairId) -> Option<Repair> {
        self.effective_repairs(source)
            .into_iter()
            .find(|repair| repair.id == id)
    }

    pub(in crate::editor) fn repair_signature(&self) -> Option<Signature> {
        self.neutral_source_signature().ok()
    }

    pub(in crate::editor) fn pending_repair_strokes(&self) -> Vec<PendingStroke> {
        self.repair_session().map_or_else(Vec::new, |session| {
            session
                .searches
                .borrow()
                .pending()
                .map(|pending| (*pending.stroke).clone())
                .collect()
        })
    }

    pub(in crate::editor) fn donor_search_pending(&self) -> bool {
        self.repair_session()
            .is_some_and(|session| !session.searches.borrow().is_empty())
    }
}

impl DocumentScope {
    pub(in crate::editor) fn repair_preview(
        &self,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        match self.visit.repair.interaction() {
            Some(interaction) => interaction.photograph(),
            None => self.photograph(),
        }
    }

    pub(in crate::editor) fn dismiss_repair(&mut self) {
        self.visit.repair.installation.dismiss();
    }
}

impl Editor {
    pub(in crate::editor) fn repair_render_state(&self) -> &'static str {
        let Some(session) = self.repair_session() else {
            return "Repairs";
        };
        if self.document.view().showing_source() {
            return "Repairs hidden";
        }
        let Ok(capture) = session.photograph() else {
            return "Repairs pending";
        };
        let mut pending = session.searches.borrow().masks().next().is_some();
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

    pub(in crate::editor) fn set_repair_outlines(&mut self, value: bool) {
        self.repair_session().unwrap().edit.borrow_mut().show_masks = value;
    }

    pub(in crate::editor) fn finish_repair(&mut self) {
        if self.repairing() {
            self.end_tool();
        }
    }

    pub(in crate::editor) fn begin_repair_mask(&mut self, target: Option<RepairId>) {
        if !self.repairing() {
            self.begin_repair();
        }
        self.repair_session()
            .unwrap()
            .begin_mask(target, &self.status.handle());
    }

    pub(in crate::editor) fn cancel_repair_mask(&mut self) {
        self.repair_session().unwrap().cancel_mask();
    }

    pub(in crate::editor) fn commit_repair_mask(&mut self, cx: &UiContext<'_, Self>) {
        self.repair_session()
            .unwrap()
            .commit_mask(&self.context(cx));
    }

    pub(in crate::editor) fn begin_repair_stroke(&mut self) {
        self.repair_session().unwrap().begin_stroke();
    }

    pub(in crate::editor) fn paint_repair_stroke(
        &mut self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
        erase: bool,
    ) {
        self.repair_session()
            .unwrap()
            .paint_stroke(layout, point, erase, &self.status.handle());
    }

    pub(in crate::editor) fn select_repair(&mut self, id: RepairId) {
        if let Some(session) = self.repair_session() {
            session.select_repair(id);
        } else {
            let source = self
                .document
                .view()
                .id()
                .expect("selected repair has a source");
            assert!(
                self.document
                    .accepted()
                    .repairs(source)
                    .is_some_and(|set| set.repairs().iter().any(|repair| repair.id == id))
            );
            self.document.repair_selection.set(source, id);
        }
    }

    pub(in crate::editor) fn delete_selected_repair(&mut self) {
        self.repair_session()
            .unwrap()
            .delete_selected_repair(&self.status.handle());
    }

    pub(in crate::editor) fn repair_at(
        &self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> Option<RepairId> {
        self.repair_session()
            .expect("Repair tool installed")
            .repair_at(layout, point)
    }

    pub(in crate::editor) fn repair_canvas_cursor(
        &self,
        layout: crate::viewport::CanvasLayout,
        point: Option<egui::Pos2>,
        modifying: bool,
    ) -> egui::CursorIcon {
        self.repair_session()
            .expect("Repair tool installed")
            .canvas_cursor(layout, point, modifying)
    }

    pub(in crate::editor) fn donor_regions(&self) -> Vec<DonorRegion> {
        self.repair_session()
            .expect("Repair tool installed")
            .donor_region()
            .into_iter()
            .collect()
    }

    pub(in crate::editor) fn donor_hit(
        &self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> Option<DonorRegion> {
        self.repair_session()
            .expect("Repair tool installed")
            .donor_hit(layout, point)
    }

    pub(in crate::editor) fn donor_at(
        &self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> bool {
        self.repair_session()
            .expect("Repair tool installed")
            .donor_at(layout, point)
    }

    pub(in crate::editor) fn donor_dragging(&self) -> bool {
        self.repair_session()
            .expect("Repair tool installed")
            .donor_dragging()
    }

    pub(in crate::editor) fn begin_donor_drag(
        &mut self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) {
        self.repair_session()
            .unwrap()
            .begin_donor_drag(layout, point);
    }

    pub(in crate::editor) fn drag_donor(
        &mut self,
        layout: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) {
        self.repair_session().unwrap().drag_donor(layout, point);
    }

    pub(in crate::editor) fn end_donor_drag(&mut self) {
        self.repair_session()
            .unwrap()
            .end_donor_drag(&self.status.handle());
    }
}
