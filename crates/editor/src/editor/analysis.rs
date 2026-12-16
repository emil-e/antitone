use super::source_sampling::Sampler;
use super::*;
use crate::source::SourceProvider;
use crate::{background, cancellation::Cancellation, scan_regions::Areas, viewport::CanvasLayout};
use canvas::area::{AreaChange, AreaDrag, AreaView, Selection};
use futures_channel::oneshot;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};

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
        self.document.project.sources.iter().any(|source| {
            source
                .adjustment_layers
                .as_ref()
                .is_some_and(|layers| !layers.is_default_global())
        })
    }

    fn can_request_analysis(&self) -> bool {
        !self.interaction_blocked()
            && !self.document.project.sources.is_empty()
            && self.document.visit.current_source.is_some()
    }

    pub(super) fn accept_analysis(
        &mut self,
        snapshot: &Request,
        result: Result<Option<Box<Outcome>>, String>,
        cancelled: bool,
        cx: &UiContext<'_, Self>,
    ) {
        if cancelled {
            self.status = "Analysis cancelled".into();
            self.end_analysis_review(cx);
            return;
        }
        match result {
            Ok(Some(outcome)) => {
                if let Err(error) = verify(snapshot) {
                    self.status = format!("Analysis discarded: {error}; grade unchanged");
                    self.end_analysis_review(cx);
                    return;
                }
                let mut transaction = match self.edit_project("Analyze roll") {
                    Ok(edit) => edit,
                    Err(error) => {
                        self.status = format!("Analysis rejected: {error}");
                        self.end_analysis_review(cx);
                        return;
                    }
                };
                if let Err(error) = transaction
                    .update(|project| outcome.grade.apply(project))
                    .and_then(|()| self.commit_project(transaction))
                {
                    self.status = format!("Analysis rejected: {error}");
                    self.end_analysis_review(cx);
                    return;
                }
                self.document.visit.adjustment_layers = AdjustmentLayerEditor::default();
                self.document.source = false;
                self.document.visit.working_view.clear();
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
                self.status = format!("Analyzed {} {unit}. {calibration}", outcome.frames);
                match outcome.balance_source {
                    BalanceSource::LowChromaSpread => self.status.push_str(
                        " Used statistical white balance; little measured colour variation.",
                    ),
                    BalanceSource::NoPhotoVotes => self
                        .status
                        .push_str(" Used statistical white balance; no photo votes."),
                    BalanceSource::PhotoVotes(votes) if votes != outcome.frames => {
                        self.status.push_str(&format!(
                            " Shared WB used {votes}/{} photo votes.",
                            outcome.frames
                        ));
                    }
                    BalanceSource::PhotoVotes(_) => {}
                }
            }
            Ok(None) => self.status = "Analysis cancelled".into(),
            Err(error) => self.status = format!("Analysis failed: {error}. Grade unchanged."),
        }
        self.end_analysis_review(cx);
    }
}

#[derive(Default)]
pub(super) struct ReviewView {
    drag: AreaDrag,
    pub viewport: Viewport,
}

pub(super) struct AnalyzeTool {
    pub operation: Operation,
    pub review: Option<Review>,
}

impl AnalyzeTool {
    pub fn new(operation: Operation) -> Self {
        Self {
            operation,
            review: None,
        }
    }
    pub fn fitting(&self) -> bool {
        matches!(self.operation.phase, Phase::Fitting)
    }
}

impl tool::Tool for AnalyzeTool {
    fn presentation(&self, editor: &Editor) -> tool::Presentation {
        let selected = self.review.as_ref().is_some_and(Review::has_selection);
        let mut warning = None;
        if self.review.is_some() {
            if !selected {
                warning = Some(String::from("Draw one picture area for the entire roll."));
            }
            if editor.analysis_replaces_photos() {
                let consequence =
                    "Analyze replaces your Photo edits and removes local layers and masks.";
                if let Some(warning) = &mut warning {
                    warning.push_str(&format!("\n{consequence}"));
                } else {
                    warning = Some(consequence.into());
                }
            }
        }
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Analyze,
                title: "Analyze",
            },
            actions: tool::Actions::Confirm(tool::Primary {
                label: "Analyze roll".into(),
                enabled: !editor.interaction_blocked()
                    && !self.fitting()
                    && selected
                    && editor.document.visit.current_source.is_some(),
            }),
            warning,
            help: "Draw inside the picture, excluding borders. The same relative area is used on every scan.",
            navigation_help: None,
            fit_label: "Fit",
            inspection: if self.review.is_some() {
                viewer_ui::Inspection::Source
            } else {
                viewer_ui::Inspection::Photograph
            },
        }
    }
    fn composition(&self, normal: Composition) -> Composition {
        if self.review.is_some() {
            normal.uncropped()
        } else {
            normal
        }
    }
    fn viewport<'a>(&'a mut self, editor: &'a mut Editor) -> &'a mut Viewport {
        if self.review.is_some() {
            &mut editor.document.visit.analysis_view.viewport
        } else {
            &mut editor.document.visit.canvas.viewport
        }
    }
    fn canvas(
        &mut self,
        viewer: &mut canvas::Viewer<'_>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<CanvasLayout> {
        if self.review.is_none() {
            return viewer.show(self, editor, cx, |_, surface, editor, cx| {
                surface.photograph(editor, cx)
            });
        }
        viewer.show(self, editor, cx, |tool, surface, editor, cx| {
            let mut canvas = surface.selected()?;
            let composition = tool.composition(canvas.composition);
            let blocked = editor.interaction_blocked();
            let view = AreaView::new(&canvas, tool.viewport(editor), composition, blocked);
            let layout = view.layout;
            let source = editor.document.visit.current_source;
            let drag = &mut editor.document.visit.analysis_view.drag;
            let region = source.and_then(|id| tool.selected_region(id));
            if let Some(AreaChange::Area(region)) = view.select(drag, region, Selection::CanvasArea)
                && let Some(id) = source
                && let Err(error) = tool.edit_region(id, region)
            {
                editor.status = format!("Cannot set picture area: {error}");
            }
            view.show_cursor(drag, source.and_then(|id| tool.selected_region(id)));

            canvas.paint_source_sample(editor, layout, cx);
            tool.paint_review_areas(editor, canvas.ui, layout, layout.canvas);
            Some(layout)
        })
    }
    fn roll_preview(&self, editor: &Editor) -> tool::RollPreview {
        let mut preview = tool::RollPreview::default();
        let Some(review) = &self.review else {
            return preview;
        };
        for row in &review.approved.entries {
            let Ok(source) = editor.document.project.source(row.source) else {
                continue;
            };
            if let Ok(area) = editor.document.source_area(row.source)
                && let Ok(composition) = editor.source_composition(source, area)
            {
                preview
                    .images
                    .compositions
                    .push((row.source, self.composition(composition)));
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
    fn action(&mut self, action: tool::Action, editor: &mut Editor, cx: &UiContext<'_, Editor>) {
        match action {
            tool::Action::Primary => self.confirm_analysis_review(editor, cx),
            tool::Action::Dismiss => self.cancel(editor),
        }
    }
}

impl AnalyzeTool {
    pub fn cancel(&mut self, editor: &mut Editor) {
        match self.operation.phase {
            Phase::Regions => {
                editor.cancel_spatial();
                editor.status = "Analysis cancelled; grade unchanged".into();
                editor.end_tool();
            }
            Phase::Review => {
                editor.status = "Analysis review cancelled; grade unchanged".into();
                editor.end_tool();
            }
            Phase::Preparing | Phase::Fitting => {
                self.operation.cancelled.cancel();

                editor.status = "Cancelling analysis…".into();
            }
        }
    }
}

impl DocumentScope {
    pub(super) fn analyze_tool(&self) -> Option<&AnalyzeTool> {
        let value: &dyn std::any::Any = self.hosted_tool.installed()?;
        value.downcast_ref()
    }
    pub(super) fn analyze_tool_mut(&mut self) -> Option<&mut AnalyzeTool> {
        let value: &mut dyn std::any::Any = self.hosted_tool.installed_mut()?;
        value.downcast_mut()
    }
    pub fn analysis_operation(&self) -> Option<&Operation> {
        Some(&self.analyze_tool()?.operation)
    }
    pub fn analysis_operation_mut(&mut self) -> Option<&mut Operation> {
        Some(&mut self.analyze_tool_mut()?.operation)
    }
    pub fn set_analysis_operation(&mut self, operation: Option<Operation>) {
        if let Some(operation) = operation {
            self.set_hosted_tool(
                tool::Placement::Document,
                Box::new(AnalyzeTool::new(operation)),
            );
        } else if self.hosted_tool.is::<AnalyzeTool>() {
            self.hosted_tool = tool::Slot::Empty;
        }
    }
    #[cfg(test)]
    pub fn analysis_review(&self) -> Option<&Review> {
        self.analyze_tool()?.review.as_ref()
    }
    #[cfg(test)]
    pub fn analysis_review_mut(&mut self) -> Option<&mut Review> {
        self.analyze_tool_mut()?.review.as_mut()
    }
}

impl Editor {
    pub(super) fn with_analyze_tool<R>(
        &mut self,
        body: impl FnOnce(&mut AnalyzeTool, &mut Editor) -> R,
    ) -> Option<R> {
        if !self.document.hosted_tool.is::<AnalyzeTool>() {
            return None;
        }
        self.with_current_tool(|tool, editor| {
            let value: &mut dyn std::any::Any = tool;
            body(value.downcast_mut().expect("Analyze owner"), editor)
        })
    }
}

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

impl Editor {
    fn open_analysis_review(
        &mut self,
        approved: Approved,
    ) -> Option<oneshot::Receiver<Confirmation>> {
        self.with_analyze_tool(|tool, editor| {
            tool.review = Some(Review { approved });
            editor.inspector_tab = crate::editor::ui::InspectorTab::Conversion;
            editor.document.visit.analysis_view = ReviewView::default();
            editor.document.visit.analysis_view.viewport.fit();
            editor.status = "Set picture area for roll".into();
            let (decision, result) = oneshot::channel();
            tool.operation.decision = Some(decision);
            result
        })
    }

    pub(super) fn close_analysis(&mut self) {
        if self.document.hosted_tool.is::<AnalyzeTool>() {
            self.end_tool();
        }
    }
    pub(super) fn end_analysis_review(&mut self, _cx: &UiContext<'_, Self>) {
        self.close_analysis();
    }
    #[cfg(test)]
    pub(super) fn confirm_analysis_review(&mut self, cx: &UiContext<'_, Self>) {
        self.with_analyze_tool(|tool, editor| tool.confirm_analysis_review(editor, cx));
    }
    #[cfg(test)]
    pub(super) fn review_areas(&self, id: SourceId) -> Option<&Areas> {
        self.document.analyze_tool()?.review_areas(id)
    }
}

impl AnalyzeTool {
    pub(super) fn review_areas(&self, id: SourceId) -> Option<&Areas> {
        self.review
            .as_ref()?
            .approved
            .entry(id)
            .map(|row| &row.areas)
    }

    pub(super) fn selected_region(&self, id: SourceId) -> Option<Coverage> {
        Areas::coverage(self.review_areas(id)?.picture?).ok()
    }

    pub(super) fn edit_region(&mut self, source: SourceId, region: Coverage) -> Result<(), Error> {
        if !self.fitting()
            && let Some(review) = self.review.as_mut()
        {
            review.set_picture(source, region)?;
        }
        Ok(())
    }

    pub(super) fn confirm_analysis_review(
        &mut self,
        editor: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) {
        if editor.interaction_blocked() || self.fitting() {
            return;
        }
        let (Some(review), Some(_)) = (&self.review, &self.operation.decision) else {
            return;
        };
        if !review.has_selection() {
            return;
        }
        let document = editor.document.capture();
        if let Err(error) = verify_areas(&document, &review.approved) {
            editor.status = format!("Cannot analyze: {error}. Grade unchanged.");
            return;
        }
        let request = Request {
            document,
            areas: review.approved.clone(),
        };
        let fit = self.begin_analysis_fit(editor, request.areas.entries.len());
        let decision = self.operation.decision.take().unwrap();
        let _ = decision.send(Confirmation { request, fit });
    }

    pub(super) fn paint_review_areas(
        &self,
        editor: &Editor,
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
        canvas: egui::Rect,
    ) {
        let Some(coverage) = editor
            .document
            .visit
            .current_source
            .and_then(|id| self.selected_region(id))
        else {
            return;
        };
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

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Phase {
    Regions,
    Preparing,
    Review,
    Fitting,
}

pub(super) struct Operation {
    pub phase: Phase,

    pub cancelled: Cancellation,
    #[cfg(test)]
    pub activity: Option<ActivityReporter>,
    pub decision: Option<oneshot::Sender<Confirmation>>,
    pub task: Option<crate::application::Task<()>>,
}

impl Operation {
    pub(super) fn new(phase: Phase) -> Self {
        Self {
            phase,

            cancelled: Cancellation::default(),
            #[cfg(test)]
            activity: None,
            decision: None,
            task: None,
        }
    }
}

impl Drop for Operation {
    fn drop(&mut self) {
        self.cancelled.cancel();
    }
}

struct FitInput {
    activity: Activity,
    photo_analysis: super::photo_analysis::Access,
    correction: super::correction::Resources,
    sources: Option<Arc<dyn SourceProvider>>,
    sampling_inputs: Sampler,
    initialization: Arc<crate::photo_acquisition::Initialization>,
}

pub(super) struct Confirmation {
    request: Request,
    fit: FitInput,
}

async fn sampling_review(
    document: Document,
    activity: Activity,
    cancelled: Cancellation,
    mode: Mode,
    cx: UiContext<'_, Editor>,
) {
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
    let approved = cx
        .update(|editor| {
            editor.finish_analysis_work();
            match result {
                Ok(Some(approved)) if !cancelled.is_cancelled() => return Some(approved),
                Err(error) if !cancelled.is_cancelled() => {
                    editor.status = format!("Area preparation failed: {error}. Grade unchanged.");
                }
                _ => editor.status = "Analysis-area preparation cancelled; grade unchanged".into(),
            }
            editor.document.set_analysis_operation(None);
            None
        })
        .flatten();
    let Some(mut approved) = approved else {
        return;
    };
    if mode == Mode::Manual
        || !approved
            .entries
            .iter()
            .any(|entry| entry.areas.picture.is_some())
    {
        for row in &mut approved.entries {
            row.areas.picture = None;
        }
        let decision = cx
            .update(|editor| editor.open_analysis_review(approved))
            .flatten();
        await_review(decision, cancelled, &cx).await;
        return;
    }
    let confirmed = cx
        .update(|editor| {
            let document = editor.document.capture();
            if let Err(error) = verify_areas(&document, &approved) {
                editor.status = format!("Cannot analyze: {error}. Grade unchanged.");
                editor.document.set_analysis_operation(None);
                return None;
            }
            let fit = editor.begin_analysis_fit(approved.entries.len())?;
            Some(Confirmation {
                request: Request {
                    document,
                    areas: approved,
                },
                fit,
            })
        })
        .flatten();
    if let Some(confirmation) = confirmed {
        fit_and_accept(confirmation.request, confirmation.fit, cancelled, &cx).await;
    }
}

async fn await_review(
    decision: Option<oneshot::Receiver<Confirmation>>,
    cancelled: Cancellation,
    cx: &UiContext<'_, Editor>,
) {
    if let Some(decision) = decision
        && let Ok(confirmation) = decision.await
    {
        fit_and_accept(confirmation.request, confirmation.fit, cancelled, cx).await;
        return;
    }
    cx.update(|editor| editor.document.set_analysis_operation(None));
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
        initialization,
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
        let (evaluation, queue) = cx
            .read(|editor| {
                editor
                    .source_services
                    .as_ref()
                    .map(|source| (source.evaluation.clone(), source.queue.clone()))
            })
            .ok_or("GPU resources unavailable")?;
        let resources = fit::Resources {
            correction,
            #[cfg(test)]
            hold_correction: None,
            sources,
            sampling_inputs,
            initialization,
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
        editor.finish_analysis_work();
        editor.accept_analysis(&request, result, cancelled.is_cancelled(), cx);
        editor.start_working_preview(cx);
        editor.document.set_analysis_operation(None);
    });
}

impl Editor {
    #[cfg(test)]
    pub(super) fn analysis_preparing(&self) -> bool {
        self.document
            .analysis_operation()
            .is_some_and(|op| matches!(op.phase, Phase::Preparing))
    }

    #[cfg(test)]
    pub(super) fn analysis_fitting(&self) -> bool {
        self.document
            .analysis_operation()
            .is_some_and(|op| matches!(op.phase, Phase::Fitting))
    }

    fn begin_analysis_preparation(&mut self) -> Activity {
        let cancelled = self
            .document
            .analysis_operation()
            .unwrap()
            .cancelled
            .clone();
        let activity = self.activities.start(
            ActivityOptions::new("Preparing analysis areas…")
                .modal()
                .cancellable("Cancel analysis", "Cancelling analysis…", cancelled),
        );
        #[cfg(test)]
        {
            self.document.analysis_operation_mut().unwrap().activity = Some(activity.reporter());
        }
        self.document.analysis_operation_mut().unwrap().phase = Phase::Preparing;

        self.status = "Preparing analysis areas…".into();
        activity
    }

    fn finish_analysis_work(&mut self) {
        if let Some(op) = self.document.analysis_operation_mut() {
            op.phase = Phase::Review;
            #[cfg(test)]
            {
                op.activity = None;
            }
        }
    }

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
        let operation = Operation::new(Phase::Regions);
        let Some(regions) = self.prepare_regions(cx) else {
            return;
        };

        let cancelled = operation.cancelled.clone();
        let retire = cancelled.cancel_on_drop();
        self.document.set_analysis_operation(Some(operation));
        let task = cx.spawn(move |cx| async move {
            let _retire = retire;
            if regions.await.is_none() {
                cx.update(|editor| editor.document.set_analysis_operation(None));
                return;
            }
            let prepared = cx.update(|editor| {
                let document = editor.document.capture();
                (document, editor.begin_analysis_preparation())
            });
            if let Some((document, activity)) = prepared {
                sampling_review(document, activity, cancelled, mode, cx.clone()).await;
            } else {
                cx.update(|editor| editor.document.set_analysis_operation(None));
            }
        });
        if let Some(task) = task {
            self.document.analysis_operation_mut().unwrap().task = Some(task);
        } else {
            self.document.set_analysis_operation(None);
            self.cancel_spatial();
        }
    }

    fn begin_analysis_fit(&mut self, total: usize) -> Option<FitInput> {
        self.with_analyze_tool(|tool, editor| tool.begin_analysis_fit(editor, total))
    }

    #[cfg(test)]
    pub(super) fn cancel_analysis(&mut self) {
        self.with_analyze_tool(|tool, editor| tool.cancel(editor));
    }
}

impl AnalyzeTool {
    fn begin_analysis_fit(&mut self, editor: &mut Editor, total: usize) -> FitInput {
        let activity =
            editor
                .activities
                .start(ActivityOptions::new("Analyzing roll…").modal().cancellable(
                    "Cancel analysis",
                    "Cancelling analysis…",
                    self.operation.cancelled.clone(),
                ));
        #[cfg(test)]
        {
            self.operation.activity = Some(activity.reporter());
        }
        self.operation.phase = Phase::Fitting;
        activity.progress(0, total);
        editor.status = "Analyzing roll…".into();
        FitInput {
            activity,
            photo_analysis: editor.document.photo_analysis.access(),
            correction: editor.correction(),
            sources: editor.source_provider(),
            sampling_inputs: editor.document.sampling_inputs.access(),
            initialization: editor.document.initialization.clone(),
        }
    }
}
