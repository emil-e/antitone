use super::*;
use crate::{
    cancellation::Cancellation,
    dust_repair::{
        Repair, RepairId, RepairMask, RepairOrigin, RepairSet, SearchOutcome, donor_target,
        mask_within_budget, validate_offset as validate_dust_offset,
    },
    geometry::SourceRegion,
};
use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    collections::{BTreeSet, HashMap},
    rc::{Rc, Weak},
};

mod feedback;
mod review;
mod search;
use search::SearchInput;

impl Editor {
    pub(super) fn finding_dust(&self) -> bool {
        self.document.visit.dust.review.is_active()
    }

    pub(super) fn find_dust_supported(&self) -> bool {
        self.document.accepted().project.input.is_negative()
    }

    pub(super) fn can_start_find_dust(&self) -> bool {
        self.tool_start_available()
            && self.find_dust_supported()
            && self.document.accepted().project.input.ready()
            && self.document.viewer.area().is_some()
    }

    pub(super) fn begin_find_dust(&mut self, cx: &UiContext<'_, Editor>) {
        if !self.can_start_find_dust() {
            return;
        }
        match review::Review::start(self, cx) {
            Ok(review) => {
                if self.prepare_tool() {
                    self.document.visit.dust.review = self.document.visit.tools.install(review);
                    self.document.viewer.set_source(false);
                }
            }
            Err(error) => self.status.set(error),
        }
    }
}

#[cfg(test)]
mod search_testing;

#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
pub(super) mod render_testing;
#[cfg(test)]
mod testing;

const MIN_BRUSH_SIZE: u32 = 1;
const MAX_BRUSH_SIZE: u32 = 128;

fn initial_brush_size(active: SourceRegion) -> u32 {
    ((active.width.min(active.height) as f64 * 0.01).round() as u32).clamp(4, MAX_BRUSH_SIZE)
}

#[cfg(test)]
pub(super) type Signature = crate::photographic::stages::interpretation::InputTransform;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RepairFeedback {
    Pending,
    Ready,
    Failed,
}

pub(super) struct DonorRegion {
    pub mask: RepairMask,
    pub target: SourceRegion,
    pub donor: SourceRegion,
}

#[derive(Clone, Copy)]
struct DonorDrag {
    source: [f64; 2],
    offset: [i32; 2],
}

#[derive(Clone)]
struct DonorDraft {
    previous: Repair,
    offset: [i32; 2],
    drag: Option<DonorDrag>,
}

#[derive(Clone)]
struct MaskDraft {
    previous: Option<Repair>,
    pixels: BTreeSet<[u32; 2]>,
    last: Option<[f64; 2]>,
    rejected: bool,
}

impl MaskDraft {
    fn new(previous: Option<Repair>) -> Self {
        let pixels = previous
            .as_ref()
            .into_iter()
            .flat_map(|repair| repair.mask.selected_points())
            .collect();
        Self {
            previous,
            pixels,
            last: None,
            rejected: false,
        }
    }

    fn target(&self) -> Option<RepairId> {
        self.previous.as_ref().map(|repair| repair.id)
    }

    fn mask(&self) -> Result<RepairMask, Error> {
        // Unchanged mask keeps its declared rectangle, including saved blank margins.
        if let Some(original) = self.previous.as_ref().map(|repair| &repair.mask)
            && original.selected_points().count() == self.pixels.len()
            && original
                .selected_points()
                .all(|point| self.pixels.contains(&point))
        {
            return Ok(original.clone());
        }

        let min = [
            self.pixels.iter().map(|point| point[0]).min(),
            self.pixels.iter().map(|point| point[1]).min(),
        ];
        let max = [
            self.pixels.iter().map(|point| point[0]).max(),
            self.pixels.iter().map(|point| point[1]).max(),
        ];
        let (Some(min_x), Some(min_y), Some(max_x), Some(max_y)) = (min[0], min[1], max[0], max[1])
        else {
            return Err(Error::InvalidParameter("empty repair mask"));
        };
        let size = [max_x - min_x + 1, max_y - min_y + 1];
        if !mask_within_budget(size, self.pixels.len()) {
            return Err(Error::InvalidParameter("dust repair mask is too large"));
        }
        let mut bits = vec![false; (size[0] * size[1]) as usize];
        for [x, y] in &self.pixels {
            bits[((y - min_y) * size[0] + x - min_x) as usize] = true;
        }
        RepairMask::new([min_x, min_y], size, bits)
    }

    fn clear_stroke(&mut self) {
        self.last = None;
    }
}

#[derive(Default)]
struct Edit {
    mask_draft: Option<MaskDraft>,
    donor_draft: Option<DonorDraft>,
    show_masks: bool,
}

// Search continuations capture Edit, never this task owner.
#[derive(Default)]
struct Interaction {
    gpu: Option<GpuHandles>,
    edit: Rc<RefCell<Edit>>,
    searches: RefCell<SearchState>,
    feedback: Rc<RefCell<feedback::State>>,
}

struct DustTool {
    interaction: Rc<Interaction>,
    feedback_task: Option<crate::application::Task<()>>,
}

/// Photo-owned preferences and access to the current provisional instructions.
pub(super) struct PhotoState {
    pub brush_size: u32,
    brush_source: Option<SourceId>,
    review: tool::Installation,
    cleanup: tool::Installation,
    preview: Weak<Interaction>,
}

impl Default for PhotoState {
    fn default() -> Self {
        Self {
            brush_size: 12,
            brush_source: None,
            review: Default::default(),
            cleanup: Default::default(),
            preview: Weak::new(),
        }
    }
}

impl PhotoState {
    fn interaction(&self) -> Option<Rc<Interaction>> {
        // A dismissed tool can still be on the stack until its callback returns.
        if !self.cleanup.is_active() {
            return None;
        }
        self.preview.upgrade()
    }
}

#[derive(Default)]
pub(super) struct State {
    selected: HashMap<SourceId, RepairId>,
    #[cfg(test)]
    search_worker: Option<search_testing::Search>,
}

impl State {
    fn removed(&mut self, source: SourceId, repair: RepairId) {
        if self.selected.get(&source) == Some(&repair) {
            self.selected.remove(&source);
        }
    }

    fn clear_repairs(&mut self, source: SourceId) {
        self.selected.remove(&source);
    }
}

fn brush_dab(
    draft: &mut MaskDraft,
    center: [f64; 2],
    size: u32,
    erase: bool,
    active: SourceRegion,
) -> Result<(), Error> {
    let radius = (f64::from(size) * 0.5).max(0.75);
    let x0 = (center[0] - radius).floor() as i64;
    let y0 = (center[1] - radius).floor() as i64;
    let x1 = (center[0] + radius).ceil() as i64;
    let y1 = (center[1] + radius).ceil() as i64;
    let active_x0 = i64::from(active.x);
    let active_y0 = i64::from(active.y);
    let active_x1 = active_x0 + i64::from(active.width);
    let active_y1 = active_y0 + i64::from(active.height);
    let mut candidates = BTreeSet::new();
    for y in y0.max(active_y0)..y1.min(active_y1) {
        for x in x0.max(active_x0)..x1.min(active_x1) {
            let dx = x as f64 + 0.5 - center[0];
            let dy = y as f64 + 0.5 - center[1];
            if dx * dx + dy * dy > radius * radius {
                continue;
            }
            let point = [x as u32, y as u32];
            candidates.insert(point);
        }
    }
    if erase {
        for point in candidates {
            draft.pixels.remove(&point);
        }
        return Ok(());
    }
    let added = candidates
        .iter()
        .filter(|point| !draft.pixels.contains(*point))
        .count();
    if added == 0 {
        return Ok(());
    }
    let min_x = draft
        .pixels
        .iter()
        .chain(candidates.iter())
        .map(|point| point[0])
        .min()
        .unwrap();
    let min_y = draft
        .pixels
        .iter()
        .chain(candidates.iter())
        .map(|point| point[1])
        .min()
        .unwrap();
    let max_x = draft
        .pixels
        .iter()
        .chain(candidates.iter())
        .map(|point| point[0])
        .max()
        .unwrap();
    let max_y = draft
        .pixels
        .iter()
        .chain(candidates.iter())
        .map(|point| point[1])
        .max()
        .unwrap();
    if !mask_within_budget(
        [max_x - min_x + 1, max_y - min_y + 1],
        draft.pixels.len() + added,
    ) {
        return Err(Error::InvalidParameter("dust repair mask is too large"));
    }
    draft.pixels.extend(candidates);
    Ok(())
}

fn brush_stroke(
    draft: &mut MaskDraft,
    point: [f64; 2],
    size: u32,
    erase: bool,
    active: SourceRegion,
) -> Result<(), Error> {
    let start = draft.last.unwrap_or(point);
    draft.last = Some(point);
    let distance = ((point[0] - start[0]).powi(2) + (point[1] - start[1]).powi(2)).sqrt();
    let steps = (distance / (f64::from(size) * 0.25).max(1.)).ceil() as usize;
    for step in 0..=steps.max(1) {
        let t = step as f64 / steps.max(1) as f64;
        let center = [
            start[0] + (point[0] - start[0]) * t,
            start[1] + (point[1] - start[1]) * t,
        ];
        brush_dab(draft, center, size, erase, active)?;
    }
    Ok(())
}

#[cfg(test)]
fn screen_polygon(geometry: crate::viewport::CanvasLayout, coverage: Coverage) -> Vec<egui::Pos2> {
    coverage
        .corners()
        .into_iter()
        .map(|point| geometry.screen_frame_point(geometry.composition.source_to_frame(point)))
        .collect()
}

fn mask_boundary_segments(mask: &RepairMask) -> Vec<[[f64; 2]; 2]> {
    let origin = mask.origin();
    let size = mask.size();
    let selected = |x: i64, y: i64| {
        x >= 0
            && y >= 0
            && x < i64::from(size[0])
            && y < i64::from(size[1])
            && mask.contains([origin[0] + x as u32, origin[1] + y as u32])
    };
    let mut segments = Vec::new();
    for y in 0..=size[1] {
        let mut x = 0;
        while x < size[0] {
            while x < size[0]
                && selected(i64::from(x), i64::from(y) - 1) == selected(i64::from(x), i64::from(y))
            {
                x += 1;
            }
            let start = x;
            while x < size[0]
                && selected(i64::from(x), i64::from(y) - 1) != selected(i64::from(x), i64::from(y))
            {
                x += 1;
            }
            if start < x {
                segments.push([
                    [f64::from(origin[0] + start), f64::from(origin[1] + y)],
                    [f64::from(origin[0] + x), f64::from(origin[1] + y)],
                ]);
            }
        }
    }
    for x in 0..=size[0] {
        let mut y = 0;
        while y < size[1] {
            while y < size[1]
                && selected(i64::from(x) - 1, i64::from(y)) == selected(i64::from(x), i64::from(y))
            {
                y += 1;
            }
            let start = y;
            while y < size[1]
                && selected(i64::from(x) - 1, i64::from(y)) != selected(i64::from(x), i64::from(y))
            {
                y += 1;
            }
            if start < y {
                segments.push([
                    [f64::from(origin[0] + x), f64::from(origin[1] + start)],
                    [f64::from(origin[0] + x), f64::from(origin[1] + y)],
                ]);
            }
        }
    }
    segments
}

fn screen_source_point(geometry: crate::viewport::CanvasLayout, point: [f64; 2]) -> egui::Pos2 {
    geometry.screen_frame_point(
        geometry
            .composition
            .source_to_frame(crate::geometry::SourcePoint(point)),
    )
}

fn paint_mask_outline(
    painter: &egui::Painter,
    geometry: crate::viewport::CanvasLayout,
    mask: &RepairMask,
    offset: [f64; 2],
    color: egui::Color32,
    width: f32,
) {
    for [mut start, mut end] in mask_boundary_segments(mask) {
        start[0] += offset[0];
        start[1] += offset[1];
        end[0] += offset[0];
        end[1] += offset[1];
        let points = [
            screen_source_point(geometry, start),
            screen_source_point(geometry, end),
        ];
        painter.line_segment(
            points,
            egui::Stroke::new(
                width + 1.,
                egui::Color32::from_black_alpha((u16::from(color.a()) * 2 / 3) as u8),
            ),
        );
        painter.line_segment(points, egui::Stroke::new(width, color));
    }
}

fn mask_anchor(mask: &RepairMask) -> [f64; 2] {
    let origin = mask.origin();
    let size = mask.size();
    let center = [
        f64::from(origin[0]) + f64::from(size[0]) * 0.5,
        f64::from(origin[1]) + f64::from(size[1]) * 0.5,
    ];
    mask.selected_points()
        .min_by(|a, b| {
            let distance = |point: [u32; 2]| {
                (f64::from(point[0]) + 0.5 - center[0]).powi(2)
                    + (f64::from(point[1]) + 0.5 - center[1]).powi(2)
            };
            distance(*a).total_cmp(&distance(*b))
        })
        .map_or(center, |point| {
            [f64::from(point[0]) + 0.5, f64::from(point[1]) + 0.5]
        })
}

fn distance_to_segment(point: egui::Pos2, start: egui::Pos2, end: egui::Pos2) -> f32 {
    let segment = end - start;
    let length_squared = segment.length_sq();
    if length_squared == 0. {
        return point.distance(start);
    }
    let along = ((point - start).dot(segment) / length_squared).clamp(0., 1.);
    point.distance(start + along * segment)
}

fn repair_outline_hit(
    geometry: crate::viewport::CanvasLayout,
    mask: &RepairMask,
    point: egui::Pos2,
) -> bool {
    let [x, y] = mask.origin();
    let [width, height] = mask.size();
    // Hovering needs this test every frame; reject distant masks before tracing their edges.
    if !geometry
        .screen_region(SourceRegion {
            x,
            y,
            width,
            height,
        })
        .expand(9.)
        .contains(point)
    {
        return false;
    }
    mask_boundary_segments(mask).into_iter().any(|segment| {
        distance_to_segment(
            point,
            screen_source_point(geometry, segment[0]),
            screen_source_point(geometry, segment[1]),
        ) <= 8.
    })
}

impl Editor {
    pub(super) fn dusting(&self) -> bool {
        self.document.visit.dust.cleanup.is_active()
    }

    fn dust_session(&self) -> Option<Rc<Interaction>> {
        self.document.visit.dust.interaction()
    }

    #[cfg(test)]
    pub(super) fn dust_outlines(&self) -> bool {
        self.dust_session()
            .is_some_and(|session| session.edit.borrow().show_masks)
    }
}

impl Document {
    pub(super) fn dust_repairs(&self, source: SourceId) -> Option<&RepairSet> {
        self.project
            .source(source)
            .ok()
            .map(|source| &source.repairs)
            .filter(|set| !set.repairs().is_empty())
    }
}

impl Editor {
    #[cfg(test)]
    pub(super) fn dust_repairs_mut(&mut self, source: SourceId) -> RefMut<'_, RepairSet> {
        RefMut::map(self.document.fixture(), |document| {
            &mut document
                .project
                .source_mut(source)
                .expect("accepted source")
                .repairs
        })
    }

    pub(super) fn reset_dust_repairs(&mut self, source: SourceId) {
        let result = (|| -> Result<(), Error> {
            let mut transaction = self.edit_photo("Reset Dust repairs")?;
            transaction.try_update(|project| {
                project
                    .source_mut(source)
                    .map(|source| source.repairs.clear())
            })?;
            self.commit_project(transaction)
        })();
        if let Err(error) = result {
            self.status.set(error.to_string());
            return;
        }
        self.document.dust.clear_repairs(source);
        if self.document.viewer.id() == Some(source)
            && let Some(session) = self.dust_session()
        {
            *session.searches.borrow_mut() = Default::default();
            let mut edit = session.edit.borrow_mut();
            edit.mask_draft = None;
            edit.donor_draft = None;
        }
    }

    pub(super) fn begin_dust_cleanup(&mut self) {
        if !self.document.accepted().project.input.ready() || !self.tool_start_available() {
            return;
        }
        if self.document.visit.dust.brush_source != self.document.viewer.id()
            && let (Some(source), Some(active)) =
                (self.document.viewer.id(), self.document.viewer.area())
        {
            self.document.visit.dust.brush_size = initial_brush_size(active);
            self.document.visit.dust.brush_source = Some(source);
        }
        let tool = DustTool::new(self.gpu.clone());
        let preview = Rc::downgrade(&tool.interaction);
        if self.prepare_tool() {
            self.document.viewer.set_source(false);
            self.document.visit.dust.cleanup = self.document.visit.tools.install(tool);
            self.document.visit.dust.preview = preview;
        }
    }

    pub(super) fn selected_dust_repair(&self) -> Option<RepairId> {
        let source = self.document.viewer.id()?;
        self.document
            .dust
            .selected
            .get(&source)
            .copied()
            .filter(|id| {
                self.document
                    .accepted()
                    .dust_repairs(source)
                    .is_some_and(|set| set.repairs().iter().any(|repair| repair.id == *id))
            })
    }

    fn dust_repair_current(&self, source: SourceId, previous: &Repair) -> bool {
        self.document
            .accepted()
            .dust_repairs(source)
            .is_some_and(|repairs| repairs.repairs().contains(previous))
    }

    fn effective_dust_repairs(&self, source: SourceId) -> Vec<Repair> {
        let document = self.document.accepted();
        let Ok(source) = document.project.source(source) else {
            return Vec::new();
        };
        let mut repairs = source.repairs.repairs().to_vec();
        if self.document.viewer.id() == Some(source.id)
            && let Some(session) = self.dust_session()
        {
            session.edit.borrow().apply_repairs(&mut repairs);
        }
        repairs
    }

    fn effective_dust_repair(&self, source: SourceId, id: RepairId) -> Option<Repair> {
        self.effective_dust_repairs(source)
            .into_iter()
            .find(|repair| repair.id == id)
    }

    #[cfg(test)]
    pub(super) fn dust_signature(&self) -> Option<Signature> {
        self.neutral_source_signature().ok()
    }
}

impl Edit {
    fn has_draft(&self) -> bool {
        self.mask_draft.is_some() || self.donor_draft.is_some()
    }

    fn apply_repairs(&self, repairs: &mut Vec<Repair>) {
        if let Some(draft) = self.mask_draft.as_ref().filter(|draft| !draft.rejected)
            && let Some(previous) = &draft.previous
            && let Some(index) = repairs.iter().position(|repair| repair == previous)
        {
            if let Ok(mask) = draft.mask() {
                repairs[index].mask = mask;
            } else {
                repairs.remove(index);
            }
        }
        if let Some(donor) = &self.donor_draft
            && let Some(repair) = repairs.iter_mut().find(|repair| **repair == donor.previous)
        {
            repair.offset = donor.offset;
        }
    }
}

impl Interaction {
    fn photograph(
        &self,
        document: &DocumentScope,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let mut recipe = document.photograph()?;
        self.edit.borrow().apply_repairs(&mut recipe.repairs);
        Ok(recipe)
    }
}

impl tool::WorkspaceTool for DustTool {
    fn roll_preview(&self, editor: &Editor) -> tool::RollPreview {
        let mut preview = tool::RollPreview::default();
        if self.interaction.edit.borrow().has_draft()
            && let Some(id) = editor.document.viewer.id()
            && let Ok(recipe) = self.interaction.photograph(&editor.document)
        {
            preview.images.photograph = Some((id, Arc::new(recipe)));
        }
        preview
    }

    fn presentation(&self, _editor: &Editor) -> tool::Presentation {
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Dust,
                title: "Dust repair",
            },
            actions: tool::Actions::Done,
            warning: self
                .interaction
                .mask_draft()
                .is_some_and(|draft| draft.rejected)
                .then(|| "Stroke too large. Release and try a smaller stroke.".into()),
            guidance: None,
            help: "Draw and release to start a repair. Click an outline to select it.\nShift-drag adds to the selected mask; Option/Alt-drag subtracts. Delete removes the repair.\nDrag the source outline to move the donor. Hold H to hide outlines.",
            navigation_help: Some("Scroll changes brush size · Cmd/Ctrl-scroll or pinch zooms"),
            fit_label: "Fit",
            inspection: Default::default(),
        }
    }

    fn drawer(
        &mut self,
        body: &mut ui::DrawerBody<'_>,
        editor: &mut Editor,
        _cx: &UiContext<'_, Editor>,
    ) {
        self.interaction.searches.borrow_mut().prune();
        let Some(source) = editor.document.viewer.id() else {
            return;
        };
        let repair_count = editor
            .document
            .accepted()
            .dust_repairs(source)
            .map_or(0, |set| set.repairs().len());
        let searching = !self.interaction.searches.borrow().is_empty();
        if searching {
            body.progress("Finding a clean patch…");
        }
        let reset_enabled = !editor.interaction_blocked()
            && editor.document.viewer.area().is_some()
            && self.interaction.donor().is_none()
            && (repair_count > 0 || searching);
        let (_, reset) = body.with_tool(
            ui::SectionTool {
                icon: ui::Icon::Reset,
                enabled: reset_enabled,
                name: "Reset dust repairs",
                help: "Remove all repairs from this photo.",
            },
            |row| {
                if !searching && repair_count == 0 {
                    row.guidance("Draw over a blemish.");
                } else {
                    let unit = if repair_count == 1 {
                        "repair"
                    } else {
                        "repairs"
                    };
                    row.status(&format!("{repair_count} {unit}"));
                }
            },
        );
        body.controls(|ui| {
            let size = &mut editor.document.visit.dust.brush_size;
            let mut pixels = f64::from(*size);
            ui::ParameterRow::new(
                "dust-brush-size",
                "Brush size",
                f64::from(MIN_BRUSH_SIZE)..=f64::from(MAX_BRUSH_SIZE),
            )
            .step(1.)
            .decimals(0)
            .unit("px")
            .help("Diameter in pixels of the original photo.")
            .show(ui, &mut pixels);
            *size = pixels.round() as u32;
            ui.checkbox(
                &mut self.interaction.edit.borrow_mut().show_masks,
                "Show repair outlines",
            );
        });
        if reset.clicked() {
            editor.reset_dust_repairs(source);
            editor.status.set("Dust repairs reset");
        }
    }

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        selected: Option<Composition>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<canvas::Paint> {
        self.update_feedback(editor, cx);
        let interaction = &self.interaction;

        let mut viewport = editor.document.viewer.viewport();
        let layout = canvas.layout(&mut viewport, selected?);
        if canvas.ui.is_enabled() {
            interaction.adjust_dust_brush_from_scroll(editor, canvas.ui, layout);
        }
        let (layout, panning) = canvas.navigate_explicit(&mut viewport, layout);
        editor.document.viewer.set_viewport(viewport);
        let canvas_pointer =
            canvas.response.hovered() || canvas.response.is_pointer_button_down_on();
        canvas.ui.add_enabled_ui(!panning, |ui| {
            interaction.dust_interaction(editor, ui, canvas.response, layout, cx);
        });
        let viewer = editor.document.viewer.handle();
        let displayed = if editor.document.viewer.showing_source() {
            viewer.paint(canvas, layout.view(), &cx.executor())
        } else {
            let photograph = interaction.photograph(&editor.document);
            viewer.paint_photograph(canvas, layout.view(), photograph, &cx.executor())
        };
        interaction.paint_dust(editor, canvas.ui, layout, canvas_pointer);
        if canvas_pointer
            && canvas.ui.is_enabled()
            && displayed.is_some()
            && !panning
            && !editor.document.viewer.showing_source()
        {
            let (point, modifying, space) = canvas.ui.input(|input| {
                (
                    input.pointer.hover_pos(),
                    input.modifiers.alt || input.modifiers.shift,
                    input.key_down(egui::Key::Space),
                )
            });

            if !space && point.is_some_and(|point| layout.image.contains(point)) {
                canvas.ui.ctx().set_cursor_icon(
                    interaction.dust_canvas_cursor(editor, layout, point, modifying),
                );
            }
        }
        Some(canvas::Paint { layout, displayed })
    }

    fn action(&mut self, action: tool::Action, editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        if matches!(action, tool::Action::Dismiss) && !editor.interaction_blocked() {
            if !self.interaction.searches.borrow().is_empty() {
                editor.status.set("Unfinished Dust strokes discarded");
            }
            editor.end_tool();
        }
    }
}

impl DustTool {
    fn new(gpu: Option<GpuHandles>) -> Self {
        Self {
            interaction: Rc::new(Interaction {
                gpu,
                edit: Rc::new(RefCell::new(Edit {
                    show_masks: true,
                    ..Default::default()
                })),
                searches: RefCell::default(),
                feedback: Rc::default(),
            }),
            feedback_task: None,
        }
    }
}

impl Interaction {
    fn mask_draft(&self) -> Option<Ref<'_, MaskDraft>> {
        Ref::filter_map(self.edit.borrow(), |edit| edit.mask_draft.as_ref()).ok()
    }

    fn mask_draft_mut(&self) -> Option<RefMut<'_, MaskDraft>> {
        RefMut::filter_map(self.edit.borrow_mut(), |edit| edit.mask_draft.as_mut()).ok()
    }

    fn set_mask(&self, value: Option<MaskDraft>) {
        self.edit.borrow_mut().mask_draft = value;
    }

    fn donor(&self) -> Option<DonorDraft> {
        self.edit.borrow().donor_draft.clone()
    }

    fn donor_mut(&self) -> Option<RefMut<'_, DonorDraft>> {
        RefMut::filter_map(self.edit.borrow_mut(), |edit| edit.donor_draft.as_mut()).ok()
    }

    fn set_donor(&self, value: Option<DonorDraft>) {
        self.edit.borrow_mut().donor_draft = value;
    }

    fn take_donor(&self) -> Option<DonorDraft> {
        self.edit.borrow_mut().donor_draft.take()
    }

    fn dust_interaction(
        &self,
        editor: &mut Editor,
        ui: &egui::Ui,
        response: &egui::Response,
        geometry: crate::viewport::CanvasLayout,
        cx: &UiContext<'_, Editor>,
    ) {
        if editor.document.viewer.showing_source() {
            return;
        }
        let modifies = ui.input(|input| {
            input
                .raw
                .events
                .iter()
                .find_map(|event| match event {
                    egui::Event::PointerButton {
                        button: egui::PointerButton::Primary,
                        modifiers,
                        ..
                    } => Some(*modifiers),
                    _ => None,
                })
                .unwrap_or(input.modifiers)
        });
        let allowed = !editor.interaction_blocked()
            && ui.is_enabled()
            && !ui.input(|i| i.key_down(egui::Key::Space));
        if allowed {
            let started = response.drag_started_by(egui::PointerButton::Primary);
            let clicked = response.clicked_by(egui::PointerButton::Primary);
            let start = started
                .then(|| ui.input(|i| i.pointer.press_origin()))
                .flatten()
                .or_else(|| response.interact_pointer_pos());
            if (started || clicked)
                && self.mask_draft().is_none()
                && !self.dust_donor_dragging()
                && let Some(point) = start.filter(|p| geometry.image.contains(*p))
            {
                response.request_focus();
                if modifies.alt || modifies.shift {
                    if let Some(id) = editor.selected_dust_repair() {
                        self.begin_dust_mask(editor, Some(id));
                    }
                } else if let Some(id) = self.dust_repair_at(editor, geometry, point) {
                    self.select_dust_repair(editor, id);
                } else if self.dust_donor_at(editor, geometry, point) {
                    if started {
                        self.begin_dust_donor_drag(editor, geometry, point);
                    }
                } else {
                    self.begin_dust_mask(editor, None);
                }
                if self.mask_draft().is_some() {
                    self.begin_dust_stroke();
                    self.paint_dust_stroke(editor, geometry, point, modifies.alt);
                }
            }
            if response.dragged_by(egui::PointerButton::Primary)
                && let Some(point) = response.interact_pointer_pos()
            {
                if self.dust_donor_dragging() {
                    self.drag_dust_donor(editor, geometry, point);
                } else if self.mask_draft().is_some() {
                    self.paint_dust_stroke(editor, geometry, point, modifies.alt);
                }
            }
            if clicked {
                self.commit_dust_mask(editor, cx);
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            self.end_dust_stroke();
            self.end_dust_donor_drag(editor);
            self.commit_dust_mask(editor, cx);
        }
        if allowed && ui::focused_delete(response, &editor.workspace_input) {
            self.delete_selected_dust_repair(editor);
        }
    }

    fn begin_dust_mask(&self, editor: &mut Editor, target: Option<RepairId>) {
        if let (Some(source), Some(repair)) = (editor.document.viewer.id(), target)
            && self.searches.borrow().has_target(source, repair)
        {
            editor
                .status
                .set("Wait for this repair's donor search before editing its mask");
            return;
        }
        self.edit.borrow_mut().show_masks = true;
        self.set_donor(None);
        let previous = target.and_then(|id| {
            let source = editor.document.viewer.id()?;
            editor
                .document
                .accepted()
                .dust_repairs(source)?
                .repairs()
                .iter()
                .find(|repair| repair.id == id)
                .cloned()
        });
        if target.is_some() && previous.is_none() {
            return;
        }
        self.set_mask(Some(MaskDraft::new(previous)));
    }

    fn cancel_dust_mask(&self) {
        self.set_mask(None);
        self.set_donor(None);
    }

    fn commit_dust_mask(&self, editor: &mut Editor, cx: &UiContext<'_, Editor>) {
        let Some((previous, empty)) = self
            .mask_draft()
            .map(|draft| (draft.previous.clone(), draft.pixels.is_empty()))
        else {
            return;
        };
        if previous.as_ref().is_some_and(|previous| {
            editor
                .document
                .viewer
                .id()
                .is_none_or(|source| !editor.dust_repair_current(source, previous))
        }) {
            self.cancel_dust_mask();
            editor
                .status
                .set("Dust mask discarded: repair changed during gesture");
            return;
        }
        if empty {
            self.cancel_dust_mask();
            if let Some(previous) = previous {
                self.delete_dust_repair(editor, previous.id);
            }
        } else {
            self.apply_dust_mask(editor, cx);
        }
    }

    fn adjust_dust_brush_from_scroll(
        &self,
        editor: &mut Editor,
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
    ) {
        if editor.document.viewer.showing_source() {
            return;
        }
        let delta = ui.input_mut(|input| {
            if input
                .pointer
                .hover_pos()
                .is_none_or(|point| !geometry.image.contains(point))
            {
                return 0.;
            }
            let delta = input
                .raw
                .events
                .iter()
                .filter_map(|event| match event {
                    egui::Event::MouseWheel {
                        delta, modifiers, ..
                    } if !modifiers.command && !modifiers.ctrl => Some(delta.x + delta.y),
                    _ => None,
                })
                .sum();
            // Egui smooths wheel input across later frames. Cleanup owns an ordinary
            // wheel gesture for brush sizing, so suppress both its first pan and tail.
            input.smooth_scroll_delta = egui::Vec2::ZERO;
            delta
        });
        if delta.abs() < f32::EPSILON {
            return;
        }
        let step = ((delta.abs() / 12.).round() as u32).max(1);
        editor.document.visit.dust.brush_size = if delta > 0. {
            editor
                .document
                .visit
                .dust
                .brush_size
                .saturating_add(step)
                .min(MAX_BRUSH_SIZE)
        } else {
            editor
                .document
                .visit
                .dust
                .brush_size
                .saturating_sub(step)
                .max(MIN_BRUSH_SIZE)
        };
    }

    fn apply_dust_mask(&self, editor: &mut Editor, cx: &UiContext<'_, Editor>) {
        let Some(source) = editor.document.viewer.id() else {
            self.cancel_dust_mask();
            return;
        };
        if self.mask_draft().is_some_and(|draft| draft.rejected) {
            self.cancel_dust_mask();
            editor
                .status
                .set("Dust stroke rejected: repair budget exceeded; no changes applied");
            return;
        }
        let Some((previous, mask)) = self
            .mask_draft()
            .map(|draft| (draft.previous.clone(), draft.mask()))
        else {
            return;
        };
        let mask = match mask {
            Ok(mask) => mask,
            Err(error) => {
                editor.status.set(format!("Dust mask rejected: {error}"));
                self.cancel_dust_mask();
                return;
            }
        };
        if let Some(previous) = &previous
            && previous.mask == mask
        {
            self.cancel_dust_mask();
            return;
        }
        self.cancel_dust_mask();
        editor.status.set("Finding a donor…");
        self.find_dust_donor(editor, source, previous, mask, cx);
    }

    fn dust_source_position(
        &self,
        editor: &Editor,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> Option<[f64; 2]> {
        if !geometry.image.contains(point) {
            return None;
        }
        let source = geometry
            .composition
            .frame_to_source(geometry.frame_point(point))
            .0;
        let active = editor.document.viewer.area()?;
        (source[0] >= f64::from(active.x)
            && source[1] >= f64::from(active.y)
            && source[0] < f64::from(active.x + active.width)
            && source[1] < f64::from(active.y + active.height))
        .then_some(source)
    }

    fn begin_dust_stroke(&self) {
        if let Some(mut draft) = self.mask_draft_mut() {
            draft.clear_stroke();
        }
    }

    fn paint_dust_stroke(
        &self,
        editor: &mut Editor,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
        temporary_erase: bool,
    ) {
        let Some(position) = self.dust_source_position(editor, geometry, point) else {
            self.end_dust_stroke();
            return;
        };
        let Some(mut draft) = self.mask_draft_mut() else {
            return;
        };
        if draft.rejected {
            return;
        }
        let active = editor
            .document
            .viewer
            .area()
            .expect("selected photo geometry");
        let erase = temporary_erase;
        let brush_size = editor.document.visit.dust.brush_size;
        if brush_stroke(&mut draft, position, brush_size, erase, active).is_err() {
            draft.rejected = true;
            editor
                .status
                .set("Dust stroke too large; release to discard it");
        }
    }

    fn end_dust_stroke(&self) {
        if let Some(mut draft) = self.mask_draft_mut() {
            draft.clear_stroke();
        }
    }

    fn dust_canvas_cursor(
        &self,
        editor: &Editor,
        geometry: crate::viewport::CanvasLayout,
        point: Option<egui::Pos2>,
        modifying: bool,
    ) -> egui::CursorIcon {
        if self.dust_donor_dragging() {
            egui::CursorIcon::Grabbing
        } else if modifying || self.mask_draft().is_some() {
            egui::CursorIcon::Crosshair
        } else if point.is_some_and(|p| self.dust_repair_at(editor, geometry, p).is_some()) {
            egui::CursorIcon::PointingHand
        } else if point.is_some_and(|p| self.dust_donor_at(editor, geometry, p)) {
            egui::CursorIcon::Grab
        } else {
            egui::CursorIcon::Crosshair
        }
    }

    fn dust_repair_at(
        &self,
        editor: &Editor,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> Option<RepairId> {
        if editor.interaction_blocked()
            || editor.document.viewer.showing_source()
            || !self.edit.borrow().show_masks
            || self.donor().is_some()
        {
            return None;
        }
        let source_point = self.dust_source_position(editor, geometry, point)?;
        let pixel = [
            source_point[0].floor() as u32,
            source_point[1].floor() as u32,
        ];
        let source = editor.document.viewer.id()?;
        let document = editor.document.accepted();
        let set = document.dust_repairs(source)?;
        let selected = editor.selected_dust_repair();
        set.repairs()
            .iter()
            .filter(|repair| Some(repair.id) == selected)
            .chain(
                set.repairs()
                    .iter()
                    .rev()
                    .filter(|repair| Some(repair.id) != selected),
            )
            .find(|repair| {
                repair.mask.contains(pixel) || repair_outline_hit(geometry, &repair.mask, point)
            })
            .map(|repair| repair.id)
    }

    fn select_dust_repair(&self, editor: &mut Editor, id: RepairId) {
        if let Some(source) = editor.document.viewer.id()
            && editor
                .document
                .accepted()
                .dust_repairs(source)
                .is_some_and(|set| set.repairs().iter().any(|repair| repair.id == id))
        {
            self.searches.borrow_mut().manual_selection(source);
            editor.document.dust.selected.insert(source, id);
        }
    }

    fn delete_selected_dust_repair(&self, editor: &mut Editor) {
        if let Some(id) = editor.selected_dust_repair() {
            self.delete_dust_repair(editor, id);
        }
    }

    fn delete_dust_repair(&self, editor: &mut Editor, id: RepairId) {
        let Some(source) = editor.document.viewer.id() else {
            return;
        };
        self.cancel_dust_mask();
        let result = (|| -> Result<(), Error> {
            let mut transaction = editor.edit_photo("Delete Dust repair")?;
            transaction.try_update(|project| project.source_mut(source)?.repairs.remove(id))?;
            editor.commit_project(transaction)
        })();
        if result.is_ok() {
            editor.document.dust.removed(source, id);
            self.searches.borrow_mut().cancel_target(source, id);
            editor.status.set("Dust repair deleted");
        }
    }

    fn dust_donor_regions(&self, editor: &Editor) -> Vec<DonorRegion> {
        self.dust_donor_regions_inner(editor).unwrap_or_default()
    }

    fn dust_donor_regions_inner(&self, editor: &Editor) -> Option<Vec<DonorRegion>> {
        let source = editor.document.viewer.id()?;
        let repair_id = self
            .donor()
            .map(|draft| draft.previous.id)
            .or_else(|| self.mask_draft().and_then(|draft| draft.target()))
            .or_else(|| {
                self.mask_draft()
                    .is_none()
                    .then(|| editor.selected_dust_repair())
                    .flatten()
            })?;
        if self.searches.borrow().has_target(source, repair_id) {
            return None;
        }
        let effective = editor.effective_dust_repair(source, repair_id)?;
        let active = editor.document.viewer.area()?;
        let target = donor_target(&effective.mask, active).ok()?;
        let donor = SourceRegion {
            x: u32::try_from(i64::from(target.x) + i64::from(effective.offset[0])).ok()?,
            y: u32::try_from(i64::from(target.y) + i64::from(effective.offset[1])).ok()?,
            width: target.width,
            height: target.height,
        };
        Some(vec![DonorRegion {
            mask: effective.mask,
            target,
            donor,
        }])
    }

    fn dust_donor_at(
        &self,
        editor: &Editor,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> bool {
        self.dust_donor_hit(editor, geometry, point).is_some()
    }

    fn dust_donor_hit(
        &self,
        editor: &Editor,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> Option<DonorRegion> {
        if !self.edit.borrow().show_masks {
            return None;
        }
        let position = self.dust_source_position(editor, geometry, point)?;
        self.dust_donor_regions(editor).into_iter().find(|region| {
            let offset = [
                f64::from(region.donor.x) - f64::from(region.target.x),
                f64::from(region.donor.y) - f64::from(region.target.y),
            ];
            let target = [position[0] - offset[0], position[1] - offset[1]];
            let inside = target[0] >= 0.
                && target[1] >= 0.
                && region
                    .mask
                    .contains([target[0].floor() as u32, target[1].floor() as u32]);
            let anchor = mask_anchor(&region.mask);
            inside
                || screen_source_point(geometry, [anchor[0] + offset[0], anchor[1] + offset[1]])
                    .distance(point)
                    <= 10.
        })
    }

    fn begin_dust_donor_drag(
        &self,
        editor: &mut Editor,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) {
        let Some(region) = self.dust_donor_hit(editor, geometry, point) else {
            return;
        };
        let Some(source_point) = self.dust_source_position(editor, geometry, point) else {
            return;
        };
        if self.donor().is_none() {
            let Some(previous) = editor.document.viewer.id().and_then(|source| {
                let id = editor.selected_dust_repair()?;
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)?
                    .repairs()
                    .iter()
                    .find(|repair| repair.id == id)
                    .cloned()
            }) else {
                return;
            };
            let (target, donor) = (region.target, region.donor);
            let (Ok(offset_x), Ok(offset_y)) = (
                i32::try_from(i64::from(donor.x) - i64::from(target.x)),
                i32::try_from(i64::from(donor.y) - i64::from(target.y)),
            ) else {
                return;
            };
            let offset = [offset_x, offset_y];
            self.set_donor(Some(DonorDraft {
                previous,
                offset,
                drag: None,
            }));
        }
        if let Some(mut draft) = self.donor_mut() {
            draft.drag = Some(DonorDrag {
                source: source_point,
                offset: draft.offset,
            });
        }
    }

    fn drag_dust_donor(
        &self,
        editor: &mut Editor,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) {
        let Some(position) = self.dust_source_position(editor, geometry, point) else {
            return;
        };
        let Some(active) = editor.document.viewer.area() else {
            return;
        };
        let Some(draft) = self.donor() else {
            return;
        };
        if editor
            .document
            .viewer
            .id()
            .is_none_or(|source| !editor.dust_repair_current(source, &draft.previous))
        {
            return;
        }
        let Ok(target) = donor_target(&draft.previous.mask, active) else {
            return;
        };
        let Some(mut draft) = self.donor_mut() else {
            return;
        };
        let Some(drag) = draft.drag else {
            return;
        };
        let requested = [
            i64::from(drag.offset[0]) + (position[0] - drag.source[0]).round() as i64,
            i64::from(drag.offset[1]) + (position[1] - drag.source[1]).round() as i64,
        ];
        let minimum = [
            i64::from(active.x) - i64::from(target.x),
            i64::from(active.y) - i64::from(target.y),
        ];
        let maximum = [
            i64::from(active.x + active.width) - i64::from(target.x + target.width),
            i64::from(active.y + active.height) - i64::from(target.y + target.height),
        ];
        let offset = [
            requested[0].clamp(minimum[0], maximum[0]) as i32,
            requested[1].clamp(minimum[1], maximum[1]) as i32,
        ];
        if draft.offset != offset {
            draft.offset = offset;
        }
    }

    fn dust_donor_dragging(&self) -> bool {
        self.donor().is_some_and(|draft| draft.drag.is_some())
    }

    fn end_dust_donor_drag(&self, editor: &mut Editor) {
        let Some(draft) = self.take_donor() else {
            return;
        };
        if draft.drag.is_none() {
            return;
        }
        let Some(source) = editor.document.viewer.id() else {
            return;
        };
        if !editor.dust_repair_current(source, &draft.previous) {
            editor
                .status
                .set("Dust donor discarded: repair changed during gesture");
            return;
        }
        let mask = &draft.previous.mask;
        if draft.offset == draft.previous.offset {
            return;
        }
        let mut transaction = match editor.edit_photo("Dust donor") {
            Ok(edit) => edit,
            Err(error) => {
                editor.status.set(error.to_string());
                return;
            }
        };
        let result = editor
            .document
            .viewer
            .area()
            .ok_or(Error::InvalidParameter("manual donor unavailable"))
            .and_then(|active| validate_dust_offset(draft.offset, mask, active))
            .and_then(|()| {
                transaction.try_update(|project| {
                    project
                        .source_mut(source)?
                        .repairs
                        .set_offset(draft.previous.id, draft.offset)
                })
            });
        match result {
            Ok(()) => {
                if let Err(error) = editor.commit_project(transaction) {
                    editor.status.set(error.to_string());
                    return;
                }
                editor.status.set("Dust source updated");
            }
            Err(error) => {
                editor.status.set(format!("Dust source rejected: {error}"));
            }
        }
    }

    fn paint_dust(
        &self,
        editor: &Editor,
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
        canvas_pointer: bool,
    ) {
        let Some(source) = editor.document.viewer.id() else {
            return;
        };
        if editor.document.viewer.showing_source() {
            return;
        }
        let painter = ui.painter().with_clip_rect(geometry.canvas);
        let overlays_hidden = ui.input(|input| input.key_down(egui::Key::H));
        let show_masks = self.edit.borrow().show_masks;
        if show_masks && !overlays_hidden {
            self.paint_repair_outlines(editor, source, ui, geometry, &painter);
        }
        if !overlays_hidden {
            self.paint_mask_outline(ui, geometry, &painter);
        }
        if canvas_pointer {
            self.paint_brush_cursor(editor, ui, geometry, &painter);
        }
        if show_masks && !overlays_hidden {
            self.paint_donor_guides(editor, ui, geometry, &painter);
        }
    }

    fn paint_repair_outlines(
        &self,
        editor: &Editor,
        source: SourceId,
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
        painter: &egui::Painter,
    ) {
        let document = editor.document.accepted();
        let set = document.dust_repairs(source);
        let selected = editor.selected_dust_repair();
        let capture = self.photograph(&editor.document).ok();
        let mask_target = self.mask_draft().and_then(|draft| draft.target());
        let searches = self.searches.borrow();
        for repair in set.into_iter().flat_map(RepairSet::repairs) {
            if mask_target == Some(repair.id) || searches.has_target(source, repair.id) {
                continue;
            }
            let feedback = capture.as_ref().map_or(RepairFeedback::Pending, |capture| {
                self.feedback.borrow().repair(capture, repair)
            });
            let active = selected == Some(repair.id);
            let color = if mask_target.is_some() {
                egui::Color32::from_white_alpha(45)
            } else if feedback == RepairFeedback::Failed {
                ui.visuals().error_fg_color.linear_multiply(0.7)
            } else if feedback == RepairFeedback::Pending {
                egui::Color32::from_rgb(235, 180, 80).linear_multiply(0.7)
            } else if active {
                egui::Color32::from_rgb(100, 220, 240)
            } else {
                egui::Color32::from_white_alpha(85)
            };
            paint_mask_outline(
                painter,
                geometry,
                &repair.mask,
                [0., 0.],
                color,
                if active { 1.5 } else { 1. },
            );
        }
        for mask in searches.masks(source) {
            paint_mask_outline(
                painter,
                geometry,
                mask,
                [0., 0.],
                ui.visuals().weak_text_color(),
                1.5,
            );
        }
    }

    fn paint_mask_outline(
        &self,
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
        painter: &egui::Painter,
    ) {
        if let Some(mask) = self.mask_draft().and_then(|draft| draft.mask().ok()) {
            paint_mask_outline(
                painter,
                geometry,
                &mask,
                [0., 0.],
                if self.mask_draft().is_some_and(|draft| draft.rejected) {
                    ui.visuals().error_fg_color
                } else {
                    egui::Color32::from_rgb(100, 220, 240)
                },
                1.,
            );
        }
    }

    fn paint_brush_cursor(
        &self,
        editor: &Editor,
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
        painter: &egui::Painter,
    ) {
        let (point, add, erase, hide_cursor) = ui.ctx().input(|input| {
            (
                input.pointer.hover_pos(),
                input.modifiers.shift,
                input.modifiers.alt,
                input.key_down(egui::Key::H) || input.key_down(egui::Key::Space),
            )
        });
        if !editor.document.viewer.showing_source()
            && !self.dust_donor_dragging()
            && !hide_cursor
            && let Some(point) = point
            && self.dust_canvas_cursor(editor, geometry, Some(point), add || erase)
                == egui::CursorIcon::Crosshair
            && let Some(source_point) = self.dust_source_position(editor, geometry, point)
        {
            let center = screen_source_point(geometry, source_point);
            let radius =
                (editor.document.visit.dust.brush_size as f32 * 0.5 * geometry.scale).max(2.);
            painter.circle_stroke(
                center,
                radius + 0.5,
                egui::Stroke::new(2., egui::Color32::from_black_alpha(170)),
            );
            painter.circle_stroke(
                center,
                radius,
                egui::Stroke::new(
                    1.5,
                    if self.mask_draft().is_some_and(|draft| draft.rejected) {
                        ui.visuals().error_fg_color
                    } else if erase {
                        egui::Color32::from_rgb(240, 120, 100)
                    } else if add {
                        egui::Color32::from_rgb(100, 220, 240)
                    } else {
                        egui::Color32::WHITE
                    },
                ),
            );
        }
    }

    fn paint_donor_guides(
        &self,
        editor: &Editor,
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
        painter: &egui::Painter,
    ) {
        let failed = self
            .photograph(&editor.document)
            .ok()
            .is_some_and(|capture| {
                capture
                    .repairs
                    .iter()
                    .find(|repair| Some(repair.id) == editor.selected_dust_repair())
                    .is_some_and(|repair| {
                        self.feedback.borrow().repair(&capture, repair) == RepairFeedback::Failed
                    })
            });
        let target_color = if failed {
            ui.visuals().error_fg_color
        } else {
            egui::Color32::WHITE
        };
        let donor_color = if failed {
            ui.visuals().error_fg_color
        } else {
            egui::Color32::from_rgb(100, 220, 240)
        };
        for region in self.dust_donor_regions(editor) {
            let (target, donor, mask) = (region.target, region.donor, region.mask);
            let offset = [
                f64::from(donor.x) - f64::from(target.x),
                f64::from(donor.y) - f64::from(target.y),
            ];
            paint_mask_outline(painter, geometry, &mask, [0., 0.], target_color, 2.);
            paint_mask_outline(painter, geometry, &mask, offset, donor_color, 2.);
            let target_anchor = mask_anchor(&mask);
            let donor_anchor = [target_anchor[0] + offset[0], target_anchor[1] + offset[1]];
            painter.line_segment(
                [
                    screen_source_point(geometry, target_anchor),
                    screen_source_point(geometry, donor_anchor),
                ],
                egui::Stroke::new(1., egui::Color32::from_gray(220)),
            );
        }
    }
}

/// Released mask remains visible while its task runs.
#[derive(Clone)]
pub(super) struct PendingStroke {
    pub source: SourceId,
    pub mask: RepairMask,
    previous: Option<Repair>,
    neutral: crate::image_recipe::SourceRecipe,
    released: std::time::Instant,
    select: Cell<bool>,
}

impl PendingStroke {
    fn target(&self) -> Option<RepairId> {
        self.previous.as_ref().map(|repair| repair.id)
    }
}

type Applied = Result<Option<RepairId>, String>;

struct PendingSearch {
    stroke: Rc<PendingStroke>,
    task: crate::application::Task<Applied>,
}

#[derive(Default)]
struct SearchState {
    tasks: Vec<PendingSearch>,
}

impl SearchState {
    fn pending(&self) -> impl Iterator<Item = &PendingSearch> {
        self.tasks
            .iter()
            .filter(|pending| !pending.task.is_finished())
    }

    fn is_empty(&self) -> bool {
        self.pending().next().is_none()
    }

    // Outcomes are applied before task completion; pruning only releases finished handles.
    fn prune(&mut self) {
        self.tasks.retain(|pending| !pending.task.is_finished());
    }

    fn masks(&self, source: SourceId) -> impl Iterator<Item = &RepairMask> {
        self.pending()
            .filter(move |pending| pending.stroke.source == source)
            .map(|pending| &pending.stroke.mask)
    }

    fn has_target(&self, source: SourceId, repair: RepairId) -> bool {
        self.pending().any(|pending| {
            pending.stroke.source == source && pending.stroke.target() == Some(repair)
        })
    }

    fn cancel_target(&mut self, source: SourceId, repair: RepairId) {
        self.tasks.retain(|pending| {
            pending.stroke.source != source || pending.stroke.target() != Some(repair)
        });
    }

    fn manual_selection(&self, source: SourceId) {
        for pending in self
            .pending()
            .filter(|pending| pending.stroke.source == source)
        {
            pending.stroke.select.set(false);
        }
    }
}

async fn apply_stroke(
    input: SearchInput,
    stroke: Rc<PendingStroke>,
    active: SourceRegion,
    editing: Rc<RefCell<Edit>>,
    cx: UiContext<'_, Editor>,
) -> Applied {
    let choice = search::stroke(input).await;
    let select = stroke.select.get() && editing.borrow().mask_draft.is_none();
    cx.update(|editor| {
        let result = match choice {
            Ok(SearchOutcome::Candidate(offset)) => {
                validate_dust_offset(offset, &stroke.mask, active)
                    .map_err(|error| error.to_string())
                    .and_then(|()| editor.accept_donor(&stroke, offset, select))
                    .map(Some)
            }
            Ok(SearchOutcome::Impossible) => {
                editor
                    .status
                    .set("Dust stroke rejected: no clean donor placement; no changes applied");
                Ok(None)
            }
            Ok(SearchOutcome::Cancelled) => Ok(None),
            Err(error) => Err(error),
        };
        if let Err(error) = &result {
            editor
                .status
                .set(format!("Dust stroke not accepted: {error}"));
        }
        result
    })
    .unwrap_or(Ok(None))
}

#[cfg(test)]
impl Editor {
    pub(super) fn pending_dust_strokes(&self) -> Vec<PendingStroke> {
        self.dust_session().map_or_else(Vec::new, |session| {
            session
                .searches
                .borrow()
                .pending()
                .map(|pending| (*pending.stroke).clone())
                .collect()
        })
    }

    pub(super) fn dust_search_pending(&self) -> bool {
        self.dust_session()
            .is_some_and(|session| !session.searches.borrow().is_empty())
    }
}

impl Interaction {
    fn find_dust_donor(
        &self,
        editor: &mut Editor,
        source: SourceId,
        previous: Option<Repair>,
        mask: RepairMask,
        cx: &UiContext<'_, Editor>,
    ) {
        log::info!(pixels = mask.selected_points().count(), width = mask.size()[0], height = mask.size()[1]; "dust_stroke_released");
        let source_context = match editor.capture_source_context() {
            Ok(input) => input,
            Err(error) => {
                editor.status.set(error);
                return;
            }
        };
        let recipe = match self.photograph(&editor.document) {
            Ok(recipe) => recipe,
            Err(error) => {
                editor.status.set(error.to_string());
                return;
            }
        };
        let stroke = Rc::new(PendingStroke {
            released: std::time::Instant::now(),
            source,
            previous: previous.clone(),
            neutral: recipe.neutral.clone(),
            mask: mask.clone(),
            select: Cell::new(true),
        });
        let gpu = self.gpu.clone();
        #[cfg(test)]
        let worker = editor.document.dust.search_worker.clone();
        let active = editor
            .document
            .viewer
            .area()
            .expect("released stroke has source geometry");
        if previous.is_none() {
            editor.document.dust.selected.remove(&source);
        }
        {
            let mut searches = self.searches.borrow_mut();
            searches.prune();
            searches.manual_selection(source);
        }
        let model = stroke.clone();
        let editing = self.edit.clone();
        match cx.spawn(move |cx| async move {
            let context = match source_context.await {
                Ok(context) => context,
                Err(error) => {
                    cx.update(|editor| {
                        editor.status.set(format!("Dust stroke not accepted: {error}"));
                    });
                    return Err(error);
                }
            };
            log::info!(seconds = stroke.released.elapsed().as_secs_f64(); "dust_source_context_ready");
            let input = SearchInput {
                mask,
                previous_offset: previous.as_ref().map(|repair| repair.offset),
                recipe,
                context,
                gpu,
                #[cfg(test)]
                worker,
            };
            apply_stroke(input, stroke, active, editing, cx).await
        }) {
            Some(task) => self
                .searches
                .borrow_mut()
                .tasks
                .push(PendingSearch {
                    stroke: model,
                    task,
                }),
            None => editor.status.set("Dust stroke not accepted: Application stopped"),
        }
    }
}

impl Editor {
    fn accept_donor(
        &mut self,
        stroke: &PendingStroke,
        offset: [i32; 2],
        select: bool,
    ) -> Result<RepairId, String> {
        let source = stroke.source;
        let document = self.document.accepted();
        let current = document
            .image_recipe(source)
            .map_err(|error| error.to_string())?;
        if current.neutral != stroke.neutral
            || stroke
                .previous
                .as_ref()
                .is_some_and(|previous| !self.dust_repair_current(source, previous))
        {
            return Err("source or repair changed during donor search".into());
        }
        let mut transaction = self
            .edit_photo("Dust mask")
            .map_err(|error| error.to_string())?;
        let repair = transaction
            .try_update(|project| -> Result<RepairId, Error> {
                let photo = project.source_mut(source)?;
                if let Some(target) = stroke.target() {
                    photo.repairs.set_mask(target, stroke.mask.clone())?;
                    photo.repairs.set_offset(target, offset)?;
                    Ok(target)
                } else {
                    let id = document.ids.repair(photo)?;
                    photo.repairs.add(crate::dust_repair::Repair {
                        id,
                        origin: RepairOrigin::Manual,
                        mask: stroke.mask.clone(),
                        offset,
                    })?;
                    Ok(id)
                }
            })
            .map_err(|error| error.to_string())?;
        self.commit_project(transaction)
            .map_err(|error| error.to_string())?;
        if select {
            self.document.dust.selected.insert(source, repair);
        }

        log::info!(
            repair = repair.0,
            repairs = self.document.accepted().dust_repairs(source).unwrap().repairs().len(),
            seconds = stroke.released.elapsed().as_secs_f64();
            "dust_donor_accepted"
        );
        self.status.set("Donor selected");
        Ok(repair)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_brush_tracks_the_negative_short_side_with_practical_bounds() {
        let area = |width, height| SourceRegion {
            x: 0,
            y: 0,
            width,
            height,
        };
        assert_eq!(initial_brush_size(area(240, 176)), 4);
        assert_eq!(initial_brush_size(area(6_000, 4_000)), 40);
        assert_eq!(initial_brush_size(area(40_000, 30_000)), 128);
    }

    #[test]
    fn brush_dab_becomes_an_authoritative_nonrectangular_source_mask() {
        let active = SourceRegion {
            x: 100,
            y: 200,
            width: 40,
            height: 30,
        };
        let mut draft = MaskDraft::new(None);
        brush_dab(&mut draft, [110., 208.], 6, false, active).unwrap();
        let mask = draft.mask().unwrap();
        assert_eq!(mask.origin(), [107, 205]);
        assert_eq!(mask.size(), [6, 6]);
        assert!(mask.contains([110, 208]));
        assert!(!mask.contains([107, 205]));
    }

    #[test]
    fn mask_outline_follows_marked_pixels_instead_of_the_bounding_box() {
        let mask = RepairMask::new([10, 20], [2, 2], vec![true, true, true, false]).unwrap();
        let segments = mask_boundary_segments(&mask);
        assert!(segments.contains(&[[11., 21.], [12., 21.]]));
        assert!(segments.contains(&[[11., 21.], [11., 22.]]));
        assert!(!segments.contains(&[[10., 22.], [12., 22.]]));
    }

    #[test]
    fn brush_strokes_are_continuous_and_erasable() {
        let active = SourceRegion {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let mut draft = MaskDraft::new(None);
        brush_stroke(&mut draft, [10.5, 10.5], 4, false, active).unwrap();
        brush_stroke(&mut draft, [30.5, 10.5], 4, false, active).unwrap();
        for x in 10..=30 {
            assert!(draft.pixels.contains(&[x, 10]));
        }
        draft.clear_stroke();
        brush_stroke(&mut draft, [20.5, 10.5], 4, true, active).unwrap();
        assert!(!draft.pixels.contains(&[20, 10]));
    }

    #[test]
    fn committed_repair_sets_are_independent_per_source() {
        let mut editor = super::super::tests::fixture();
        super::super::tests::add_ready_fixture(&mut editor);
        let first_source = editor.document.viewer.id().unwrap();
        let mut second_record = editor
            .document
            .accepted()
            .project
            .source(first_source)
            .unwrap()
            .clone();
        second_record.path = "second.ARW".into();
        let second_source = editor
            .document
            .fixture()
            .project
            .add_source(second_record)
            .unwrap();
        let mask = || RepairMask::new([20, 20], [3, 3], vec![true; 9]).unwrap();
        let first = editor
            .dust_repairs_mut(first_source)
            .insert(mask(), RepairOrigin::Manual, [4, 0])
            .unwrap();
        let second = editor
            .dust_repairs_mut(second_source)
            .insert(mask(), RepairOrigin::Detected, [4, -2])
            .unwrap();
        assert_eq!(first, RepairId(1));
        assert_eq!(second, RepairId(1));
        editor.dust_repairs_mut(first_source).remove(first).unwrap();
        let document = editor.document.accepted();
        assert!(document.dust_repairs(first_source).is_none());
        let surviving = document.dust_repairs(second_source).unwrap().repairs();
        assert_eq!(surviving.len(), 1);
        assert_eq!(surviving[0].id, second);
        assert_eq!(surviving[0].offset, [4, -2]);
    }

    #[test]
    fn straightened_overlay_keeps_source_rectangle_as_a_quadrilateral() {
        let area = SourceRegion {
            x: 0,
            y: 0,
            width: 100,
            height: 80,
        };
        let composition = crate::geometry::Composition::with_crop(
            area,
            Default::default(),
            Default::default(),
            Some(crate::crop::Crop {
                center: [50., 40.],
                size: [60, 40],
                angle: 0.2,
            }),
        )
        .unwrap();
        let geometry = crate::viewport::CanvasLayout {
            canvas: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100., 80.)),
            image: egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(60., 40.)),
            area: crate::raw::Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 80,
            },
            composition,
            scale: 1.,
        };
        let points = screen_polygon(
            geometry,
            Coverage::rectangle(SourceRegion {
                x: 20,
                y: 20,
                width: 10,
                height: 5,
            }),
        );
        assert_ne!(points[0].y, points[1].y);
        assert_ne!(points[1].x, points[2].x);
    }
}
