use super::{
    activity,
    canvas::{self, outline},
    context::Context,
    editing::session::Writer,
    spatial::{Evidence, Regions},
    status, tool, ui,
    viewer::{self, SelectedPhoto, source_composition},
    workspace::Presentation,
};
use crate::{
    Error,
    application::Task,
    auto_crop as framing,
    canvas::Canvas,
    crop::Crop,
    geometry::SourcePoint,
    project::SourceId,
    spatial_metadata::Metadata,
    viewport::{CanvasLayout, Viewport},
};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::Arc,
};

mod review;
use review::{Draft, Entry, Inputs, Rejection, accepted, reason};

#[cfg(test)]
use super::*;
#[cfg(test)]
mod testing;
#[cfg(test)]
pub(super) use testing::{declared_picture_regions, start_review};
#[cfg(test)]
mod standalone;

pub(super) struct Suggestions {
    viewer: viewer::PhotoHandle,
    reader: super::editing::session::Reader,
    regions: Regions,
}

impl Suggestions {
    /// A one-photo suggestion seeds the caller's existing draft without installing a batch review.
    pub(super) fn propose_photo_crop<'s>(
        &self,
        photo: SourceId,
        cx: &Context<'s>,
    ) -> Option<impl Future<Output = Option<Result<Crop, String>>> + use<'s>> {
        let selected = self.viewer.selected()?;
        if cx.has_modal() || selected.id != photo {
            return None;
        }
        let reader = self.reader.clone();
        selected.area(reader.accepted().ok()?.as_ref())?;

        let viewer = self.viewer.clone();
        let regions = self.regions.prepare(cx)?;
        Some(async move {
            let metadata = regions.await?;
            let document = reader.accepted().ok()?;
            let inputs = Inputs::new(document, metadata, Some(viewer.selected()?));
            Some(
                Entry::propose(&inputs, photo, framing::DEFAULT_MARGIN_PERCENT)
                    .map(|entry| entry.crop())
                    .map_err(reason),
            )
        })
    }
}

pub(super) struct AutoCrop {
    viewer: viewer::Handle,
    writer: Writer,
    tools: tool::Tools,
    regions: Regions,
    presentation: Weak<Presentation>,
    installation: RefCell<tool::Installation>,
    #[cfg(test)]
    fixture: RefCell<Weak<RefCell<ReviewTool>>>,
}

impl Drop for AutoCrop {
    fn drop(&mut self) {
        self.dismiss();
    }
}

impl AutoCrop {
    pub(super) fn new(
        viewer: viewer::Handle,
        writer: Writer,
        tools: tool::Tools,
        regions: Regions,
        presentation: Weak<Presentation>,
    ) -> Self {
        Self {
            viewer,
            writer,
            tools,
            regions,
            presentation,
            installation: Default::default(),
            #[cfg(test)]
            fixture: Default::default(),
        }
    }

    pub(super) fn suggestions(&self) -> Suggestions {
        Suggestions {
            viewer: self.viewer.current(),
            reader: self.writer.reader(),
            regions: self.regions.clone(),
        }
    }

    pub(super) fn active(&self) -> bool {
        self.installation.borrow().is_active()
    }

    pub(super) fn dismiss(&self) {
        if self.installation.borrow().dismiss()
            && let Some(presentation) = self.presentation.upgrade()
        {
            presentation.clear_canvas();
        }
    }

    pub(super) fn review_available(&self) -> bool {
        self.tools.is_live()
            && self.viewer.current().selected().is_some()
            && self.writer.reader().accepted().is_ok_and(|document| {
                document.project.input.capabilities().auto_crop
                    && !document.project.sources.is_empty()
            })
    }

    pub(super) fn start_roll(&self, cx: &Context<'_>) {
        if let Ok(document) = self.writer.reader().accepted() {
            self.start_review(document.project.source_ids().collect(), cx);
        }
    }

    pub(super) fn start_review(&self, photos: Vec<SourceId>, cx: &Context<'_>) -> Option<()> {
        if photos.is_empty() || !self.review_available() || !cx.input_available() {
            return None;
        }
        let viewer = self.viewer.clone();
        let evidence = self.regions.evidence();
        let regions = self.regions.prepare(cx)?;
        let presentation = self.presentation.clone();
        let reader = self.writer.reader();
        // The task belongs to the tool; its only authority over the host is
        // to dismiss this installation if preparation fails.
        let (installed, receipt) = futures_channel::oneshot::channel::<tool::Installation>();
        let proposals = cx.spawn(async move |cx| {
            let installation = receipt.await.ok()?;
            let draft = regions.await.and_then(|metadata| {
                let document = reader.accepted().ok()?;
                if !cx.input_available() || document.project.sources.is_empty() {
                    return None;
                }
                let inputs = Inputs::new(document, metadata, viewer.current().selected());
                Some(Draft::capture(
                    &inputs,
                    photos,
                    framing::DEFAULT_MARGIN_PERCENT,
                ))
            });
            if let Some(draft) = &draft {
                cx.status(&draft.summary);
            } else {
                if installation.dismiss()
                    && let Some(presentation) = presentation.upgrade()
                {
                    presentation.clear_canvas();
                }
                cx.request_repaint();
            }
            draft
        })?;
        self.install(evidence, proposals, cx)?;
        installed.send(self.installation.borrow().clone()).ok()?;
        if let Some(presentation) = self.presentation.upgrade() {
            presentation.enter_tool_view();
        }
        Some(())
    }

    fn install(
        &self,
        regions: Evidence,
        proposals: Task<Option<Draft>>,
        cx: &Context<'_>,
    ) -> Option<()> {
        let tool = ReviewTool {
            session: ReviewSession {
                status: cx.status_handle(),
                activities: cx.activities(),
                viewer: self.viewer.clone(),
                writer: self.writer.clone(),
                regions,
            },
            proposals,
            view: Default::default(),
        };
        let tool = Rc::new(RefCell::new(tool));
        #[cfg(test)]
        let fixture = Rc::downgrade(&tool);
        let installation = self.tools.install_shared(tool)?;
        self.installation.replace(installation);
        #[cfg(test)]
        {
            self.fixture.replace(fixture);
        }
        Some(())
    }
}

#[derive(Default)]
struct ReviewView {
    visit: viewer::PhotoHandle,
    viewport: Viewport,
    drag: Option<MarginDrag>,
}

struct ReviewSession {
    viewer: viewer::Handle,
    activities: activity::Handle,
    status: status::Handle,
    writer: Writer,
    regions: Evidence,
}

impl ReviewSession {
    fn inputs(&self) -> Option<Inputs> {
        Some(Inputs::new(
            self.writer.reader().accepted().ok()?,
            self.regions.ready()?,
            self.viewer.current().selected(),
        ))
    }

    fn apply(&self, draft: &Draft) -> Result<(), Rejection> {
        let regions = self.regions.ready().ok_or_else(|| {
            Rejection::batch(Error::UnusableSample(
                "picture regions are no longer available",
            ))
        })?;
        draft.apply(&self.writer, regions, self.viewer.current().selected())
    }
}

struct ReviewTool {
    session: ReviewSession,
    proposals: Task<Option<Draft>>,
    view: ReviewView,
}

impl ReviewTool {
    fn draft(&self) -> Option<&Draft> {
        self.proposals.get()?.as_ref()
    }

    fn draft_mut(&mut self) -> Option<&mut Draft> {
        self.proposals.get_mut()?.as_mut()
    }
}

impl tool::Tool for ReviewTool {
    fn presentation(&self) -> tool::Presentation {
        let (warning, enabled) = self.draft().map_or((None, false), |draft| {
            let Some(inputs) = self.session.inputs() else {
                return (draft.warning(false).map(str::to_owned), false);
            };
            let blocked = self.session.activities.has_modal();
            let valid = draft.preview_valid(&inputs);
            let warning = draft.warning(valid).map(str::to_owned).or_else(|| {
                inputs
                    .selected
                    .as_ref()
                    .and_then(|photo| draft.problem(&inputs, photo.id, !blocked))
            });
            (warning, !blocked && valid)
        });
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::BatchCrop,
                title: "Auto-crop",
            },
            actions: tool::Actions::Confirm(tool::Primary {
                label: "Apply".into(),
                enabled,
            }),
            warning,
            guidance: None,
            help: "Drag an edge or corner to adjust the margin for all suggested crops. Hold H to hide outlines.",
            navigation_help: None,
            fit_label: "Fit",
            inspection: Default::default(),
        }
    }

    fn roll_preview(&self) -> tool::RollPreview {
        let mut preview = tool::RollPreview::default();
        if let Some(draft) = self.draft()
            && let Some(inputs) = self.session.inputs()
        {
            let project = &inputs.document.project;
            let current = draft.preview_current(&inputs);
            let check_loaded = !self.session.activities.has_modal();
            for entry in &draft.entries {
                let warning = if current {
                    entry.preview_problem(&inputs, check_loaded)
                } else {
                    Some("Crop proposals are out of date")
                };
                if let Some(warning) = warning {
                    preview.warnings.push((entry.source, warning.into()));
                } else if let Ok(source) = project.source(entry.source)
                    && let Ok(composition) = source_composition(
                        &inputs.document,
                        inputs.selected.as_ref(),
                        source,
                        entry.development.layout.active_area.into(),
                    )
                    .and_then(|composition| composition.cropped(entry.crop()))
                {
                    preview
                        .images
                        .compositions
                        .push((entry.source, composition));
                }
            }
            for (id, reason) in &draft.problems {
                if !preview.warnings.iter().any(|(source, _)| source == id) {
                    let warning = if current {
                        reason.as_str()
                    } else {
                        "Crop proposals are out of date"
                    };
                    preview.warnings.push((*id, warning.into()));
                }
            }
        }
        preview
    }

    fn drawer(&mut self, body: &mut ui::DrawerBody<'_>, _cx: &Context<'_>) {
        if let Some(draft) = self.proposals.get_mut().and_then(Option::as_mut) {
            draft.controls(body, &self.session);
        } else {
            body.progress("Preparing proposals…");
        }
    }

    fn canvas(&mut self, canvas: &mut Canvas<'_>, cx: &Context<'_>) -> Option<canvas::Paint> {
        let viewer = self.session.viewer.current();
        let selected = viewer.drawable_composition()?;
        let Some(draft) = self.proposals.get_mut().and_then(Option::as_mut) else {
            let layout = viewer.navigate(canvas, selected)?;
            let displayed = viewer.paint(canvas, layout.view(), &cx.executor());
            return Some(canvas::Paint { layout, displayed });
        };

        if !self.view.visit.same_view(&viewer) {
            self.view = ReviewView {
                visit: viewer.clone(),
                ..Default::default()
            };
        }
        let layout = canvas.layout(&mut self.view.viewport, selected.uncropped());
        let (claimed, cursor) = draft.margin_interaction(
            &self.session,
            &mut self.view.drag,
            canvas.ui,
            canvas.response,
            layout,
        );
        let layout = if claimed {
            layout
        } else {
            canvas.navigate_explicit(&mut self.view.viewport, layout).0
        };
        if let Some(cursor) = cursor {
            canvas.ui.ctx().set_cursor_icon(cursor);
        }
        let displayed = viewer.paint(canvas, layout.view(), &cx.executor());
        if draft.artwork_visible(canvas.ui)
            && let Some(inputs) = self.session.inputs()
            && let Some(outline) = draft.outline(&inputs, layout)
        {
            outline::paint(canvas.ui, layout.canvas, outline, false, 64);
        }
        Some(canvas::Paint { layout, displayed })
    }

    fn action(&mut self, action: tool::Action, cx: &Context<'_>) -> tool::Outcome {
        match action {
            tool::Action::Primary if !cx.has_modal() => {
                let Some(snapshot) = self.draft() else {
                    return tool::Outcome::Stay;
                };
                if snapshot.entries.is_empty() {
                    self.session
                        .status
                        .set("Auto-crop has no proposals to apply");
                    return tool::Outcome::Stay;
                }
                match self.session.apply(snapshot) {
                    Ok(()) => {
                        self.session.viewer.current().fit();
                        self.session.status.set(format!(
                            "Auto-crop applied to {} photos",
                            snapshot.entries.len()
                        ));
                        return tool::Outcome::Finish;
                    }
                    Err(Rejection { source, error }) => {
                        let reason = reason(error);
                        if let Some(source) = source
                            && let Some(draft) = self.draft_mut()
                        {
                            draft.record_problem(source, reason.clone());
                        }
                        self.session.status.set(format!(
                            "Auto-crop not applied: {reason}. Cancel and start again."
                        ));
                    }
                }
            }
            tool::Action::Dismiss => {
                self.session
                    .status
                    .set("Auto-crop cancelled; photo geometry unchanged");
                return tool::Outcome::Finish;
            }
            _ => {}
        }
        tool::Outcome::Stay
    }
}

impl Draft {
    fn apply(
        &self,
        writer: &Writer,
        regions: Arc<Metadata>,
        selected: Option<SelectedPhoto>,
    ) -> Result<(), Rejection> {
        let mut edit = writer.edit("Auto-crop").map_err(Rejection::batch)?;
        let document = writer.reader().accepted().map_err(Rejection::batch)?;
        let inputs = Inputs::new(document, regions, selected);
        edit.try_replace(self.candidate(&inputs)?)
            .map_err(Rejection::batch)?;
        writer.commit(edit).map_err(Rejection::batch)
    }

    fn warning(&self, valid: bool) -> Option<&'static str> {
        if self.entries.is_empty() {
            Some("No crops found. Try cropping these photos by hand.")
        } else if !valid {
            Some("These crops are out of date. Cancel and run Auto-crop again.")
        } else {
            None
        }
    }

    fn controls(&mut self, body: &mut ui::DrawerBody<'_>, session: &ReviewSession) {
        let Some(inputs) = session.inputs() else {
            return;
        };
        if !inputs.document.project.input.capabilities().auto_crop {
            return;
        }
        body.status(&format!(
            "{} of {} crops found",
            self.entries.len(),
            self.attempted
        ));
        let mut show = self.show_outline;
        let mut margin = self.margin;
        let editable = !session.activities.has_modal() && self.preview_valid(&inputs);
        if !self.entries.is_empty() {
            body.controls(|ui| {
                ui.add_enabled_ui(editable, |ui| {
                    ui::ParameterRow::new(
                        "crop-margin",
                        "Margin",
                        0.0..=crate::auto_crop::MAX_MARGIN_PERCENT,
                    )
                    .default_value(crate::auto_crop::DEFAULT_MARGIN_PERCENT)
                    .unit("%")
                    .help("Percentage of the crop’s shorter side to trim from each edge.")
                    .show(ui, &mut margin);
                    ui.checkbox(&mut show, "Show crop outline");
                })
            });
        }
        self.show_outline = show;
        if margin != self.margin {
            self.adjust_margin(session, margin);
        }
    }

    fn adjust_margin(&mut self, session: &ReviewSession, percent: f64) {
        let Some(inputs) = session.inputs() else {
            return;
        };
        if session.activities.has_modal() || !self.valid(&inputs) {
            return;
        }
        if !percent.is_finite() || !(0.0..=framing::MAX_MARGIN_PERCENT).contains(&percent) {
            session
                .status
                .set("Auto-crop margin rejected: invalid percentage");
            return;
        }
        let mut failed_source = None;
        let proposals = self
            .entries
            .iter()
            .map(|entry| {
                failed_source = Some(entry.source);
                if !inputs.loaded_source_matches(entry.source, &entry.file) {
                    return Err(Error::UnusableSample(
                        "source changed; Cancel and start Auto-crop again",
                    ));
                }
                let active = entry.development.layout.active_area.into();
                framing::inward_margin(entry.proposal, active, percent)
                    .map(|crop| accepted(crop, active))
            })
            .collect::<Result<Vec<_>, _>>();
        match proposals {
            Ok(proposals) => {
                for (entry, draft) in self.entries.iter_mut().zip(proposals) {
                    entry.draft = draft;
                }
                self.margin = percent;
                session.status.set(format!(
                    "Auto-crop draft margin: {percent:.2}% · Apply to accept, or Cancel."
                ));
            }
            Err(error) => {
                let reason = reason(error);
                self.record_problem(
                    failed_source.expect("failed proposal retains source"),
                    reason.clone(),
                );
                session
                    .status
                    .set(format!("Auto-crop draft unchanged: {reason}"));
            }
        }
    }
}

#[derive(Clone, Copy)]
struct MarginDrag {
    source: SourceId,
    proposal: Crop,
    handle: [i8; 2],
    start: [f64; 2],
    percent: f64,
}

impl MarginDrag {
    fn margin(self, point: SourcePoint) -> f64 {
        let local = self.proposal.local_point(point);
        let delta = (0..2)
            .filter(|&i| self.handle[i] != 0)
            .map(|i| (self.start[i] - local[i]) * f64::from(self.handle[i]))
            .max_by(|a, b| a.abs().total_cmp(&b.abs()))
            .unwrap_or(0.);
        let percent = self.percent
            + delta * 100. / f64::from(self.proposal.size[0].min(self.proposal.size[1]));
        ((percent.clamp(0., framing::MAX_MARGIN_PERCENT) * 100.).round() / 100.)
            .clamp(0., framing::MAX_MARGIN_PERCENT)
    }
}

fn hit(q: [egui::Pos2; 4], point: egui::Pos2) -> Option<[i8; 2]> {
    if let Some(handle) = outline::hit_handle(q, point) {
        return Some(handle);
    }
    [
        (0, 3, [-1, 0]),
        (1, 2, [1, 0]),
        (0, 1, [0, -1]),
        (3, 2, [0, 1]),
    ]
    .into_iter()
    .find_map(|(a, b, h)| {
        let d = q[b] - q[a];
        let t = ((point - q[a]).dot(d) / d.length_sq()).clamp(0., 1.);
        (point.distance(q[a] + d * t) <= 6.).then_some(h)
    })
}

impl Draft {
    fn artwork_visible(&self, ui: &egui::Ui) -> bool {
        self.show_outline && !ui.input(|input| input.key_down(egui::Key::H))
    }

    fn outline(&self, inputs: &Inputs, layout: CanvasLayout) -> Option<[egui::Pos2; 4]> {
        if !self.preview_current(inputs) {
            return None;
        }
        self.selected_entry(inputs)?.outline(layout)
    }

    fn margin_interaction(
        &mut self,
        session: &ReviewSession,
        active_drag: &mut Option<MarginDrag>,
        ui: &egui::Ui,
        response: &egui::Response,
        layout: CanvasLayout,
    ) -> (bool, Option<egui::CursorIcon>) {
        let Some(inputs) = session.inputs() else {
            *active_drag = None;
            return (false, None);
        };
        if !ui.is_enabled()
            || !response.enabled()
            || !self.artwork_visible(ui)
            || session.activities.has_modal()
            || ui.input(|input| input.key_down(egui::Key::Space))
            || !self.preview_valid(&inputs)
        {
            *active_drag = None;
            return (false, None);
        }
        let Some(entry) = self.selected_entry(&inputs) else {
            *active_drag = None;
            return (false, None);
        };
        let Some(outline) = entry.outline(layout) else {
            *active_drag = None;
            return (false, None);
        };

        let press = ui
            .input(|input| input.pointer.press_origin())
            .and_then(|point| hit(outline, point).map(|handle| (point, handle)));
        if response.drag_started_by(egui::PointerButton::Primary) {
            *active_drag = press.map(|(point, handle)| MarginDrag {
                source: entry.source,
                proposal: entry.proposal,
                handle,
                start: entry.proposal.local_point(
                    layout
                        .composition
                        .frame_to_source(layout.frame_point(point)),
                ),
                percent: self.margin,
            });
        }
        let drag = active_drag
            .filter(|drag| drag.source == entry.source && drag.proposal == entry.proposal);
        let claimed = drag.is_some() && response.dragged_by(egui::PointerButton::Primary)
            || press.is_some() && response.clicked_by(egui::PointerButton::Primary);
        if let Some(drag) = drag
            && response.dragged_by(egui::PointerButton::Primary)
            && let Some(point) = response.interact_pointer_pos()
        {
            let percent = drag.margin(
                layout
                    .composition
                    .frame_to_source(layout.frame_point(point)),
            );
            if percent != self.margin {
                self.adjust_margin(session, percent);
            }
        }
        let handle = if response.dragged_by(egui::PointerButton::Primary) {
            drag.map(|drag| drag.handle)
        } else {
            response.hover_pos().and_then(|point| hit(outline, point))
        };
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            *active_drag = None;
        }
        (
            claimed,
            handle.map(|handle| outline::resize_cursor(outline, handle)),
        )
    }
}

impl Entry {
    fn outline(&self, layout: CanvasLayout) -> Option<[egui::Pos2; 4]> {
        Some(
            self.crop()
                .coverage()
                .ok()?
                .corners()
                .map(|point| layout.screen_frame_point(layout.composition.source_to_frame(point))),
        )
    }
}

#[cfg(test)]
mod interaction_tests;
#[cfg(test)]
mod operation_tests;
#[cfg(test)]
mod overlay_tests;
#[cfg(test)]
mod tests;
