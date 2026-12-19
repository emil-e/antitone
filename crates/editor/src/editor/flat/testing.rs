use super::*;

impl Editor {
    pub(in crate::editor) fn begin_flat_edit(
        &mut self,
        path: PathBuf,
        region: Option<Rect>,
        cx: &UiContext<'_, Self>,
    ) {
        FlatTool::open(self, path, region, cx);
    }

    #[cfg(test)]
    pub(in crate::editor) fn finish_flat_edit(&mut self) {
        if self.document.flat_tool.is_active() {
            self.end_tool();
        }
    }

    #[cfg(test)]
    pub(in crate::editor) fn apply_flat_edit(&mut self, cx: &UiContext<'_, Self>) {
        if self.document.flat_tool.is_active() {
            self.dispatch_tool(tool::Action::Primary, cx);
        }
    }
}

impl DocumentScope {
    pub(in crate::editor) fn flat_edit(&self) -> Option<Rc<RefCell<FlatEdit>>> {
        if !self.flat_tool.is_active() {
            return None;
        }
        Some(self.flat_fixture.upgrade()?.borrow().state.clone())
    }

    pub(in crate::editor) fn flat_viewport(&self) -> Viewport {
        self.flat_fixture.upgrade().unwrap().borrow().viewport
    }

    pub(in crate::editor) fn set_flat_zoom(&self, zoom: f32) {
        self.flat_fixture
            .upgrade()
            .unwrap()
            .borrow_mut()
            .viewport
            .zoom = Some(zoom);
    }

    pub(in crate::editor) fn set_flat_edit(&mut self, state: Option<FlatEdit>) {
        if let Some(state) = state {
            FlatTool::new(state).install_in(self);
        } else {
            self.flat_tool.dismiss();
        }
    }
}
