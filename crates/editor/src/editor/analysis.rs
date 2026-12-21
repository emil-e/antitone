#[cfg(test)]
use super::*;
use super::{
    Activity, ActivityOptions, Document, GpuHandles, activity, canvas, context::Context,
    correction, editing::session::Writer, photo_analysis, source_sampling::Sampler, spatial,
    status, tool, ui, viewer, viewer_ui,
};
use crate::{
    Error,
    application::Task,
    background,
    cancellation::Cancellation,
    coverage::Coverage,
    project::SourceId,
    scan_regions::Areas,
    source::SourceProvider,
    viewport::{CanvasLayout, Viewport},
};
use canvas::area::{AreaChange, AreaDrag, AreaView, Selection};
use futures_channel::oneshot;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{cell::RefCell, rc::Rc, sync::Arc};

use crate::roll_analysis::{
    self,
    gpu::fit::{BalanceSource, BaseSource},
};

#[cfg(all(test, target_os = "macos"))]
mod diagnostics;
#[cfg(test)]
mod tests;

#[cfg(test)]
use super::roll_fit::review_windows;
pub(super) use super::roll_fit::{self as fit, Approved, Request, verify};
#[cfg(test)]
pub(super) use super::roll_fit::{ReviewedPhoto, rect};
use super::roll_fit::{assemble_review, verify_areas};
#[cfg(test)]
use crate::roll_analysis::gpu::fit::{picture_sample_floor, sampling_inset};

#[cfg(test)]
mod acknowledgement_tests;
#[cfg(test)]
mod fit_tests;
#[cfg(test)]
mod interaction_tests;
#[cfg(test)]
mod operation_tests;
#[cfg(all(test, target_os = "macos"))]
pub(super) mod preparation_tests;
#[cfg(test)]
mod standalone;
#[cfg(test)]
pub(super) mod testing;
#[cfg(test)]
mod workflow_tests;
mod workspace;

pub(super) struct Outcome {
    pub(super) grade: Grade,
    pub(super) frames: usize,
    balance_source: BalanceSource,
    base_source: BaseSource,
}

impl Outcome {
    pub(super) fn from_estimate(
        request: &Request,
        estimate: &fit::Estimate,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Self>, Error> {
        verify(request)?;
        let Some((proposal, balance_source)) = estimate.estimate_baseline(cancelled)? else {
            return Ok(None);
        };
        let frames = proposal.frames.len();
        let grade = Grade::from_proposal(&request.document, proposal)?;
        Ok(Some(Self {
            grade,
            frames,
            balance_source,
            base_source: estimate.base_source,
        }))
    }
}

#[cfg(test)]
impl Outcome {
    pub(super) fn project(&self, before: &crate::project::Project) -> crate::project::Project {
        let mut project = before.clone();
        self.grade.apply(&mut project).unwrap();
        project
    }
}

pub(super) struct Grade {
    pub(super) calibration: crate::processing::Calibration,
    gamma_balance: crate::color::Balance,
    baseline: crate::processing::FilmBaseline,
    layers: Vec<(SourceId, crate::project::AdjustmentLayers)>,
}

impl Grade {
    fn from_proposal(
        document: &Document,
        proposal: roll_analysis::Proposal,
    ) -> Result<Self, Error> {
        if proposal.photos.len() != document.project.sources.len() {
            return Err(Error::UnusableSample("analysis photo count changed"));
        }
        let layers = document
            .project
            .sources
            .iter()
            .zip(proposal.photos)
            .map(|(source, photo)| {
                let id = document.ids.layer(source)?;
                let layers = crate::project::AdjustmentLayers::with_global_id(id, photo)?;
                Ok((source.id, layers))
            })
            .collect::<Result<_, Error>>()?;
        Ok(Self {
            calibration: proposal.negative.calibration,
            gamma_balance: proposal.negative.gamma_balance,
            baseline: proposal.baseline,
            layers,
        })
    }

    fn apply(&self, project: &mut crate::project::Project) -> Result<(), Error> {
        if self.layers.len() != project.sources.len() {
            return Err(Error::UnusableSample("analysis photo count changed"));
        }

        let interpretation =
            project
                .input
                .film_interpretation_mut()
                .ok_or(Error::InvalidParameter(
                    "roll analysis requires a film input",
                ))?;
        let crate::processing::FilmInterpretation::Negative {
            dmin,
            gamma_balance,
            ..
        } = interpretation;
        *dmin = Some(self.calibration.dmin);
        *gamma_balance = self.gamma_balance;
        let baseline = project
            .input
            .film_baseline_mut()
            .ok_or(Error::InvalidParameter(
                "roll analysis requires a film input",
            ))?;
        *baseline = self.baseline;
        for (id, layers) in &self.layers {
            project.source_mut(*id)?.adjustment_layers = Some(layers.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn proposed_document(
    document: &Document,
    proposal: roll_analysis::Proposal,
) -> Result<Document, Error> {
    let mut candidate = document.clone();
    Grade::from_proposal(document, proposal)?.apply(&mut candidate.project)?;
    Ok(candidate)
}

fn replaces_photos(document: &Document) -> bool {
    document.project.sources.iter().any(|source| {
        source
            .adjustment_layers
            .as_ref()
            .is_some_and(|layers| !layers.is_default_global())
    })
}

// Automatic analysis gets consent at invocation; manual review gets it on Apply.
// Only compare fit inputs and settings being replaced, not order, crops or treatments.
fn verify_replacement(
    before: &crate::project::Project,
    project: &crate::project::Project,
) -> Result<(), Error> {
    if before.sources.len() != project.sources.len() {
        return Err(Error::UnusableSample("analysis photo count changed"));
    }
    if before.input.interpretation() != project.input.interpretation()
        || before.input.scan_orientation() != project.input.scan_orientation()
        || before.input.flat_field().map(|f| &f.map) != project.input.flat_field().map(|f| &f.map)
        || before.input.film_baseline() != project.input.film_baseline()
    {
        return Err(Error::UnusableSample(
            "film settings changed during analysis",
        ));
    }
    for photo in &before.sources {
        if project.source(photo.id)?.adjustment_layers != photo.adjustment_layers {
            return Err(Error::UnusableSample("photo edits changed during analysis"));
        }
    }
    Ok(())
}

fn accept(
    writer: &Writer,
    status: &status::Handle,
    snapshot: &Request,
    result: Result<Option<Box<Outcome>>, String>,
    cancelled: bool,
) -> bool {
    if cancelled {
        status.set("Analysis cancelled");
        return false;
    }
    let outcome = match result {
        Ok(Some(outcome)) => outcome,
        Ok(None) => {
            status.set("Analysis cancelled");
            return false;
        }
        Err(error) => {
            status.set(format!("Analysis failed: {error}. Grade unchanged."));
            return false;
        }
    };
    if let Err(error) = verify(snapshot) {
        status.set(format!("Analysis discarded: {error}; grade unchanged"));
        return false;
    }
    let result = writer.edit("Analyze roll").and_then(|mut edit| {
        edit.try_update(|project| {
            verify_replacement(&snapshot.document.project, project)?;
            outcome.grade.apply(project)
        })?;
        writer.commit(edit)
    });
    if let Err(error) = result {
        status.set(format!("Analysis rejected: {error}"));
        return false;
    }
    status.set(outcome.summary());
    true
}

impl Outcome {
    fn summary(&self) -> String {
        let calibration = match self.base_source {
            BaseSource::Rebate => "Adjust normally; re-pick Dmin if needed.",
            BaseSource::PictureShadows => {
                "Estimated Dmin from picture shadows. Pick clear film if available."
            }
        };
        let unit = if self.frames == 1 { "frame" } else { "frames" };
        let mut status = format!("Analyzed {} {unit}. {calibration}", self.frames);
        match self.balance_source {
            BalanceSource::LowChromaSpread => status
                .push_str(" Used statistical white balance; little measured colour variation."),
            BalanceSource::NoPhotoVotes => {
                status.push_str(" Used statistical white balance; no photo votes.")
            }
            BalanceSource::PhotoVotes(votes) if votes != self.frames => {
                status.push_str(&format!(
                    " Shared WB used {votes}/{} photo votes.",
                    self.frames
                ));
            }
            BalanceSource::PhotoVotes(_) => {}
        }
        status
    }
}

/// Document services captured for one invocation. The settings and sampling
/// areas themselves are captured when fitting is confirmed.
pub(super) struct Inputs {
    pub regions: spatial::Regions,
    pub photo_analysis: photo_analysis::Access,
    pub correction: correction::Handle,
    pub sources: Option<Arc<dyn SourceProvider>>,
    pub sampling_inputs: Sampler,
    pub gpu: Option<GpuHandles>,
}

pub(super) struct Analyze<T: ?Sized> {
    viewer: viewer::Handle,
    writer: Writer,
    tools: tool::Tools<T>,
    installation: RefCell<tool::Installation<T>>,
    decision: RefCell<Option<Task<()>>>,
    #[cfg(test)]
    fixture: RefCell<std::rc::Weak<RefCell<AnalyzeTool>>>,
    #[cfg(test)]
    pub workers: Rc<testing::Workers>,
}

impl<T: ?Sized> Drop for Analyze<T> {
    fn drop(&mut self) {
        self.installation.get_mut().dismiss();
    }
}

pub(super) enum Event {
    Started,
    Reviewing,
    Finished { accepted: bool },
}

impl<T: ?Sized + tool::Surface> Analyze<T> {
    pub(super) fn new(viewer: viewer::Handle, writer: Writer, tools: tool::Tools<T>) -> Rc<Self> {
        Rc::new(Self {
            viewer,
            writer,
            tools,
            installation: Default::default(),
            decision: Default::default(),
            #[cfg(test)]
            fixture: Default::default(),
            #[cfg(test)]
            workers: Default::default(),
        })
    }

    pub(super) fn is_active(&self) -> bool {
        self.installation.borrow().is_active()
    }

    fn available(&self) -> Option<Arc<Document>> {
        let document = self.writer.reader().accepted().ok()?;
        let id = self.viewer.id()?;
        (self.tools.is_live()
            && document.project.input.capabilities().roll_analysis
            && document.project.contains_source(id))
        .then_some(document)
    }

    /// Return an immediate transition to the caller. Later transitions, including
    /// installation after a confirmation dialog, arrive through `notify`.
    pub(super) fn start<'s>(
        self: &Rc<Self>,
        mode: Mode,
        inputs: Inputs,
        cx: &Context<'s>,
        notify: impl Fn(Event) + Clone + 's,
    ) -> Option<Event> {
        let document = self.available()?;
        if !cx.input_available() {
            return None;
        }
        if mode == Mode::Automatic && replaces_photos(&document) {
            let response = cx.dialog(|context, id, escape| {
                ui::DecisionDialog::new(
                    "Replace Photo edits?",
                    "Analyzing the roll replaces Photo adjustments on every photo, including local layers and masks. You can undo the result.",
                    "Analyze roll",
                ).destructive().show(context, id, escape)
            });
            let owner = Rc::downgrade(self);
            let task = cx.spawn(async move |cx| {
                if response.await == Ok(ui::DialogChoice::Confirm)
                    && cx.wait_for_dialogs().await.is_some()
                    && let Some(owner) = owner.upgrade()
                    && owner.available().is_some()
                    && cx.input_available()
                    && let Some(event) = owner.launch(Some(document), inputs, &cx, notify.clone())
                {
                    notify(event);
                }
            });
            self.decision.replace(task);
            return None;
        }
        let automatic = (mode == Mode::Automatic).then_some(document);
        self.launch(automatic, inputs, cx, notify)
    }

    fn launch<'s>(
        &self,
        automatic: Option<Arc<Document>>,
        inputs: Inputs,
        cx: &Context<'s>,
        notify: impl Fn(Event) + Clone + 's,
    ) -> Option<Event> {
        let stop = Cancellation::default();
        let regions = inputs.regions.prepare_with_cancel(cx, stop.clone())?;
        let operation = self.operation(inputs, cx, Phase::Regions(stop));
        let workflow = operation.clone();
        let context = cx.clone();
        let review = notify.clone();
        let confirmation = async move |receipt: &tool::Installation<T>| {
            regions.await?;
            // A cache hit does not reserve input between installation and this poll.
            if !receipt.is_active() || !context.input_available() {
                return None;
            }
            let document = workflow.capture()?;
            let activity = workflow.begin_preparation(&context)?;
            workflow
                .sampling_review(document, activity, automatic, &context, receipt, review)
                .await
        };
        self.install(operation, cx, confirmation, notify)?;
        Some(Event::Started)
    }

    fn operation(&self, inputs: Inputs, cx: &Context<'_>, phase: Phase) -> Rc<Operation> {
        Rc::new(Operation {
            viewer: self.viewer.clone(),
            writer: self.writer.clone(),
            inputs,
            activities: cx.activities(),
            phase: RefCell::new(phase),
            cancelled: Cancellation::default(),
            #[cfg(test)]
            workers: self.workers.clone(),
            #[cfg(test)]
            activity: RefCell::default(),
        })
    }

    fn install<'s>(
        &self,
        operation: Rc<Operation>,
        cx: &Context<'s>,
        confirmation: impl AsyncFnOnce(&tool::Installation<T>) -> Option<Confirmation> + 's,
        notify: impl Fn(Event) + 's,
    ) -> Option<()> {
        let (send, receive) = oneshot::channel::<tool::Installation<T>>();
        let workflow = operation.clone();
        let retire = workflow.cancelled.cancel_on_drop();
        let task = cx.spawn(async move |cx| {
            let _retire = retire;
            let Ok(receipt) = receive.await else { return };
            if !receipt.is_active() {
                return;
            }

            let mut accepted = false;
            if let Some(confirmation) = confirmation(&receipt).await {
                if !receipt.is_active() {
                    return;
                }
                let result = workflow.fit(&confirmation).await;
                if !receipt.is_active() {
                    return;
                }
                accepted = accept(
                    &workflow.writer,
                    &cx.status_handle(),
                    &confirmation.request,
                    result,
                    workflow.cancelled.is_cancelled(),
                );
            }
            if receipt.dismiss() {
                notify(Event::Finished { accepted });
                cx.request_repaint();
            }
        })?;
        let tool = Rc::new(RefCell::new(AnalyzeTool {
            operation,
            view: Default::default(),
            _task: task,
        }));
        #[cfg(test)]
        let fixture = Rc::downgrade(&tool);
        let receipt = T::install_tool(&self.tools, tool)?;
        #[cfg(test)]
        self.fixture.replace(fixture);
        self.installation.replace(receipt.clone());
        send.send(receipt).ok()
    }
}

#[derive(Default)]
struct ReviewView {
    visit: std::sync::Weak<()>,
    drag: AreaDrag,
    viewport: Viewport,
}

struct AnalyzeTool {
    operation: Rc<Operation>,
    view: ReviewView,
    _task: Task<()>,
}

impl Drop for AnalyzeTool {
    fn drop(&mut self) {
        self.operation.cancelled.cancel();
    }
}

impl tool::Tool for AnalyzeTool {
    fn presentation(&self) -> tool::Presentation {
        let phase = self.operation.phase.borrow();
        let reviewing = phase.review().is_some();
        let selected = phase.review().is_some_and(Review::has_selection);
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Analyze,
                title: "Analyze",
            },
            actions: tool::Actions::Confirm(tool::Primary {
                label: "Analyze roll".into(),
                enabled: !self.operation.activities.has_modal()
                    && !phase.fitting()
                    && selected
                    && self.operation.viewer.id().is_some(),
            }),
            warning: (reviewing
                && self
                    .operation
                    .writer
                    .reader()
                    .accepted()
                    .is_ok_and(|doc| replaces_photos(&doc)))
            .then(|| {
                "Analyze replaces your Photo edits and removes local layers and masks.".into()
            }),
            guidance: (reviewing && !selected).then_some("Draw inside the film borders."),
            help: "Draw inside the picture, excluding borders. The same relative area is used on every scan.",
            navigation_help: None,
            fit_label: "Fit",
            inspection: if reviewing {
                viewer_ui::Inspection::Source
            } else {
                viewer_ui::Inspection::Photograph
            },
        }
    }

    fn drawer(&mut self, _: &mut ui::DrawerBody<'_>, _: &Context<'_>) {}

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        cx: &Context<'_>,
    ) -> Option<canvas::Paint> {
        let viewer = &self.operation.viewer;
        let selected = viewer.drawable_composition()?;
        if self.operation.phase.borrow().review().is_none() {
            let layout = viewer.navigate(canvas, selected)?;
            let displayed = viewer.paint(canvas, layout.view(), &cx.executor());
            return Some(canvas::Paint { layout, displayed });
        }
        let visit = viewer.lifetime()?;
        if !self.view.visit.ptr_eq(&visit) {
            self.view = ReviewView {
                visit,
                ..Default::default()
            };
        }
        let view = AreaView::new(
            canvas,
            &mut self.view.viewport,
            selected.uncropped(),
            cx.has_modal(),
        );
        let layout = view.layout;
        let id = viewer.id()?;
        let drag = &mut self.view.drag;
        let region = self.operation.selected_region(id);
        if let Some(AreaChange::Area(region)) = view.select(drag, region, Selection::CanvasArea)
            && let Err(error) = self.operation.edit_region(id, region)
        {
            cx.status(format!("Cannot set picture area: {error}"));
        }
        let region = self.operation.selected_region(id);
        view.show_cursor(drag, region);
        let displayed = viewer.paint_source(canvas, layout.view(), &cx.executor());
        if let Some(region) = region {
            paint_review_area(canvas.ui, layout, region);
        }
        Some(canvas::Paint { layout, displayed })
    }

    fn roll_preview(&self) -> tool::RollPreview {
        let mut preview = tool::RollPreview::default();
        let phase = self.operation.phase.borrow();
        let Some(review) = phase.review() else {
            return preview;
        };
        let Ok(document) = self.operation.writer.reader().accepted() else {
            return preview;
        };
        let selected = self.operation.viewer.selected();
        for row in &review.approved.entries {
            let Ok(source) = document.project.source(row.source) else {
                continue;
            };
            if let Ok(composition) =
                viewer::source_composition(&document, selected.as_ref(), source, row.active)
            {
                preview
                    .images
                    .compositions
                    .push((row.source, composition.uncropped()));
            }
            preview.images.sources.push(row.source);
            if let Some(quad) = row.areas.picture {
                preview.outlines.push((row.source, quad));
            }
        }
        preview
    }

    fn action(&mut self, action: tool::Action, cx: &Context<'_>) -> tool::Outcome {
        match action {
            tool::Action::Primary => {
                self.operation.confirm(cx);
                tool::Outcome::Stay
            }
            tool::Action::Dismiss => self.operation.cancel(cx),
        }
    }
}

#[cfg_attr(test, derive(Clone))]
pub(super) struct Review {
    pub approved: Approved,
}

impl Review {
    fn has_selection(&self) -> bool {
        self.approved
            .entries
            .iter()
            .any(|entry| entry.areas.picture.is_some())
    }

    fn set_picture(&mut self, source: SourceId, region: Coverage) -> Result<(), Error> {
        let Some(origin) = self.approved.entry(source) else {
            return Err(Error::UnusableSample("photo is outside the prepared roll"));
        };
        let from = origin.active;
        region.bounds(from)?;
        let corners = region.corners().map(|p| p.0);
        // Keep the draft in scan coordinates: photo orientation and crop are independent edits.
        let mapped = self
            .approved
            .entries
            .iter()
            .map(|entry| {
                let to = entry.active;
                if to == from {
                    return Ok(region);
                }
                Areas::coverage(corners.map(|[x, y]| {
                    [
                        f64::from(to.x)
                            + (x - f64::from(from.x)) / f64::from(from.width) * f64::from(to.width),
                        f64::from(to.y)
                            + (y - f64::from(from.y)) / f64::from(from.height)
                                * f64::from(to.height),
                    ]
                }))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        for (row, area) in self.approved.entries.iter_mut().zip(mapped) {
            // A drag can change the starting corner or winding without changing the footprint.
            if !row
                .areas
                .picture
                .is_some_and(|old| area.corners().iter().all(|p| old.contains(&p.0)))
            {
                row.areas.edit_picture(area);
            }
        }
        Ok(())
    }
}

fn review_label(canvas: egui::Rect, q: [egui::Pos2; 4]) -> egui::Rect {
    let p = egui::Rect::from_points(&q).min + egui::vec2(5., 4.);
    let p = egui::pos2(
        p.x.clamp(
            canvas.left() + 4.,
            (canvas.right() - 54.).max(canvas.left() + 4.),
        ),
        p.y.clamp(
            canvas.top() + 4.,
            (canvas.bottom() - 18.).max(canvas.top() + 4.),
        ),
    );
    egui::Rect::from_min_size(p, egui::vec2(50., 14.))
}

fn paint_review_area(ui: &egui::Ui, geometry: CanvasLayout, coverage: Coverage) {
    let canvas = geometry.canvas;
    let painter = ui.painter().with_clip_rect(canvas);
    let points = coverage
        .corners()
        .map(|p| geometry.screen_point(egui::pos2(p.0[0] as f32, p.0[1] as f32)));
    let stroke = ui.visuals().selection.stroke;
    painter.add(egui::Shape::closed_line(
        points.to_vec(),
        egui::Stroke::new(3., egui::Color32::from_black_alpha(180)),
    ));
    painter.add(egui::Shape::closed_line(points.to_vec(), stroke));
    for p in points {
        painter.rect_filled(
            egui::Rect::from_center_size(p, egui::vec2(8., 8.)),
            0.,
            egui::Color32::from_black_alpha(180),
        );
        painter.rect_filled(
            egui::Rect::from_center_size(p, egui::vec2(6., 6.)),
            0.,
            stroke.color,
        );
    }
    let point = review_label(canvas, points).min;
    for (offset, color) in [
        (egui::vec2(1., 1.), egui::Color32::BLACK),
        (egui::Vec2::ZERO, stroke.color),
    ] {
        painter.text(
            point + offset,
            egui::Align2::LEFT_TOP,
            "Picture",
            egui::FontId::proportional(11.),
            color,
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Automatic,
    Manual,
}

async fn prepare_review(
    document: Document,
    cancelled: Cancellation,
    progress: impl FnMut(usize, usize) + Send + 'static,
) -> Result<Option<Approved>, Error> {
    let stopped = cancelled.clone();
    background::compute(&cancelled, move || {
        assemble_review(&document, || stopped.is_cancelled(), progress)
    })
    .await
    .map(Option::flatten)
}

enum Phase {
    Regions(Cancellation),
    Preparing,
    Manual {
        review: Review,
        // Keep displaying the confirmed areas while the captured request is fitting.
        decision: Option<oneshot::Sender<Confirmation>>,
    },
    AutomaticFit,
}

impl Phase {
    fn review(&self) -> Option<&Review> {
        match self {
            Self::Manual { review, .. } => Some(review),
            _ => None,
        }
    }

    fn fitting(&self) -> bool {
        matches!(
            self,
            Self::AutomaticFit | Self::Manual { decision: None, .. }
        )
    }
}

struct Operation {
    phase: RefCell<Phase>,
    cancelled: Cancellation,
    viewer: viewer::Handle,
    writer: Writer,
    activities: activity::Handle,
    inputs: Inputs,
    #[cfg(test)]
    workers: Rc<testing::Workers>,
    #[cfg(test)]
    activity: RefCell<Option<ActivityReporter>>,
}

struct Confirmation {
    request: Request,
    activity: Activity,
    correction: Result<correction::Resources, String>,
}

impl Operation {
    fn capture(&self) -> Option<Document> {
        let mut document = (*self.writer.reader().accepted().ok()?).clone();
        document.spatial_metadata = self.inputs.regions.evidence().ready()?;
        Some(document)
    }

    fn cancel(&self, cx: &Context<'_>) -> tool::Outcome {
        let message = match &*self.phase.borrow() {
            Phase::Regions(stop) => {
                stop.cancel();
                "Analysis cancelled; grade unchanged"
            }
            Phase::Manual {
                decision: Some(_), ..
            } => "Analysis review cancelled; grade unchanged",
            Phase::Preparing | Phase::AutomaticFit | Phase::Manual { decision: None, .. } => {
                self.cancelled.cancel();
                cx.status_handle().set("Cancelling analysis…");
                return tool::Outcome::Stay;
            }
        };
        cx.status_handle().set(message);
        tool::Outcome::Finish
    }

    fn selected_region(&self, id: SourceId) -> Option<Coverage> {
        let phase = self.phase.borrow();
        let row = phase.review()?.approved.entry(id)?;
        Areas::coverage(row.areas.picture?).ok()
    }

    fn edit_region(&self, source: SourceId, region: Coverage) -> Result<(), Error> {
        if let Phase::Manual {
            review,
            decision: Some(_),
        } = &mut *self.phase.borrow_mut()
        {
            review.set_picture(source, region)?;
        }
        Ok(())
    }

    fn open_review(&self, approved: Approved, cx: &Context<'_>) -> oneshot::Receiver<Confirmation> {
        let (decision, result) = oneshot::channel();
        *self.phase.borrow_mut() = Phase::Manual {
            review: Review { approved },
            decision: Some(decision),
        };
        #[cfg(test)]
        self.activity.take();
        cx.status("Set picture area for roll");
        result
    }

    fn confirm(&self, cx: &Context<'_>) {
        if !cx.input_available() || self.viewer.id().is_none() {
            return;
        }
        let Some(document) = self.capture() else {
            return;
        };
        let request = {
            let phase = self.phase.borrow();
            let Phase::Manual {
                review,
                decision: Some(_),
            } = &*phase
            else {
                return;
            };
            if !review.has_selection() {
                return;
            }
            if let Err(error) = verify_areas(&document, &review.approved) {
                cx.status_handle()
                    .set(format!("Cannot analyze: {error}. Grade unchanged."));
                return;
            }
            Request {
                document,
                areas: review.approved.clone(),
            }
        };
        let Some(confirmation) = self.begin_fit(request, cx) else {
            return;
        };
        let decision = match &mut *self.phase.borrow_mut() {
            Phase::Manual { decision, .. } => decision.take(),
            _ => None,
        };
        if let Some(decision) = decision {
            let _ = decision.send(confirmation);
        }
    }

    fn activity(&self, title: &'static str, cx: &Context<'_>) -> Option<Activity> {
        let options = ActivityOptions::new(title).modal().cancellable(
            "Cancel analysis",
            "Cancelling analysis…",
            self.cancelled.clone(),
        );
        let activity = cx.activity(options)?;
        #[cfg(test)]
        self.activity.replace(Some(activity.reporter()));
        cx.status(title);
        Some(activity)
    }

    fn begin_preparation(&self, cx: &Context<'_>) -> Option<Activity> {
        *self.phase.borrow_mut() = Phase::Preparing;
        self.activity("Preparing analysis areas…", cx)
    }

    fn begin_fit(&self, request: Request, cx: &Context<'_>) -> Option<Confirmation> {
        let activity = self.activity("Analyzing roll…", cx)?;
        activity.progress(0, request.areas.entries.len());
        let correction = self
            .inputs
            .correction
            .resolve(request.document.project.input.flat_field());
        Some(Confirmation {
            request,
            activity,
            correction,
        })
    }

    async fn sampling_review<T: ?Sized>(
        &self,
        document: Document,
        activity: Activity,
        automatic: Option<Arc<Document>>,
        cx: &Context<'_>,
        receipt: &tool::Installation<T>,
        notify: impl Fn(Event),
    ) -> Option<Confirmation> {
        let cancelled = &self.cancelled;
        let produced = activity.reporter();
        let result = async {
            #[cfg(test)]
            if let Some(work) = self.workers.preparation.take() {
                return work(document, cancelled.clone()).await;
            }
            prepare_review(document, cancelled.clone(), move |done, total| {
                produced.progress(done, total)
            })
            .await
            .map_err(|error| error.to_string())
        }
        .await;
        drop(activity);
        if !receipt.is_active() {
            return None;
        }
        let mut approved = match result {
            Ok(Some(approved)) if !cancelled.is_cancelled() => approved,
            Err(error) if !cancelled.is_cancelled() => {
                cx.status(format!(
                    "Area preparation failed: {error}. Grade unchanged."
                ));
                return None;
            }
            _ => {
                cx.status("Analysis-area preparation cancelled; grade unchanged");
                return None;
            }
        };
        let Some(consent) = automatic.filter(|_| {
            approved
                .entries
                .iter()
                .any(|entry| entry.areas.picture.is_some())
        }) else {
            for row in &mut approved.entries {
                row.areas.picture = None;
            }
            let decision = self.open_review(approved, cx);
            notify(Event::Reviewing);
            return decision.await.ok();
        };

        let document = self.capture()?;
        if let Err(error) = verify_areas(&document, &approved)
            .and_then(|()| verify_replacement(&consent.project, &document.project))
        {
            cx.status(format!("Cannot analyze: {error}. Grade unchanged."));
            return None;
        }
        *self.phase.borrow_mut() = Phase::AutomaticFit;
        self.begin_fit(
            Request {
                document,
                areas: approved,
            },
            cx,
        )
    }

    async fn fit(&self, confirmation: &Confirmation) -> Result<Option<Box<Outcome>>, String> {
        let request = &confirmation.request;
        let cancelled = &self.cancelled;
        #[cfg(test)]
        if let Some(work) = self.workers.fit.take() {
            return work(request.clone(), cancelled.clone()).await;
        }
        let sources = self
            .inputs
            .sources
            .clone()
            .ok_or("Source provider unavailable")?;
        let GpuHandles { evaluation, queue } =
            self.inputs.gpu.clone().ok_or("GPU resources unavailable")?;
        let resources = fit::Resources {
            correction: confirmation.correction.clone()?,
            #[cfg(test)]
            hold_correction: None,
            sources,
            sampling_inputs: self.inputs.sampling_inputs.clone(),
        };
        let Some(estimate) = self
            .inputs
            .photo_analysis
            .estimate(
                request.clone(),
                evaluation,
                queue,
                resources,
                cancelled,
                Some(confirmation.activity.reporter()),
            )
            .await?
        else {
            return Ok(None);
        };
        let stop = cancelled.clone();
        let worker_request = request.clone();
        background::compute(cancelled, move || {
            Outcome::from_estimate(&worker_request, &estimate, || stop.is_cancelled())
        })
        .await
        .map_err(|error| error.to_string())
        .map(|result| result.flatten().map(Box::new))
    }
}
