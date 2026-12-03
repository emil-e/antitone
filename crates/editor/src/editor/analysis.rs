use super::document_scope::SamplingInputs;
use super::*;
use crate::source::SourceProvider;
use crate::{
    background, cancellation::Cancellation, project::SourceAnalysis, scan_regions::Areas,
    viewport::CanvasLayout,
};
use futures_channel::oneshot;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};

use crate::roll_analysis::{self, AnalysisSamples, FrameSamples, MAX_SAMPLES_PER_FRAME};

#[cfg(all(test, target_os = "macos"))]
mod diagnostics;
mod semantic;
pub(super) use semantic::check_runtime;
#[cfg(test)]
mod tests;

#[derive(Clone)]
pub(super) struct Request {
    pub document: Document,
    pub selected: SourceId,
    pub film: Option<Rect>,
    pub local_support: bool,
    pub picture: Option<Rect>,
    pub areas: Option<Approved>,
}

pub(super) mod fit;

#[cfg(test)]
mod acknowledgement_tests;
#[cfg(test)]
mod fit_tests;
#[cfg(test)]
mod interaction_tests;
#[cfg(test)]
mod operation_tests;
#[cfg(test)]
mod ownership_tests;
#[cfg(all(test, target_os = "macos"))]
mod preparation_async_tests;
#[cfg(all(test, target_os = "macos"))]
pub(super) mod preparation_tests;
#[cfg(test)]
pub(super) mod testing;
#[cfg(test)]
mod workflow_tests;
// Resolve the 0.5% picture tail and 1.5% film band with more than singleton ranks.
const MIN_PICTURE_SAMPLES: usize = 512;
const MIN_ROLL_FILM_SAMPLES: usize = 2048;
const MIN_BALANCE_SAMPLES: usize = 256;

fn require_statistics(
    film_count: usize,
    frames: &[roll_analysis::FrameStatistics],
) -> Result<(), Error> {
    if film_count < MIN_ROLL_FILM_SAMPLES {
        return Err(Error::UnusableSample(
            "too few eligible roll film samples for Dmin",
        ));
    }
    if frames.iter().map(|f| f.balance_samples).sum::<usize>() < MIN_BALANCE_SAMPLES {
        return Err(Error::UnusableSample(
            "too few usable roll picture samples for white balance",
        ));
    }
    require_exposure(frames)
}

fn require_exposure(frames: &[roll_analysis::FrameStatistics]) -> Result<(), Error> {
    if frames.iter().map(|f| f.exposure_samples).sum::<usize>() < MIN_PICTURE_SAMPLES {
        return Err(Error::UnusableSample(
            "too few positive roll picture samples for exposure",
        ));
    }
    Ok(())
}

// Choose the largest set that can resolve Dmax at equal per-photo weight. A small
// window may contribute alongside peers, but cannot collapse the roll's tail budget.
fn picture_sample_floor(counts: impl IntoIterator<Item = usize>) -> Result<usize, Error> {
    let mut counts: Vec<_> = counts.into_iter().filter(|&n| n > 0).collect();
    counts.sort_unstable_by(|a, b| b.cmp(a));
    counts
        .into_iter()
        .enumerate()
        .rfind(|&(i, count)| count >= MIN_PICTURE_SAMPLES.div_ceil(i + 1))
        .map(|(_, count)| count)
        .ok_or(Error::UnusableSample(
            "too few eligible roll picture samples for Dmax",
        ))
}

struct FrameMeasurements {
    camera_to_ap1: glam::DMat3,
    film: AnalysisSamples,
    picture: AnalysisSamples,
}

pub(super) struct Outcome {
    document: Document,
    frames: usize,
    wb_rejections: Vec<(SourceId, String)>,
    support: Rect,
}

pub(super) fn rect([x, y, width, height]: [u32; 4]) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

// Source-scaled statistical inset, rounded inward to whole source pixels. This is
// sampling policy, not a displacement or an uncertainty claim about physical edges.
pub(super) fn sampling_inset(active: Rect) -> f64 {
    (2. * (f64::from(active.width) / 768.).max(f64::from(active.height) / 512.)).ceil()
}

fn array(r: Rect) -> [u32; 4] {
    [r.x, r.y, r.width, r.height]
}

// An editable statistics prior inside illumination support, not detected picture edges.
pub(super) fn suggest(support: Rect) -> Rect {
    let dx = support.width / 20;
    let dy = support.height / 20;
    Rect {
        x: support.x + dx,
        y: support.y + dy,
        width: support.width - 2 * dx,
        height: support.height - 2 * dy,
    }
}

fn picture_area(explicit: Option<Rect>, support: Option<Rect>) -> Result<Rect, Error> {
    explicit
        .or_else(|| support.map(suggest))
        .ok_or(Error::UnusableSample(
            "no roll illumination-area suggestion; use Edit picture area to select the film picture, excluding the holder",
        ))
}

fn require_picture_bounds(picture: Rect, active: Rect) -> Result<(), Error> {
    if !active.contains_region(picture) {
        return Err(Error::UnusableSample(
            "analysis area is outside a roll source",
        ));
    }
    Ok(())
}

fn proposed_document(
    document: &Document,
    proposal: roll_analysis::Proposal,
    picture: Option<Rect>,
) -> Result<Document, Error> {
    if proposal.photos.len() != document.project.order.len() {
        return Err(Error::UnusableSample("analysis photo count changed"));
    }
    let mut candidate = document.clone();
    let interpretation =
        candidate
            .project
            .input
            .film_interpretation_mut()
            .ok_or(Error::InvalidParameter(
                "roll analysis requires a film input",
            ))?;
    let crate::processing::FilmInterpretation::Negative {
        dmin,
        dmax,
        balance,
        ..
    } = interpretation;
    *dmin = Some(proposal.negative.calibration.dmin);
    *dmax = Some(proposal.negative.calibration.dmax);
    *balance = proposal.negative.balance;
    candidate.project.roll = proposal.roll;
    for (id, photo) in document.project.order.iter().zip(proposal.photos) {
        let source = candidate.project.source_mut(*id)?;
        let layers = source
            .adjustment_layers
            .get_or_insert_with(Default::default);
        layers.layers.clear();
        layers.add(
            "Global".into(),
            crate::adjustment_layers::AdjustmentLayer::global(photo),
        )?;
    }
    candidate.project.analysis_area = picture.map(array);
    Ok(candidate)
}

impl Editor {
    fn analysis_support(&self) -> Option<Rect> {
        self.document
            .project
            .active_flat_field()
            .map(|c| rect(c.map.area()))
            .or_else(|| {
                self.document
                    .visit
                    .canvas
                    .ready
                    .as_ref()
                    .and_then(|r| r.analysis_support.flatten())
            })
    }

    pub(super) fn analysis_replaces_photos(&self) -> bool {
        self.document.project.order.iter().any(|id| {
            self.document.project.source(*id).is_ok_and(|source| {
                source.grade_snapshot().is_ok_and(|snapshot| {
                    !snapshot.layers().is_empty()
                        && snapshot.layers()
                            != [crate::adjustment_layers::AdjustmentLayer::global(
                                AdjustmentLayerSettings::default(),
                            )]
                })
            })
        })
    }

    pub(super) fn analysis_request(&mut self) -> Option<Request> {
        if self.interaction_blocked()
            || self.selected_area().is_none()
            || self.document.project.order.is_empty()
        {
            return None;
        }
        Some(Request {
            document: self.document.capture(),
            selected: self.document.visit.current_source?,
            film: self.analysis_support(),
            local_support: self
                .document
                .visit
                .canvas
                .ready
                .as_ref()
                .is_some_and(|ready| ready.analysis_support.is_none()),
            picture: self.document.state.project.analysis_area.map(rect),
            areas: None,
        })
    }

    #[cfg(test)]
    pub(super) fn begin_analysis(&mut self, cx: &UiContext<'_, Self>) {
        let Some(request) = self.analysis_request() else {
            return;
        };
        self.start_analysis(request, cx);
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
                if snapshot.areas.is_none()
                    && let Some(ready) = &mut self.document.visit.canvas.ready
                {
                    ready.analysis_support = Some(Some(outcome.support));
                }
                transaction.replace_snapshot(outcome.document.project.snapshot());
                if let Err(error) = self.commit_project(transaction) {
                    self.status = format!("Analysis rejected: {error}");
                    self.end_analysis_review(cx);
                    return;
                }
                self.document.install(outcome.document);
                self.document.visit.adjustment_layers = AdjustmentLayerEditor::default();
                self.document.source = false;
                self.document.visit.working_view.clear();
                self.status = format!(
                    "Analyzed {} frames. Adjust normally; re-pick Dmin if needed.",
                    outcome.frames
                );
                if !outcome.wb_rejections.is_empty() {
                    self.status.push_str(&format!(
                        " Shared WB used {}/{} frames.",
                        outcome.frames - outcome.wb_rejections.len(),
                        outcome.frames
                    ));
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
    pub drag: Option<PickDrag>,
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
        let mut warning = editor
            .document
            .visit
            .current_source
            .and_then(|id| self.review_warning(id))
            .map(str::to_owned);
        if let Some(review) = &self.review {
            let missing = review
                .approved
                .entries
                .iter()
                .filter(|entry| entry.areas.picture.is_none())
                .count();
            if warning.is_none() && missing > 0 {
                warning = Some(format!(
                    "Picture areas missing: {missing} photo{}",
                    if missing == 1 { "" } else { "s" }
                ));
            }
            if editor.analysis_replaces_photos() {
                let consequence =
                    "Analyze will replace Photo layers and remove any adjustment layers and masks.";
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
                label: "Analyze roll",
                enabled: !editor.interaction_blocked()
                    && !self.fitting()
                    && self.review.is_some()
                    && editor.selected_area().is_some(),
            }),
            warning,
            help: "Drag to draw or move the picture area; drag its edges or corners to resize.\nAnalyze uses the available samples and applies a shared grade to the whole roll.",
            navigation_help: None,
            fit_label: "Fit",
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
            return viewer.show(
                self,
                editor,
                cx,
                Editor::photograph_controls,
                |_, surface, editor, cx| surface.photograph(editor, cx),
            );
        }
        viewer.show(
            self,
            editor,
            cx,
            Editor::source_controls,
            |tool, surface, editor, cx| {
                let mut canvas = surface.selected()?;
                let composition = tool.composition(canvas.composition);
                let rect = canvas.response.rect;
                let ppp = canvas.ui.ctx().pixels_per_point();
                let relayout =
                    |viewport: &mut Viewport| viewport.layout_composition(rect, composition, ppp);
                let mut response = canvas.response.clone();
                navigation::consume_primary(&mut response);
                let viewport = tool.viewport(editor);
                let layout = canvas.layout(viewport, relayout);
                let (layout, panning) =
                    navigation::navigate_view(viewport, canvas.ui, &response, layout, relayout);
                if canvas.ui.is_enabled()
                    && !editor.interaction_blocked()
                    && !panning
                    && !canvas.ui.input(|input| input.key_down(egui::Key::Space))
                {
                    tool.select(canvas.ui, canvas.response, layout, editor);
                    if (canvas.response.hovered() || canvas.response.dragged())
                        && let Some(point) = canvas.ui.input(|input| input.pointer.hover_pos())
                    {
                        let dragging = canvas.response.dragged_by(egui::PointerButton::Primary);
                        let region = editor
                            .document
                            .visit
                            .current_source
                            .and_then(|id| tool.selected_region(id));
                        canvas.ui.ctx().set_cursor_icon(navigation::picker_cursor(
                            layout,
                            point,
                            region,
                            editor.document.visit.analysis_view.drag,
                            dragging,
                        ));
                    }
                }
                if !canvas
                    .ui
                    .input(|input| input.pointer.button_down(egui::PointerButton::Primary))
                {
                    editor.document.visit.analysis_view.drag = None;
                }
                canvas.paint_source_sample(editor, layout, cx);
                tool.paint_review_areas(editor, canvas.ui, layout, layout.canvas);
                Some(layout)
            },
        )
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
            preview.images.compositions.push((
                row.source,
                self.composition(editor.source_composition(source)),
            ));
            preview.images.sources.push((
                row.source,
                editor
                    .source_parameters_for(source, editor.source_exposure)
                    .map_err(|error| error.to_string()),
            ));
            if let Some(quad) = row.areas.picture {
                preview.outlines.push((row.source, quad));
            }
            if let Some(warning) = self.review_warning(row.source) {
                preview.warnings.push((row.source, warning.into()));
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
    fn select(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        layout: CanvasLayout,
        editor: &mut Editor,
    ) {
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(point) = ui.input(|input| input.pointer.press_origin())
        {
            editor.document.visit.analysis_view.drag = Some(PickDrag::begin(
                layout,
                point,
                editor
                    .document
                    .visit
                    .current_source
                    .and_then(|id| self.selected_region(id)),
            ));
        }
        if response.dragged_by(egui::PointerButton::Primary)
            && let (Some(drag), Some(point)) = (
                editor.document.visit.analysis_view.drag,
                response.interact_pointer_pos(),
            )
            && let Some(id) = editor.document.visit.current_source
        {
            self.edit_region(id, drag.update(layout, point));
        }
    }
    pub fn cancel(&mut self, editor: &mut Editor) {
        match self.operation.phase {
            Phase::Regions => {
                editor.cancel_spatial();
                editor.status = "Analysis cancelled; areas and grade unchanged".into();
                editor.end_tool();
            }
            Phase::Review => {
                editor.status = "Analysis review cancelled; areas and grade unchanged".into();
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
        let tool::Slot::Installed(tool) = &self.hosted_tool else {
            return None;
        };
        let value: &dyn std::any::Any = tool.as_ref();
        value.downcast_ref()
    }
    pub(super) fn analyze_tool_mut(&mut self) -> Option<&mut AnalyzeTool> {
        let tool::Slot::Installed(tool) = &mut self.hosted_tool else {
            return None;
        };
        let value: &mut dyn std::any::Any = tool.as_mut();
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

#[derive(Clone, PartialEq, Debug)]
pub(super) struct ReviewedPhoto {
    pub source: SourceId,
    pub areas: Areas,
    pub file: crate::source::FileKey,
}

#[derive(Clone)]
pub(super) struct Approved {
    pub entries: Vec<ReviewedPhoto>,
}

impl Approved {
    fn entry(&self, id: SourceId) -> Option<&ReviewedPhoto> {
        self.entries.iter().find(|entry| entry.source == id)
    }

    pub(super) fn records(&self) -> impl Iterator<Item = SourceAnalysis> + '_ {
        self.entries
            .iter()
            .filter(|entry| entry.areas.opening.is_some() || entry.areas.picture.is_some())
            .map(|entry| SourceAnalysis {
                source: entry.source,
                areas: entry.areas.clone(),
            })
    }
}

pub(super) struct Review {
    pub approved: Approved,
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

fn verify_file(document: &Document, approved: &Approved) -> Result<(), Error> {
    if approved.entries.len() != document.project.order.len() {
        return Err(Error::UnusableSample("incomplete analysis-area review"));
    }
    for &id in &document.project.order {
        let row = approved
            .entry(id)
            .ok_or(Error::UnusableSample("missing photo in analysis review"))?;
        let path = document.source_path(id)?;
        if document.file_key(&path) != row.file {
            return Err(Error::UnusableSample(
                "source changed since analysis-area review",
            ));
        }
        row.areas
            .validate(document.project.source(id)?.development.active_area.into())?;
    }
    Ok(())
}

pub(super) fn verify(request: &analysis::Request) -> Result<(), Error> {
    verify_areas(&request.document, request.areas.as_ref())
}

fn verify_areas(document: &Document, approved: Option<&Approved>) -> Result<(), Error> {
    if !document.spatial_metadata.groups.is_empty()
        && document.ready_spatial_metadata() != *document.spatial_metadata
    {
        return Err(Error::UnusableSample(
            "supporting spatial inputs changed since analysis preparation",
        ));
    }
    if let Some(approved) = approved {
        verify_file(document, approved)?;
    }
    Ok(())
}

impl Editor {
    pub(super) fn open_analysis_review(
        &mut self,
        result: Result<Option<Approved>, String>,
    ) -> Option<futures_channel::oneshot::Receiver<Confirmation>> {
        self.with_analyze_tool(|tool, editor| tool.open_analysis_review(editor, result))
            .flatten()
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
    pub(super) fn open_analysis_review(
        &mut self,
        editor: &mut Editor,
        result: Result<Option<Approved>, String>,
    ) -> Option<futures_channel::oneshot::Receiver<Confirmation>> {
        match result {
            Ok(Some(approved)) => {
                self.review = Some(Review { approved });
                editor.tab = 0;
                editor.document.visit.analysis_view = ReviewView::default();
                editor.document.visit.analysis_view.viewport.fit();
                editor.status = "Review sampling areas".into();
                let (decision, result) = futures_channel::oneshot::channel();
                self.operation.decision = Some(decision);
                return Some(result);
            }
            Ok(None) => {
                editor.status = "Analysis-area preparation cancelled; grade unchanged".into()
            }
            Err(error) => {
                editor.status = format!("Area preparation failed: {error}. Grade unchanged.")
            }
        }
        None
    }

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

    pub(super) fn edit_region(&mut self, source: SourceId, region: Coverage) {
        if self.fitting() {
            return;
        }
        let Some(review) = self.review.as_mut() else {
            return;
        };
        let Some(entry) = review
            .approved
            .entries
            .iter_mut()
            .find(|row| row.source == source)
        else {
            return;
        };
        // The same footprint can start at a different source corner or reverse winding.
        let corners = region.corners().map(|point| point.0);
        if !entry
            .areas
            .picture
            .is_some_and(|old| corners.iter().all(|point| old.contains(point)))
        {
            entry.areas.edit_picture(region);
        }
    }

    pub(super) fn confirm_analysis_review(
        &mut self,
        editor: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) {
        if editor.interaction_blocked() || editor.selected_area().is_none() || self.fitting() {
            return;
        }
        let Some(review) = &self.review.as_ref() else {
            return;
        };
        if let Err(error) = verify_areas(&editor.document.capture(), Some(&review.approved)) {
            editor.status = format!("Cannot analyze: {error}. Grade unchanged.");
            return;
        }
        self.submit_analysis_review(editor, review.approved.clone());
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

    pub(super) fn review_warning(&self, id: SourceId) -> Option<&'static str> {
        let areas = self.review_areas(id)?;
        areas.picture.is_none().then_some("Picture area is missing")
    }
}

fn review_windows(
    request: &analysis::Request,
    regions: &crate::spatial_metadata::SourceRegions,
) -> Result<Areas, Error> {
    let project = &request.document.project;
    let source = regions.input.source;
    let active = regions.input.development.active_area.into();
    let previous = project
        .analysis_regions
        .iter()
        .find(|row| row.source == source);
    let mut areas = match previous {
        Some(row)
            if row.areas.ready() && (row.areas.opening_edited || row.areas.opening_shared) =>
        {
            row.areas.clone()
        }
        _ => {
            let mut suggested = regions.sampling_areas();
            if let Some(previous) = previous {
                if previous.areas.opening_edited
                    && let Some(opening) = previous.areas.opening
                {
                    suggested.edit_opening(Areas::coverage(opening)?);
                    suggested.refit_picture(active);
                }
                if previous.areas.picture_edited
                    && let Some(picture) = previous.areas.picture
                {
                    suggested.edit_picture(Areas::coverage(picture)?);
                }
            }
            suggested
        }
    };
    if areas.opening.is_none()
        && let Some(field) = project.active_flat_field()
    {
        areas.opening = Some(
            Coverage::rectangle(analysis::rect(field.map.area()))
                .corners()
                .map(|p| p.0),
        );
    }
    if let Some(explicit) = project.analysis_area {
        let picture = analysis::rect(explicit);
        require_picture_bounds(picture, active)?;
        areas.edit_picture(Coverage::rectangle(picture));
        if areas.opening.is_none() {
            areas.opening = Some(Coverage::rectangle(active).corners().map(|p| p.0));
        }
    } else if !areas.picture_edited
        && let Ok(picture) = regions.picture_sampling(analysis::sampling_inset(active))
    {
        areas.picture = Some(picture);
        areas.picture_geometry = None;
        areas.picture_constraints.clear();
        areas.picture_observed = [false; 4];
        areas.picture_weak = [false; 4];
    }
    areas.validate(active)?;
    Ok(areas)
}

fn assemble_review(
    request: &analysis::Request,
    cancelled: impl Fn() -> bool,
    mut progress: impl FnMut(usize, usize),
) -> Result<Option<Approved>, Error> {
    if cancelled() {
        return Ok(None);
    }
    let order = &request.document.project.order;
    let metadata = &request.document.spatial_metadata;
    let mut entries = Vec::with_capacity(order.len());
    for (index, &source) in order.iter().enumerate() {
        progress(index, order.len());
        if cancelled() {
            return Ok(None);
        }
        let regions = metadata
            .groups
            .iter()
            .flat_map(|group| &group.sources)
            .find(|row| row.input.source == source)
            .ok_or(Error::UnusableSample("shared area detection is not ready"))?;
        entries.push(ReviewedPhoto {
            source,
            areas: review_windows(request, regions)?,
            file: request
                .document
                .file_key(&request.document.source_path(source)?),
        });
    }
    progress(order.len(), order.len());
    Ok((!cancelled()).then_some(Approved { entries }))
}

async fn prepare_review(
    request: analysis::Request,
    cancelled: Cancellation,
    progress: impl FnMut(usize, usize) + Send + 'static,
) -> Result<Option<Approved>, Error> {
    let stopped = cancelled.clone();
    background::compute(&cancelled, move || {
        assemble_review(&request, || stopped.is_cancelled(), progress)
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
    pub task: Option<async_executor::Task<()>>,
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
    correction: super::correction::Resources,
    sources: Option<Arc<dyn SourceProvider>>,
    sampling_inputs: SamplingInputs,
    initialization: Arc<crate::source::Initialization>,
}

pub(super) struct Confirmation {
    document: Document,
    selected: super::SourceId,
    areas: Approved,
    fit: FitInput,
}

async fn sampling_review(
    request: analysis::Request,
    activity: Activity,
    cancelled: Cancellation,
    cx: UiContext<'_, Editor>,
) {
    let produced = activity.reporter();
    let result = async {
        #[cfg(test)]
        if let Some(work) = cx
            .update(|editor| editor.document.analysis_preparation_work.take())
            .flatten()
        {
            return work(request.clone(), cancelled.clone()).await;
        }
        prepare_review(request.clone(), cancelled.clone(), move |done, total| {
            produced.progress(done, total)
        })
        .await
        .map_err(|error| error.to_string())
    }
    .await;
    drop(activity);
    let decision = cx
        .update(|editor| {
            editor.finish_analysis_work();
            if cancelled.is_cancelled() {
                editor.status = "Analysis-area preparation cancelled; grade unchanged".into();
                return None;
            }
            editor.open_analysis_review(result)
        })
        .flatten();
    await_review(request, decision, cancelled, &cx).await;
}

async fn await_review(
    mut request: analysis::Request,
    decision: Option<oneshot::Receiver<Confirmation>>,
    cancelled: Cancellation,
    cx: &UiContext<'_, Editor>,
) {
    if let Some(decision) = decision
        && let Ok(confirmation) = decision.await
    {
        request.document = confirmation.document;
        request.selected = confirmation.selected;
        request.areas = Some(confirmation.areas);
        fit_and_accept(request, confirmation.fit, cancelled, cx).await;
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
        let (evaluation, queue, display) = cx
            .read(|editor| {
                editor.source_services.as_ref().map(|source| {
                    (
                        source.evaluation.clone(),
                        source.queue.clone(),
                        source.display.clone(),
                    )
                })
            })
            .ok_or("GPU resources unavailable")?;
        let captured = request.clone();
        let resources = fit::Resources {
            correction,
            #[cfg(test)]
            hold_correction: None,
            sources,
            sampling_inputs,
            initialization,
        };
        let gpu = background::compute(&cancelled, move || {
            let targets = display.targets()?;
            Ok((
                evaluation,
                queue,
                targets.get(crate::rendering::OutputTarget::Srgb).clone(),
            ))
        })
        .await
        .map_err(|error| error.to_string())?;
        let Some((evaluation, queue, classifier_drt)) = gpu else {
            return Ok(None);
        };
        let state = fit::Fit::acquire(evaluation, queue, captured, resources, &cancelled)
            .await
            .map_err(|error| error.to_string())?;
        let Some(state) = state else {
            return Ok(None);
        };
        state
            .run(classifier_drt, cancelled.clone(), move |done, total| {
                produced.progress(done, total)
            })
            .await
            .map_err(|error| error.to_string())
            .map(|outcome| outcome.map(Box::new))
    }
    .await;
    drop(activity);
    cx.update(|editor| {
        editor.finish_analysis_work();
        editor.accept_analysis(&request, result, cancelled.is_cancelled(), cx);
        editor.acquire_working(cx);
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

        self.status = "Preparing per-photo analysis areas…".into();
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
        if !self.prepare_tool() {
            return;
        }
        let Some(mut request) = self.analysis_request() else {
            return;
        };
        let operation = Operation::new(Phase::Regions);
        let Some(regions) = self.prepare_analysis_regions(cx) else {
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
            let prepared = cx
                .update(|editor| {
                    super::document::rebase_project(
                        &mut request.document.project,
                        request.document.path.as_deref(),
                        editor.document.path.as_deref(),
                    );
                    request.document = editor.document.capture();
                    Some(editor.begin_analysis_preparation())
                })
                .flatten();
            if let Some(activity) = prepared {
                sampling_review(request, activity, cancelled, cx.clone()).await;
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

    #[cfg(test)]
    fn begin_analysis_fit(&mut self, total: usize) -> Option<FitInput> {
        self.with_analyze_tool(|tool, editor| tool.begin_analysis_fit(editor, total))
            .flatten()
    }

    #[cfg(test)]
    pub(super) fn cancel_analysis(&mut self) {
        self.with_analyze_tool(|tool, editor| tool.cancel(editor));
    }
}

impl AnalyzeTool {
    fn begin_analysis_fit(&mut self, editor: &mut Editor, total: usize) -> Option<FitInput> {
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
        Some(FitInput {
            activity,
            correction: editor.correction(),
            sources: editor.source_provider(),
            sampling_inputs: editor.document.sampling_inputs.clone(),
            initialization: editor.document.initialization.clone(),
        })
    }

    pub(super) fn submit_analysis_review(&mut self, editor: &mut Editor, areas: Approved) {
        if self.operation.decision.is_none() {
            return;
        }
        let Some(fit) = self.begin_analysis_fit(editor, areas.entries.len()) else {
            return;
        };
        let decision = self.operation.decision.take().unwrap();
        let _ = decision.send(Confirmation {
            document: editor.document.capture(),
            selected: editor.document.visit.current_source.expect("review source"),
            areas,
            fit,
        });
    }
}
