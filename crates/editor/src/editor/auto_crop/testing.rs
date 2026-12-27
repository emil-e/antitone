use super::*;
use crate::{
    scan_regions::PictureGeometry,
    spatial_metadata::{CommonSize, Metadata, Region, RollRegions, SourceRegions, VERSION},
};

/// Supply framing for a same-development fixture without invoking picture detection.
pub(in crate::editor) fn declared_picture_regions(
    document: &Document,
    geometry: &PictureGeometry,
) -> Metadata {
    let sources: Vec<_> = document
        .spatial_inputs()
        .into_iter()
        .map(|input| {
            let region = Region::from_picture(
                geometry,
                input.development.layout.active_area.into(),
                [true; 4],
            )
            .unwrap();
            SourceRegions {
                input,
                observation: Some(region.clone()),
                picture: Some(region),
                film: None,
                holder_opening: None,
                sampling: Default::default(),
                material: None,
            }
        })
        .collect();
    Metadata {
        version: VERSION,
        roll: Some(RollRegions {
            white_balance: sources[0].input.development.white_balance,
            common_size: CommonSize::fit(&sources),
            sources,
        }),
    }
}

pub(in crate::editor) fn start_review(
    editor: &mut Editor,
    photos: Vec<SourceId>,
    cx: &UiContext<'_, Editor>,
) {
    editor.start_auto_crop(photos, cx);
}

impl AutoCrop {
    pub(super) fn current(&self) -> Option<Rc<RefCell<ReviewTool>>> {
        self.fixture.borrow().upgrade()
    }

    pub(in crate::editor) fn reviewing(&self) -> bool {
        self.current()
            .is_some_and(|state| state.borrow().draft().is_some())
    }

    pub(in crate::editor) fn snapshot(&self) -> Option<Draft> {
        self.current()?.borrow().draft().cloned()
    }
}

impl Editor {
    pub(in crate::editor) fn auto_crop_margin(&self) -> f64 {
        self.document
            .auto_crop
            .current()
            .unwrap()
            .borrow()
            .draft()
            .unwrap()
            .margin
    }

    pub(in crate::editor) fn begin_auto_crop_review(&mut self, photos: Vec<SourceId>) {
        if photos.is_empty() || !self.document.auto_crop.review_available() || !self.prepare_tool()
        {
            return;
        }
        let inputs = Inputs::new(
            self.document.accepted(),
            self.document.photos.spatial.ready(),
            self.document.auto_crop.viewer.current().selected(),
        );
        let draft = Draft::capture(&inputs, photos, framing::DEFAULT_MARGIN_PERCENT);
        self.status.set(&draft.summary);
        let cx = self.context(&UiContext::render_only());
        let evidence = self.regions().evidence();
        self.document
            .auto_crop
            .install(evidence, Task::completed(Some(draft)), &cx)
            .unwrap();
    }

    pub(in crate::editor) fn finish_auto_crop(&mut self, apply: bool) {
        if self.document.auto_crop.active() {
            self.hosted_action(if apply {
                tool::Action::Primary
            } else {
                tool::Action::Dismiss
            });
        }
    }

    fn with_review<R>(&self, inspect: impl FnOnce(&Draft, &Inputs) -> R) -> Option<R> {
        let state = self.document.auto_crop.current()?;
        let state = state.borrow();
        Some(inspect(state.draft()?, &state.session.inputs()?))
    }

    pub(in crate::editor) fn auto_crop_preview(&self, id: SourceId) -> Option<Option<Crop>> {
        self.with_review(|draft, inputs| {
            if !draft.belongs_to(inputs) {
                return None;
            }
            draft
                .entries
                .iter()
                .find(|entry| entry.source == id)
                .filter(|entry| entry.current(inputs))
                .map(|entry| entry.draft)
        })?
    }

    pub(in crate::editor) fn auto_crop_problem(&self, id: SourceId) -> Option<String> {
        self.with_review(|draft, inputs| draft.problem(inputs, id, !self.interaction_blocked()))?
    }

    pub(in crate::editor) fn auto_crop_valid(&self) -> bool {
        self.with_review(Draft::valid).unwrap_or(false)
    }

    pub(in crate::editor) fn adjust_auto_crop_margin(&mut self, margin: f64) {
        if let Some(state) = self.document.auto_crop.current() {
            let mut review = state.borrow_mut();
            let ReviewTool {
                session, proposals, ..
            } = &mut *review;
            if let Some(draft) = proposals.get_mut().and_then(Option::as_mut) {
                draft.adjust_margin(session, margin);
            }
        }
    }

    pub(in crate::editor) fn auto_crop_context(&self) -> bool {
        self.with_review(Draft::belongs_to).unwrap_or(false)
    }

    pub(in crate::editor) fn auto_crop_outline(
        &self,
        layout: CanvasLayout,
    ) -> Option<[egui::Pos2; 4]> {
        self.with_review(|draft, inputs| draft.outline(inputs, layout))?
    }
}
