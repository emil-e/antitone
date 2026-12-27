use super::*;

impl FlatField {
    pub(in crate::editor) fn applying(&self) -> bool {
        self.changes
            .task
            .borrow()
            .as_ref()
            .is_some_and(|task| !task.is_finished())
    }
}

impl Editor {
    pub(in crate::editor) fn begin_flat_edit(
        &self,
        path: std::path::PathBuf,
        region: Option<crate::raw::Rect>,
        cx: &UiContext<'_, Self>,
    ) {
        self.document
            .flat
            .begin(&self.document.photos, path, region, &self.context(cx));
    }

    pub(in crate::editor) fn finish_flat_edit(&mut self) {
        if self.document.flat.active() {
            self.end_tool();
        }
    }

    pub(in crate::editor) fn apply_flat_edit(&mut self, cx: &UiContext<'_, Self>) {
        if self.document.flat.active() {
            self.dispatch_tool(tool::Action::Primary, cx);
        }
    }

    pub(in crate::editor) fn start_correction(
        &mut self,
        candidate: Document,
        cx: &UiContext<'_, Self>,
    ) {
        let settings = candidate.project.input.flat_field().cloned();
        self.document
            .flat
            .changes
            .start(
                async move { Ok(settings) },
                self.correction_cache(),
                &self.context(cx),
            )
            .unwrap();
    }

    pub(in crate::editor) fn install_flat_fixture(
        &mut self,
        ready: Option<canvas::ReferenceImage>,
        region: Option<Coverage>,
    ) {
        let mut reference = canvas::SourceView::new(&self.display);
        reference.ready = ready;
        let tool = FlatTool {
            settings: self.document.flat.settings.clone(),
            view: reference,
            region,
            task: None,
            viewport: Default::default(),
            drag: Default::default(),
            activities: self.activities.handle(),
            changes: Rc::downgrade(&self.document.flat.changes),
            cache: self.correction_cache(),
        };
        self.document.flat.install(tool).unwrap();
    }
}

impl DocumentScope {
    pub(in crate::editor) fn flat_edit(&self) -> Option<Rc<RefCell<FlatTool>>> {
        if !self.flat.active() {
            return None;
        }
        self.flat.fixture.borrow().upgrade()
    }

    pub(in crate::editor) fn flat_viewport(&self) -> Viewport {
        self.flat_edit().unwrap().borrow().viewport
    }

    pub(in crate::editor) fn set_flat_zoom(&self, zoom: f32) {
        self.flat_edit().unwrap().borrow_mut().viewport.zoom = Some(zoom);
    }

    pub(in crate::editor) fn dismiss_flat(&self) {
        self.flat.installation.borrow().dismiss();
    }
}
