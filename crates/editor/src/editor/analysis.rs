use super::source_sampling::Sampler;
use super::*;
use crate::source::SourceProvider;
use crate::{background, cancellation::Cancellation, scan_regions::Areas, viewport::CanvasLayout};
use canvas::area::{AreaChange, AreaDrag, AreaView, Selection};
use futures_channel::oneshot;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::{cell::RefCell, rc::Rc};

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
pub(super) mod testing;
#[cfg(test)]
mod workflow_tests;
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

impl Editor {
    pub(super) fn analysis_replaces_photos(&self) -> bool {
        self.document
            .accepted()
            .project
            .sources
            .iter()
            .any(|source| {
                source
                    .adjustment_layers
                    .as_ref()
                    .is_some_and(|layers| !layers.is_default_global())
            })
    }

    fn can_request_analysis(&self) -> bool {
        !self.interaction_blocked()
            && !self.document.accepted().project.sources.is_empty()
            && self.document.visit.current_source.is_some()
    }

    pub(super) fn accept_analysis(
        &mut self,
        snapshot: &Request,
        result: Result<Option<Box<Outcome>>, String>,
        cancelled: bool,
    ) {
        if cancelled {
            self.status.set("Analysis cancelled");
            return;
        }
        match result {
            Ok(Some(outcome)) => {
                if let Err(error) = verify(snapshot) {
                    self.status
                        .set(format!("Analysis discarded: {error}; grade unchanged"));
                    return;
                }
                let mut transaction = match self.edit_project("Analyze roll") {
                    Ok(edit) => edit,
                    Err(error) => {
                        self.status.set(format!("Analysis rejected: {error}"));
                        return;
                    }
                };
                if let Err(error) = transaction
                    .try_update(|project| outcome.grade.apply(project))
                    .and_then(|()| self.commit_project(transaction))
                {
                    self.status.set(format!("Analysis rejected: {error}"));
                    return;
                }
                self.document.visit.adjustment_layers = AdjustmentLayerEditor::default();
                self.document.source = false;

                let calibration = match outcome.base_source {
                    BaseSource::Rebate => "Adjust normally; re-pick Dmin if needed.",
                    BaseSource::PictureShadows => {
                        "Estimated Dmin from picture shadows. Pick clear film if available."
                    }
                };
                let unit = if outcome.frames == 1 {
                    "frame"
                } else {
                    "frames"
                };
                let mut status = format!("Analyzed {} {unit}. {calibration}", outcome.frames);
                match outcome.balance_source {
                    BalanceSource::LowChromaSpread => status.push_str(
                        " Used statistical white balance; little measured colour variation.",
                    ),
                    BalanceSource::NoPhotoVotes => {
                        status.push_str(" Used statistical white balance; no photo votes.")
                    }
                    BalanceSource::PhotoVotes(votes) if votes != outcome.frames => {
                        status.push_str(&format!(
                            " Shared WB used {votes}/{} photo votes.",
                            outcome.frames
                        ));
                    }
                    BalanceSource::PhotoVotes(_) => {}
                }
                self.status.set(status);
            }
            Ok(None) => self.status.set("Analysis cancelled"),
            Err(error) => self
                .status
                .set(format!("Analysis failed: {error}. Grade unchanged.")),
        }
    }
}

#[derive(Default)]
pub(super) struct ReviewView {
    drag: AreaDrag,
    pub viewport: Viewport,
}

#[derive(Default)]
pub(super) struct State {
    installation: tool::Installation,
    #[cfg(test)]
    operation: std::rc::Weak<Operation>,
}

impl State {
    pub(super) fn is_active(&self) -> bool {
        self.installation.is_active()
    }
}

// The continuation can share the draft, but only the installation keeps the task alive.
struct AnalyzeTool {
    operation: Rc<Operation>,
    _task: crate::application::Task<()>,
}

impl Drop for AnalyzeTool {
    fn drop(&mut self) {
        self.operation.cancelled.cancel();
    }
}

impl tool::Tool for AnalyzeTool {
    fn presentation(&self, editor: &Editor) -> tool::Presentation {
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
                enabled: !editor.interaction_blocked()
                    && !phase.fitting()
                    && selected
                    && editor.document.visit.current_source.is_some(),
            }),
            warning: (reviewing && editor.analysis_replaces_photos()).then(|| {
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

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        selected: Option<Composition>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        if self.operation.phase.borrow().review().is_none() {
            return Some(editor.show_photograph(canvas, selected?, cx));
        }
        let composition = selected?.uncropped();
        let blocked = editor.interaction_blocked();
        let viewport = &mut editor.document.visit.analysis_view.viewport;
        let view = AreaView::new(canvas, viewport, composition, blocked);
        let layout = view.layout;
        let source = editor.document.visit.current_source;
        let drag = &mut editor.document.visit.analysis_view.drag;
        let region = source.and_then(|id| self.operation.selected_region(id));
        if let Some(AreaChange::Area(region)) = view.select(drag, region, Selection::CanvasArea)
            && let Some(id) = source
            && let Err(error) = self.operation.edit_region(id, region)
        {
            editor
                .status
                .set(format!("Cannot set picture area: {error}"));
        }
        let region = source.and_then(|id| self.operation.selected_region(id));
        view.show_cursor(drag, region);

        editor.paint_inspection(canvas, layout.view(), cx);
        if let Some(region) = region {
            paint_review_area(canvas.ui, layout, region);
        }
        Some(layout)
    }

    fn roll_preview(&self, editor: &Editor) -> tool::RollPreview {
        let mut preview = tool::RollPreview::default();
        let phase = self.operation.phase.borrow();
        let Some(review) = phase.review() else {
            return preview;
        };
        let document = editor.document.accepted();
        for row in &review.approved.entries {
            let Ok(source) = document.project.source(row.source) else {
                continue;
            };
            if let Ok(area) = editor.document.source_area(row.source)
                && let Ok(composition) = editor.source_composition(source, area)
            {
                preview
                    .images
                    .compositions
                    .push((row.source, composition.uncropped()));
            }
            preview.images.sources.push((
                row.source,
                editor
                    .source_parameters_for(source, editor.source_exposure)
                    .map_err(|error| error.to_string()),
            ));
            if let Some(quad) = row.areas.picture {
                preview.outlines.push((row.source, quad));
            }
        }
        preview
    }

    fn action(&mut self, action: tool::Action, editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        match action {
            tool::Action::Primary => self.operation.confirm(editor),
            tool::Action::Dismiss => self.operation.cancel(editor),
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
enum Mode {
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
    Regions,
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
    #[cfg(test)]
    activity: RefCell<Option<ActivityReporter>>,
}

impl Operation {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            phase: RefCell::new(Phase::Regions),
            cancelled: Cancellation::default(),
            #[cfg(test)]
            activity: RefCell::default(),
        })
    }

    fn start<'scope>(
        self: Rc<Self>,
        editor: &mut Editor,
        cx: &UiContext<'scope, Editor>,
        confirmation: impl Future<Output = Option<Confirmation>> + 'scope,
    ) {
        let cancelled = self.cancelled.clone();
        let retire = cancelled.cancel_on_drop();
        let Some(task) = cx.spawn(move |cx| async move {
            let _retire = retire;
            if let Some(Confirmation { request, fit }) = confirmation.await {
                fit_and_accept(request, fit, cancelled, &cx).await;
            }
            cx.update(Editor::end_tool);
        }) else {
            editor.cancel_spatial();
            return;
        };

        #[cfg(test)]
        let operation = Rc::downgrade(&self);
        let tool = AnalyzeTool {
            operation: self,
            _task: task,
        };
        let installation = editor.document.tools.install(tool);
        editor.document.analysis = State {
            installation,
            #[cfg(test)]
            operation,
        };
    }

    fn cancel(&self, editor: &mut Editor) {
        match &*self.phase.borrow() {
            Phase::Regions => {
                editor.cancel_spatial();
                editor.status.set("Analysis cancelled; grade unchanged");
                editor.end_tool();
            }
            Phase::Manual {
                decision: Some(_), ..
            } => {
                editor
                    .status
                    .set("Analysis review cancelled; grade unchanged");
                editor.end_tool();
            }
            Phase::Preparing | Phase::AutomaticFit | Phase::Manual { decision: None, .. } => {
                self.cancelled.cancel();
                editor.status.set("Cancelling analysis…");
            }
        }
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

    fn open_review(
        &self,
        editor: &mut Editor,
        approved: Approved,
    ) -> oneshot::Receiver<Confirmation> {
        editor.inspector_tab = crate::editor::ui::InspectorTab::Conversion;
        editor.document.visit.analysis_view = ReviewView::default();
        editor.document.visit.analysis_view.viewport.fit();
        editor.status.set("Set picture area for roll");
        let (decision, result) = oneshot::channel();
        *self.phase.borrow_mut() = Phase::Manual {
            review: Review { approved },
            decision: Some(decision),
        };
        #[cfg(test)]
        self.activity.take();
        result
    }

    fn confirm(&self, editor: &mut Editor) {
        if editor.interaction_blocked() {
            return;
        }
        let (request, decision) = {
            let mut phase = self.phase.borrow_mut();
            let Phase::Manual { review, decision } = &mut *phase else {
                return;
            };
            if !review.has_selection() {
                return;
            }
            let document = editor.document.capture();
            if let Err(error) = verify_areas(&document, &review.approved) {
                editor
                    .status
                    .set(format!("Cannot analyze: {error}. Grade unchanged."));
                return;
            }
            let Some(decision) = decision.take() else {
                return;
            };
            let request = Request {
                document,
                areas: review.approved.clone(),
            };
            (request, decision)
        };
        let fit = self.begin_analysis_fit(editor, request.areas.entries.len());
        let _ = decision.send(Confirmation { request, fit });
    }

    fn begin_analysis_preparation(&self, editor: &mut Editor) -> Activity {
        let activity = editor.activities.start(
            ActivityOptions::new("Preparing analysis areas…")
                .modal()
                .cancellable(
                    "Cancel analysis",
                    "Cancelling analysis…",
                    self.cancelled.clone(),
                ),
        );
        #[cfg(test)]
        {
            *self.activity.borrow_mut() = Some(activity.reporter());
        }
        *self.phase.borrow_mut() = Phase::Preparing;
        editor.status.set("Preparing analysis areas…");
        activity
    }

    fn automatic_fit(&self, editor: &mut Editor, request: Request) -> Confirmation {
        *self.phase.borrow_mut() = Phase::AutomaticFit;
        let fit = self.begin_analysis_fit(editor, request.areas.entries.len());
        Confirmation { request, fit }
    }

    fn begin_analysis_fit(&self, editor: &mut Editor, total: usize) -> FitInput {
        let options = ActivityOptions::new("Analyzing roll…").modal().cancellable(
            "Cancel analysis",
            "Cancelling analysis…",
            self.cancelled.clone(),
        );
        let activity = editor.activities.start(options);
        #[cfg(test)]
        {
            *self.activity.borrow_mut() = Some(activity.reporter());
        }
        activity.progress(0, total);
        editor.status.set("Analyzing roll…");
        FitInput {
            activity,
            photo_analysis: editor.document.photo_analysis.access(),
            correction: editor.correction(),
            sources: editor.source_provider(),
            sampling_inputs: editor.document.sampling_inputs.access(),
        }
    }
}

struct FitInput {
    activity: Activity,
    photo_analysis: super::photo_analysis::Access,
    correction: super::correction::Resources,
    sources: Option<Arc<dyn SourceProvider>>,
    sampling_inputs: Sampler,
}

struct Confirmation {
    request: Request,
    fit: FitInput,
}

async fn sampling_review(
    document: Document,
    activity: Activity,
    operation: Rc<Operation>,
    mode: Mode,
    cx: UiContext<'_, Editor>,
) -> Option<Confirmation> {
    let cancelled = &operation.cancelled;
    let produced = activity.reporter();
    let result = async {
        #[cfg(test)]
        if let Some(work) = cx
            .update(|editor| editor.document.analysis_preparation_work.take())
            .flatten()
        {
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
    let mut approved = cx.update(|editor| match result {
        Ok(Some(approved)) if !cancelled.is_cancelled() => Some(approved),
        Err(error) if !cancelled.is_cancelled() => {
            editor.status.set(format!(
                "Area preparation failed: {error}. Grade unchanged."
            ));
            None
        }
        _ => {
            editor
                .status
                .set("Analysis-area preparation cancelled; grade unchanged");
            None
        }
    })??;
    if mode == Mode::Manual
        || !approved
            .entries
            .iter()
            .any(|entry| entry.areas.picture.is_some())
    {
        for row in &mut approved.entries {
            row.areas.picture = None;
        }
        let decision = cx.update(|editor| operation.open_review(editor, approved))?;
        return decision.await.ok();
    }
    cx.update(|editor| {
        let document = editor.document.capture();
        if let Err(error) = verify_areas(&document, &approved) {
            editor
                .status
                .set(format!("Cannot analyze: {error}. Grade unchanged."));
            return None;
        }
        let request = Request {
            document,
            areas: approved,
        };
        Some(operation.automatic_fit(editor, request))
    })?
}

async fn fit_and_accept(
    request: analysis::Request,
    fit: FitInput,
    cancelled: Cancellation,
    cx: &UiContext<'_, Editor>,
) {
    let FitInput {
        activity,
        photo_analysis,
        correction,
        sources,
        sampling_inputs,
    } = fit;
    let produced = activity.reporter();
    let result = async {
        #[cfg(test)]
        if let Some(work) = cx
            .update(|editor| editor.document.analysis_fit_work.take())
            .flatten()
        {
            return work(request.clone(), cancelled.clone()).await;
        }
        let sources = sources.ok_or("Source provider unavailable")?;
        let crate::editor::GpuHandles { evaluation, queue } = cx
            .read(|editor| editor.gpu.clone())
            .ok_or("GPU resources unavailable")?;
        let resources = fit::Resources {
            correction,
            #[cfg(test)]
            hold_correction: None,
            sources,
            sampling_inputs,
        };
        let Some(estimate) = photo_analysis
            .estimate(
                request.clone(),
                evaluation,
                queue,
                resources,
                &cancelled,
                Some(produced),
            )
            .await?
        else {
            return Ok(None);
        };
        let stop = cancelled.clone();
        let worker_request = request.clone();
        background::compute(&cancelled, move || {
            Outcome::from_estimate(&worker_request, &estimate, || stop.is_cancelled())
        })
        .await
        .map_err(|error| error.to_string())
        .map(|result| result.flatten().map(Box::new))
    }
    .await;
    drop(activity);
    cx.update(|editor| {
        editor.accept_analysis(&request, result, cancelled.is_cancelled());
    });
}

impl Editor {
    pub(super) fn request_analysis(&mut self, cx: &UiContext<'_, Self>) {
        if !self.tool_start_available() || !self.can_request_analysis() {
            return;
        }
        if !self.analysis_replaces_photos() {
            self.start_analysis(Mode::Automatic, cx);
            return;
        }
        let response = self.dialogs.show(|context, id, escape| {
            ui::DecisionDialog::new(
                "Replace Photo edits?",
                "Analyzing the roll replaces Photo adjustments on every photo, including local layers and masks. You can undo the result.",
                "Analyze roll",
            ).destructive().show(context, id, escape)
        });
        self.document.dialog_action = cx.spawn(move |cx| async move {
            if response.await == Ok(ui::DialogChoice::Confirm) {
                cx.update(|editor| editor.start_analysis(Mode::Automatic, &cx));
            }
        });
    }

    pub(super) fn request_manual_analysis(&mut self, cx: &UiContext<'_, Self>) {
        self.start_analysis(Mode::Manual, cx);
    }

    fn start_analysis(&mut self, mode: Mode, cx: &UiContext<'_, Self>) {
        if !self.prepare_tool() {
            return;
        }
        if !self.can_request_analysis() {
            return;
        }
        let Some(regions) = self.prepare_regions(cx) else {
            return;
        };
        let operation = Operation::new();
        let workflow = operation.clone();
        let access = cx.clone();
        operation.start(self, cx, async move {
            regions.await?;
            let (document, activity) = access.update(|editor| {
                (
                    editor.document.capture(),
                    workflow.begin_analysis_preparation(editor),
                )
            })?;
            sampling_review(document, activity, workflow, mode, access).await
        });
    }
}
