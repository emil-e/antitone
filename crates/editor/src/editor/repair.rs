//! Direct mask and donor editing for one photo visit.
#[cfg(test)]
use super::*;
use super::{
    Document, GpuHandles,
    canvas::{
        self,
        outline::{distance_to_segment, screen_source_point},
    },
    context::Context,
    editing::{self, session::Writer},
    source, status, tool, ui, viewer,
    workspace_input::WorkspaceInput,
};
use crate::{
    Error,
    geometry::SourceRegion,
    project::SourceId,
    repair::{
        Repair, RepairId, RepairMask, RepairOrigin, RepairSet, SearchOutcome, donor_target,
        mask_within_budget, validate_offset,
    },
};
use std::{
    cell::{Cell, Ref, RefCell, RefMut},
    collections::{BTreeSet, HashMap},
    rc::Rc,
    sync::Arc,
};

mod feedback;
mod search;
#[cfg(test)]
use crate::cancellation::Cancellation;
#[cfg(test)]
use search::SearchInput;

/// Remember a selection when returning to a photo, but never a draft or a search.
#[derive(Clone, Default)]
pub(super) struct Selection {
    selected: Rc<RefCell<HashMap<SourceId, RepairId>>>,
    #[cfg(test)]
    search_worker: Rc<RefCell<Option<search_testing::Search>>>,
}

impl Selection {
    fn get(&self, document: &Document, source: SourceId) -> Option<RepairId> {
        let id = *self.selected.borrow().get(&source)?;
        document
            .repairs(source)?
            .repairs()
            .iter()
            .any(|repair| repair.id == id)
            .then_some(id)
    }

    fn set(&self, source: SourceId, id: RepairId) {
        self.selected.borrow_mut().insert(source, id);
    }

    fn clear(&self, source: SourceId) {
        self.selected.borrow_mut().remove(&source);
    }
}

pub(super) struct ManualRepair<T: ?Sized> {
    viewer: viewer::PhotoHandle,
    writer: Writer,
    tools: tool::Tools<T>,
    installation: tool::Installation<T>,
    brush: Option<Rc<Cell<u32>>>,
    #[cfg(test)]
    fixture: std::rc::Weak<Interaction>,
}

impl<T: ?Sized + tool::Surface> ManualRepair<T> {
    pub(super) fn new(viewer: viewer::PhotoHandle, writer: Writer, tools: tool::Tools<T>) -> Self {
        Self {
            viewer,
            writer,
            tools,
            installation: Default::default(),
            brush: None,
            #[cfg(test)]
            fixture: Default::default(),
        }
    }

    pub(super) fn active(&self) -> bool {
        self.installation.is_active()
    }

    pub(super) fn available(&self) -> bool {
        self.repair_area().is_some()
    }

    fn repair_area(&self) -> Option<SourceRegion> {
        let document = self.writer.reader().accepted().ok()?;
        if !document.project.input.ready() {
            return None;
        }
        self.viewer.area()
    }

    pub(super) fn install(
        &mut self,
        selection: Selection,
        source: source::Capture,
        gpu: Option<GpuHandles>,
        input: WorkspaceInput,
    ) -> Option<()> {
        if input.is_blocked() {
            return None;
        }
        let photo = Photo {
            id: self.viewer.id()?,
            target: self.viewer.edit_target(),
            writer: self.writer.clone(),
            selection,
        };
        let area = self.repair_area()?;
        let brush = self
            .brush
            .get_or_insert_with(|| Rc::new(Cell::new(initial_brush_size(area))));
        let interaction = Rc::new(Interaction {
            viewer: self.viewer.clone(),
            photo,
            area,
            brush: brush.clone(),
            input,
            source,
            gpu,
            edit: Rc::new(RefCell::new(Edit {
                show_masks: true,
                ..Default::default()
            })),
            searches: RefCell::default(),
            feedback: Rc::default(),
        });
        #[cfg(test)]
        let fixture = Rc::downgrade(&interaction);
        let tool = RepairTool {
            interaction,
            feedback_task: None,
        };
        self.installation = T::install_tool(&self.tools, Rc::new(RefCell::new(tool)))?;
        #[cfg(test)]
        {
            self.fixture = fixture;
        }
        Some(())
    }
}

/// Leave the brush free for the next stroke while donor searches run.
/// Each accepted result opens its own short edit on the original photograph.
#[derive(Clone)]
struct Photo {
    id: SourceId,
    target: editing::session::PhotoTarget,
    writer: Writer,
    selection: Selection,
}

impl Photo {
    fn edit(&self, label: &'static str) -> Result<editing::ProjectEdit, Error> {
        self.writer.edit_photo(label, self.target.clone())
    }

    fn selected(&self) -> Option<RepairId> {
        let document = self.writer.reader().accepted().ok()?;
        self.selection.get(&document, self.id)
    }

    fn repair(&self, id: RepairId) -> Option<Repair> {
        self.writer
            .reader()
            .accepted()
            .ok()?
            .repairs(self.id)?
            .repairs()
            .iter()
            .find(|r| r.id == id)
            .cloned()
    }

    fn current(&self, previous: &Repair) -> bool {
        self.repair(previous.id).as_ref() == Some(previous)
    }

    fn reset(&self) -> Result<(), Error> {
        let mut transaction = self.edit("Reset all repairs")?;
        transaction.try_update(|project| {
            project
                .source_mut(self.id)
                .map(|source| source.repairs.clear())
        })?;
        self.writer.commit(transaction)?;
        self.selection.clear(self.id);
        Ok(())
    }
}

struct Interaction {
    photo: Photo,
    area: SourceRegion,
    brush: Rc<Cell<u32>>,
    viewer: viewer::PhotoHandle,
    input: WorkspaceInput,
    source: source::Capture,
    gpu: Option<GpuHandles>,
    edit: Rc<RefCell<Edit>>,
    searches: RefCell<SearchState>,
    feedback: Rc<RefCell<feedback::State>>,
}

struct RepairTool {
    interaction: Rc<Interaction>,
    feedback_task: Option<crate::application::Task<()>>,
}

#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
pub(super) mod render_testing;
#[cfg(test)]
mod search_testing;
#[cfg(test)]
mod standalone;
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
            return Err(Error::InvalidParameter("repair mask is too large"));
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
        return Err(Error::InvalidParameter("repair mask is too large"));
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

impl Edit {
    fn has_draft(&self) -> bool {
        self.mask_draft.is_some() || self.donor_draft.is_some()
    }

    fn apply_repairs(&self, repairs: &mut Vec<Repair>) {
        if self.has_draft() {
            repairs.retain_mut(|repair| self.apply_to(repair));
        }
    }

    /// Erasing the last pixel removes the repair from the preview.
    fn apply_to(&self, repair: &mut Repair) -> bool {
        if let Some(draft) = &self.mask_draft
            && !draft.rejected
            && draft.previous.as_ref() == Some(repair)
        {
            let Ok(mask) = draft.mask() else { return false };
            repair.mask = mask;
        }
        if let Some(donor) = &self.donor_draft
            && *repair == donor.previous
        {
            repair.offset = donor.offset;
        }
        true
    }
}

impl Interaction {
    fn photograph(&self) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let mut recipe = self.viewer.photograph()?;
        self.edit.borrow().apply_repairs(&mut recipe.repairs);
        Ok(recipe)
    }

    fn reset(&self) -> Result<(), Error> {
        self.photo.reset()?;
        self.searches.borrow_mut().tasks.clear();
        self.cancel_mask();
        Ok(())
    }
}

impl tool::Tool for RepairTool {
    fn roll_preview(&self) -> tool::RollPreview {
        let mut preview = tool::RollPreview::default();
        if self.interaction.edit.borrow().has_draft()
            && let Ok(recipe) = self.interaction.photograph()
        {
            preview.images.photograph = Some((self.interaction.photo.id, Arc::new(recipe)));
        }
        preview
    }

    fn presentation(&self) -> tool::Presentation {
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Repair,
                title: "Repair",
            },
            actions: tool::Actions::Done,
            warning: self
                .interaction
                .mask_draft()
                .is_some_and(|draft| draft.rejected)
                .then(|| "Stroke too large. Release and try a smaller stroke.".into()),
            guidance: None,
            help: "Paint over a blemish. Release to find a donor automatically. Click a repair to select it.\n\
                   Shift-drag adds to the selected mask; Option/Alt-drag subtracts. Delete removes the repair.\n\
                   Drag the donor outline to sample a different area. Hold H to hide outlines.",
            navigation_help: Some("Scroll changes brush size · Cmd/Ctrl-scroll or pinch zooms"),
            fit_label: "Fit",
            inspection: Default::default(),
        }
    }

    fn drawer(&mut self, body: &mut ui::DrawerBody<'_>, cx: &Context<'_>) {
        self.interaction.searches.borrow_mut().prune();
        let photo = &self.interaction.photo;
        let Ok(document) = photo.writer.reader().accepted() else {
            return;
        };
        let repair_count = document
            .repairs(photo.id)
            .map_or(0, |set| set.repairs().len());
        let searching = !self.interaction.searches.borrow().is_empty();
        if searching {
            body.progress("Finding a donor…");
        }
        let reset_enabled = cx.input_available()
            && self.interaction.donor().is_none()
            && (repair_count > 0 || searching);
        let (_, reset) = body.with_tool(
            ui::SectionTool {
                icon: ui::Icon::Reset,
                enabled: reset_enabled,
                name: "Reset all repairs",
                help: "Remove all repairs from this photo.",
            },
            |row| {
                if !searching && repair_count == 0 {
                    row.guidance("Paint over a blemish.");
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
            let size = &self.interaction.brush;
            let mut pixels = f64::from(size.get());
            ui::ParameterRow::new(
                "repair-brush-size",
                "Brush size",
                f64::from(MIN_BRUSH_SIZE)..=f64::from(MAX_BRUSH_SIZE),
            )
            .step(1.)
            .decimals(0)
            .unit("px")
            .help("Diameter in pixels of the original photo.")
            .show(ui, &mut pixels);
            size.set(pixels.round() as u32);
            ui.checkbox(
                &mut self.interaction.edit.borrow_mut().show_masks,
                "Show repair outlines",
            );
        });
        if reset.clicked() {
            match self.interaction.reset() {
                Ok(()) => cx.status("All repairs removed"),
                Err(error) => cx.status(error.to_string()),
            }
        }
    }

    fn canvas(
        &mut self,
        canvas: &mut crate::canvas::Canvas<'_>,
        cx: &Context<'_>,
    ) -> Option<canvas::Paint> {
        self.update_feedback(cx);
        let interaction = &self.interaction;
        let viewer = &interaction.viewer;
        let mut viewport = viewer.viewport()?;
        let layout = canvas.layout(&mut viewport, viewer.drawable_composition()?);
        if canvas.ui.is_enabled() {
            interaction.adjust_brush_from_scroll(canvas.ui, layout);
        }
        let (layout, panning) = canvas.navigate_explicit(&mut viewport, layout);
        viewer.set_viewport(viewport);
        let canvas_pointer =
            canvas.response.hovered() || canvas.response.is_pointer_button_down_on();
        canvas.ui.add_enabled_ui(!panning, |ui| {
            interaction.interact(ui, canvas.response, layout, cx);
        });
        let displayed = if viewer.showing_source() {
            viewer.paint(canvas, layout.view(), &cx.executor())
        } else {
            let photograph = interaction.photograph();
            viewer.paint_photograph(canvas, layout.view(), photograph, &cx.executor())
        };
        interaction.paint_overlays(canvas.ui, layout, canvas_pointer);
        if canvas_pointer
            && canvas.ui.is_enabled()
            && displayed.is_some()
            && !panning
            && !viewer.showing_source()
        {
            let (point, modifying, space) = canvas.ui.input(|input| {
                (
                    input.pointer.hover_pos(),
                    input.modifiers.alt || input.modifiers.shift,
                    input.key_down(egui::Key::Space),
                )
            });

            if !space && point.is_some_and(|point| layout.image.contains(point)) {
                canvas
                    .ui
                    .ctx()
                    .set_cursor_icon(interaction.canvas_cursor(layout, point, modifying));
            }
        }
        Some(canvas::Paint { layout, displayed })
    }

    fn action(&mut self, action: tool::Action, cx: &Context<'_>) -> tool::Outcome {
        if !matches!(action, tool::Action::Dismiss) || !cx.input_available() {
            return tool::Outcome::Stay;
        }
        if !self.interaction.searches.borrow().is_empty() {
            cx.status("Unfinished repair strokes discarded");
        }
        tool::Outcome::Finish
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

    fn interact(
        &self,
        ui: &egui::Ui,
        response: &egui::Response,
        geometry: crate::viewport::CanvasLayout,
        cx: &Context<'_>,
    ) {
        if self.viewer.showing_source() {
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
        let allowed = !self.input.is_blocked()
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
                && !self.donor_dragging()
                && let Some(point) = start.filter(|p| geometry.image.contains(*p))
            {
                response.request_focus();
                if modifies.alt || modifies.shift {
                    if let Some(id) = self.photo.selected() {
                        self.begin_mask(Some(id), &cx.status_handle());
                    }
                } else if let Some(id) = self.repair_at(geometry, point) {
                    self.select_repair(id);
                } else if self.donor_at(geometry, point) {
                    if started {
                        self.begin_donor_drag(geometry, point);
                    }
                } else {
                    self.begin_mask(None, &cx.status_handle());
                }
                if self.mask_draft().is_some() {
                    self.begin_stroke();
                    self.paint_stroke(geometry, point, modifies.alt, &cx.status_handle());
                }
            }
            if response.dragged_by(egui::PointerButton::Primary)
                && let Some(point) = response.interact_pointer_pos()
            {
                if self.donor_dragging() {
                    self.drag_donor(geometry, point);
                } else if self.mask_draft().is_some() {
                    self.paint_stroke(geometry, point, modifies.alt, &cx.status_handle());
                }
            }
            if clicked {
                self.commit_mask(cx);
            }
        }
        if response.drag_stopped_by(egui::PointerButton::Primary) {
            self.end_stroke();
            self.end_donor_drag(&cx.status_handle());
            self.commit_mask(cx);
        }
        if allowed && ui::focused_delete(response, &self.input) {
            self.delete_selected_repair(&cx.status_handle());
        }
    }

    fn begin_mask(&self, target: Option<RepairId>, status: &status::Handle) {
        let previous = if let Some(id) = target {
            if self.searches.borrow().has_target(id) {
                status.set("Wait for this repair's donor search before editing its mask");
                return;
            }
            let Some(repair) = self.photo.repair(id) else {
                return;
            };
            Some(repair)
        } else {
            None
        };
        self.edit.borrow_mut().show_masks = true;
        self.set_donor(None);
        self.set_mask(Some(MaskDraft::new(previous)));
    }

    fn cancel_mask(&self) {
        self.set_mask(None);
        self.set_donor(None);
    }

    fn commit_mask(&self, cx: &Context<'_>) {
        let Some(draft) = self.edit.borrow_mut().mask_draft.take() else {
            return;
        };
        if draft
            .previous
            .as_ref()
            .is_some_and(|previous| !self.photo.current(previous))
        {
            cx.status("Stroke discarded: the repair changed while you were drawing");
            return;
        }
        if draft.rejected {
            cx.status("Stroke too large; no changes applied. Try a smaller stroke.");
            return;
        }
        if draft.pixels.is_empty() {
            if let Some(previous) = draft.previous {
                self.delete_repair(previous.id, &cx.status_handle());
            }
            return;
        }
        let mask = match draft.mask() {
            Ok(mask) => mask,
            Err(error) => {
                cx.status(format!("Repair mask rejected: {error}"));
                return;
            }
        };
        if draft
            .previous
            .as_ref()
            .is_some_and(|previous| previous.mask == mask)
        {
            return;
        }
        cx.status("Finding a donor…");
        self.find_donor(draft.previous, mask, cx);
    }

    fn adjust_brush_from_scroll(&self, ui: &egui::Ui, geometry: crate::viewport::CanvasLayout) {
        if self.viewer.showing_source() {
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
        let size = self.brush.get();
        self.brush.set(if delta > 0. {
            size.saturating_add(step).min(MAX_BRUSH_SIZE)
        } else {
            size.saturating_sub(step).max(MIN_BRUSH_SIZE)
        });
    }

    fn source_position(
        &self,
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
        let active = self.area;
        (source[0] >= f64::from(active.x)
            && source[1] >= f64::from(active.y)
            && source[0] < f64::from(active.x + active.width)
            && source[1] < f64::from(active.y + active.height))
        .then_some(source)
    }

    fn begin_stroke(&self) {
        if let Some(mut draft) = self.mask_draft_mut() {
            draft.clear_stroke();
        }
    }

    fn paint_stroke(
        &self,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
        temporary_erase: bool,
        status: &status::Handle,
    ) {
        let Some(position) = self.source_position(geometry, point) else {
            self.end_stroke();
            return;
        };
        let Some(mut draft) = self.mask_draft_mut() else {
            return;
        };
        if draft.rejected {
            return;
        }
        let active = self.area;
        let erase = temporary_erase;
        let brush_size = self.brush.get();
        if brush_stroke(&mut draft, position, brush_size, erase, active).is_err() {
            draft.rejected = true;
            status.set("Stroke too large; release to discard it");
        }
    }

    fn end_stroke(&self) {
        if let Some(mut draft) = self.mask_draft_mut() {
            draft.clear_stroke();
        }
    }

    fn canvas_cursor(
        &self,
        geometry: crate::viewport::CanvasLayout,
        point: Option<egui::Pos2>,
        modifying: bool,
    ) -> egui::CursorIcon {
        if self.donor_dragging() {
            egui::CursorIcon::Grabbing
        } else if modifying || self.mask_draft().is_some() {
            egui::CursorIcon::Crosshair
        } else if point.is_some_and(|p| self.repair_at(geometry, p).is_some()) {
            egui::CursorIcon::PointingHand
        } else if point.is_some_and(|p| self.donor_at(geometry, p)) {
            egui::CursorIcon::Grab
        } else {
            egui::CursorIcon::Crosshair
        }
    }

    fn repair_at(
        &self,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> Option<RepairId> {
        if self.input.is_blocked()
            || self.viewer.showing_source()
            || !self.edit.borrow().show_masks
            || self.donor().is_some()
        {
            return None;
        }
        let source_point = self.source_position(geometry, point)?;
        let pixel = [
            source_point[0].floor() as u32,
            source_point[1].floor() as u32,
        ];
        let source = self.photo.id;
        let document = self.photo.writer.reader().accepted().ok()?;
        let set = document.repairs(source)?;
        let selected = self.photo.selection.get(&document, source);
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

    fn select_repair(&self, id: RepairId) {
        self.searches.borrow().manual_selection();
        self.photo.selection.set(self.photo.id, id);
    }

    fn delete_selected_repair(&self, status: &status::Handle) {
        if let Some(id) = self.photo.selected() {
            self.delete_repair(id, status);
        }
    }

    fn delete_repair(&self, id: RepairId, status: &status::Handle) {
        self.cancel_mask();
        let result = (|| {
            let mut transaction = self.photo.edit("Delete repair")?;
            transaction
                .try_update(|project| project.source_mut(self.photo.id)?.repairs.remove(id))?;
            self.photo.writer.commit(transaction)
        })();
        match result {
            Ok(()) => {
                self.photo.selection.clear(self.photo.id);
                self.searches.borrow_mut().cancel_target(id);
                status.set("Repair deleted");
            }
            Err(error) => status.set(error.to_string()),
        }
    }

    fn donor_region(&self) -> Option<DonorRegion> {
        let edit = self.edit.borrow();
        let id = if let Some(donor) = &edit.donor_draft {
            donor.previous.id
        } else if let Some(mask) = &edit.mask_draft {
            mask.target()?
        } else {
            self.photo.selected()?
        };
        if self.searches.borrow().has_target(id) {
            return None;
        }
        let mut effective = self.photo.repair(id)?;
        if !edit.apply_to(&mut effective) {
            return None;
        }
        let target = donor_target(&effective.mask, self.area).ok()?;
        let donor = SourceRegion {
            x: u32::try_from(i64::from(target.x) + i64::from(effective.offset[0])).ok()?,
            y: u32::try_from(i64::from(target.y) + i64::from(effective.offset[1])).ok()?,
            width: target.width,
            height: target.height,
        };
        Some(DonorRegion {
            mask: effective.mask,
            target,
            donor,
        })
    }

    fn donor_at(&self, geometry: crate::viewport::CanvasLayout, point: egui::Pos2) -> bool {
        self.donor_hit(geometry, point).is_some()
    }

    fn donor_hit(
        &self,
        geometry: crate::viewport::CanvasLayout,
        point: egui::Pos2,
    ) -> Option<DonorRegion> {
        if !self.edit.borrow().show_masks {
            return None;
        }
        let position = self.source_position(geometry, point)?;
        self.donor_region().filter(|region| {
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

    fn begin_donor_drag(&self, geometry: crate::viewport::CanvasLayout, point: egui::Pos2) {
        let Some(region) = self.donor_hit(geometry, point) else {
            return;
        };
        let Some(source_point) = self.source_position(geometry, point) else {
            return;
        };
        if self.donor().is_none() {
            let Some(previous) = self.photo.selected().and_then(|id| self.photo.repair(id)) else {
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

    fn drag_donor(&self, geometry: crate::viewport::CanvasLayout, point: egui::Pos2) {
        let Some(position) = self.source_position(geometry, point) else {
            return;
        };
        let active = self.area;
        let Some(draft) = self.donor() else {
            return;
        };
        if !self.photo.current(&draft.previous) {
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

    fn donor_dragging(&self) -> bool {
        self.donor().is_some_and(|draft| draft.drag.is_some())
    }

    fn end_donor_drag(&self, status: &status::Handle) {
        let Some(draft) = self.take_donor() else {
            return;
        };
        if draft.drag.is_none() {
            return;
        }
        if !self.photo.current(&draft.previous) {
            status.set("Donor move discarded: the repair changed while you were dragging");
            return;
        }
        if draft.offset == draft.previous.offset {
            return;
        }
        let result = (|| {
            validate_offset(draft.offset, &draft.previous.mask, self.area)?;
            let mut transaction = self.photo.edit("Move repair donor")?;
            transaction.try_update(|project| {
                project
                    .source_mut(self.photo.id)?
                    .repairs
                    .set_offset(draft.previous.id, draft.offset)
            })?;
            self.photo.writer.commit(transaction)
        })();
        match result {
            Ok(()) => status.set("Donor moved"),
            Err(error) => status.set(format!("Could not move donor: {error}")),
        }
    }

    fn paint_overlays(
        &self,
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
        canvas_pointer: bool,
    ) {
        let source = self.photo.id;
        if self.viewer.showing_source() {
            return;
        }
        let painter = ui.painter().with_clip_rect(geometry.canvas);
        let overlays_hidden = ui.input(|input| input.key_down(egui::Key::H));
        let show_masks = self.edit.borrow().show_masks;
        if show_masks && !overlays_hidden {
            self.paint_repair_outlines(source, ui, geometry, &painter);
        }
        if !overlays_hidden {
            self.paint_mask_outline(ui, geometry, &painter);
        }
        if canvas_pointer {
            self.paint_brush_cursor(ui, geometry, &painter);
        }
        if show_masks && !overlays_hidden {
            self.paint_donor_guides(ui, geometry, &painter);
        }
    }

    fn paint_repair_outlines(
        &self,
        source: SourceId,
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
        painter: &egui::Painter,
    ) {
        let Ok(document) = self.photo.writer.reader().accepted() else {
            return;
        };
        let set = document.repairs(source);
        let selected = self.photo.selection.get(&document, source);
        let capture = self.photograph().ok();
        let mask_target = self.mask_draft().and_then(|draft| draft.target());
        let searches = self.searches.borrow();
        for repair in set.into_iter().flat_map(RepairSet::repairs) {
            if mask_target == Some(repair.id) || searches.has_target(repair.id) {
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
        for mask in searches.masks() {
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
        if !self.viewer.showing_source()
            && !self.donor_dragging()
            && !hide_cursor
            && let Some(point) = point
            && self.canvas_cursor(geometry, Some(point), add || erase)
                == egui::CursorIcon::Crosshair
            && let Some(source_point) = self.source_position(geometry, point)
        {
            let center = screen_source_point(geometry, source_point);
            let radius = (self.brush.get() as f32 * 0.5 * geometry.scale).max(2.);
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
        ui: &egui::Ui,
        geometry: crate::viewport::CanvasLayout,
        painter: &egui::Painter,
    ) {
        let Some(region) = self.donor_region() else {
            return;
        };
        let selected = self.photo.selected();
        let failed = self.photograph().ok().is_some_and(|capture| {
            capture
                .repairs
                .iter()
                .find(|repair| Some(repair.id) == selected)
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

/// Released mask remains visible while its task runs.
#[derive(Clone)]
pub(super) struct PendingStroke {
    photo: Photo,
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

    fn masks(&self) -> impl Iterator<Item = &RepairMask> {
        self.pending().map(|pending| &pending.stroke.mask)
    }

    fn has_target(&self, repair: RepairId) -> bool {
        self.pending()
            .any(|pending| pending.stroke.target() == Some(repair))
    }

    fn cancel_target(&mut self, repair: RepairId) {
        self.tasks
            .retain(|pending| pending.stroke.target() != Some(repair));
    }

    fn manual_selection(&self) {
        for pending in self.pending() {
            pending.stroke.select.set(false);
        }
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
        let first_source = editor.document.view().id().unwrap();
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
            .repairs_mut(first_source)
            .insert(mask(), RepairOrigin::Manual, [4, 0])
            .unwrap();
        let second = editor
            .repairs_mut(second_source)
            .insert(mask(), RepairOrigin::Detected, [4, -2])
            .unwrap();
        assert_eq!(first, RepairId(1));
        assert_eq!(second, RepairId(1));
        editor.repairs_mut(first_source).remove(first).unwrap();
        let document = editor.document.accepted();
        assert!(document.repairs(first_source).is_none());
        let surviving = document.repairs(second_source).unwrap().repairs();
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
