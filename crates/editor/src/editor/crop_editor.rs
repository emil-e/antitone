use super::{
    Editor, auto_crop,
    canvas::{self, outline},
    context::Context,
    editing, status, tool, ui, viewer,
};
use crate::{
    Error,
    application::Task,
    canvas::Canvas,
    crop::Crop,
    geometry::{Composition, FramePoint},
    project::SourceId,
    viewport::{CanvasLayout, Viewport},
};
use std::{cell::RefCell, rc::Rc};
use ui::icons::Icon;

#[cfg(test)]
pub(super) mod tests;

pub(super) struct ManualCrop<T: ?Sized> {
    pub installation: tool::Installation<T>,
    #[cfg(test)]
    fixture: std::rc::Weak<RefCell<CropTool>>,
}

impl<T: ?Sized> Default for ManualCrop<T> {
    fn default() -> Self {
        Self {
            installation: Default::default(),
            #[cfg(test)]
            fixture: Default::default(),
        }
    }
}

pub(super) struct CropTool {
    viewer: viewer::Handle,
    writer: editing::session::Writer,
    auto_crop: auto_crop::Suggestions,
    visit: std::sync::Weak<()>,
    edit: Rc<RefCell<CropEdit>>,
    viewport: Viewport,
    auto_crop_task: Option<Task<()>>,
}

impl CropTool {
    pub(super) fn new(
        base: Composition,
        viewer: viewer::Handle,
        writer: editing::session::Writer,
        auto_crop: auto_crop::Suggestions,
    ) -> Self {
        Self {
            visit: viewer.lifetime().unwrap_or_default(),
            viewer,
            writer,
            auto_crop,
            edit: Rc::new(RefCell::new(CropEdit {
                draft: base.crop(),
                base,
                ratio: None,
                drag: None,
                layout: None,
                guides: true,
                auto_problem: None,
                refit: false,
            })),
            viewport: Viewport::default(),
            auto_crop_task: None,
        }
    }

    pub(super) fn install<T: ?Sized + tool::Surface>(
        self,
        tools: &tool::Tools<T>,
    ) -> Option<ManualCrop<T>> {
        let tool = Rc::new(RefCell::new(self));
        #[cfg(test)]
        let fixture = Rc::downgrade(&tool);
        Some(ManualCrop {
            installation: T::install_tool(tools, tool)?,
            #[cfg(test)]
            fixture,
        })
    }

    fn request_auto_crop(&mut self, photo: SourceId, cx: &Context<'_>) {
        if self.visit.strong_count() == 0 {
            return;
        }
        let Some(proposal) = self.auto_crop.propose_photo_crop(photo, cx) else {
            return;
        };
        let edit = self.edit.clone();
        if let Some(task) = cx.spawn(async move |cx| {
            let Some(result) = proposal.await else {
                return;
            };
            let message = {
                let mut edit = edit.borrow_mut();
                match result {
                    Ok(crop) => {
                        edit.install_proposal(crop);
                        edit.auto_problem = None;
                        "Auto-crop proposed".into()
                    }
                    Err(reason) => {
                        let problem = format!("Automatic crop unavailable: {reason}");
                        let status = format!("Crop unchanged: {problem}");
                        edit.auto_problem = Some(problem);
                        status
                    }
                }
            };
            cx.status(message);
        }) {
            self.auto_crop_task = Some(task);
        }
    }
}

#[cfg_attr(test, derive(Clone))]
pub(super) struct CropEdit {
    pub draft: Crop,
    base: Composition,
    ratio: Option<f64>,
    drag: Option<CropDrag>,
    pub(super) layout: Option<CanvasLayout>,
    pub(super) guides: bool,
    pub(super) auto_problem: Option<String>,
    refit: bool,
}

#[derive(Clone, Copy)]
enum CropDrag {
    Move {
        start: egui::Pos2,
        crop: Crop,
        layout: CanvasLayout,
    },
    Resize {
        start: egui::Pos2,
        handle: [i8; 2],
        layout: CanvasLayout,
    },
    Straighten {
        start_angle: f64,
        crop: Crop,
        layout: CanvasLayout,
    },
}

fn handle_at(image: egui::Rect, point: egui::Pos2) -> Option<[i8; 2]> {
    outline::hit_handle(outline::corners(image), point)
}

fn aspect_label(ratio: Option<f64>) -> String {
    let Some(ratio) = ratio else {
        return "Free".into();
    };
    let landscape = if ratio < 1. { 1. / ratio } else { ratio };
    for (value, [w, h]) in [
        (1., [1, 1]),
        (1.5, [3, 2]),
        (4. / 3., [4, 3]),
        (1.25, [5, 4]),
        (16. / 9., [16, 9]),
    ] {
        if (landscape - value).abs() < 1e-9 {
            return if ratio < 1. {
                format!("{h}:{w}")
            } else {
                format!("{w}:{h}")
            };
        }
    }
    format!("{ratio:.3}:1")
}

fn crop_canvas(rect: egui::Rect) -> egui::Rect {
    let margin = 20_f32.min((rect.width().min(rect.height()) - 1.).max(0.) * 0.5);
    rect.shrink(margin)
}

fn resized_layout(original: CanvasLayout, next: Composition) -> CanvasLayout {
    let size = next.size().map(|v| v as f32);
    CanvasLayout {
        image: egui::Rect::from_center_size(
            original.image.center(),
            egui::vec2(size[0], size[1]) * original.scale,
        ),
        composition: next,
        area: next.region(),
        ..original
    }
}

fn reframe_crop(
    viewport: &mut Viewport,
    previous: CanvasLayout,
    next: Composition,
    pixels_per_point: f32,
    keep_frame_center: bool,
) {
    let mut layout = previous;
    if keep_frame_center {
        let size = next.size().map(|v| v as f32);
        layout.image = egui::Rect::from_center_size(
            previous.image.center(),
            egui::vec2(size[0], size[1]) * previous.scale,
        );
        layout.composition = next;
        layout.area = next.region();
    }
    viewport.reframe(layout, next, pixels_per_point);
}

impl Editor {
    pub(super) fn cropping(&self) -> bool {
        self.document.visit.crop.installation.is_active()
    }

    pub(super) fn begin_crop(&mut self) {
        let Some(base) = self.document.viewer.composition() else {
            return;
        };
        self.open_crop(base);
    }

    fn open_crop(&mut self, base: Composition) {
        if !self.tool_start_available() {
            return;
        }
        let crop = CropTool::new(
            base,
            self.document.viewer.handle(),
            self.document.editing.writer(),
            self.document.auto_crop.suggestions(self.regions()),
        );
        let visit = &mut self.document.visit;
        if let Some(active) = crop.install(&visit.tools.handle()) {
            visit.crop = active;
            self.enter_tool_view();
            self.status.set("Crop draft; changes are not applied");
        }
    }

    #[cfg(test)]
    pub(super) fn accept_crop(&mut self, draft: Crop) -> Result<(), Error> {
        accept_crop(
            &self.document.editing.writer(),
            &self.document.viewer.handle(),
            self.document.viewer.lifetime(),
            draft,
        )
    }
}

fn accept_crop(
    writer: &editing::session::Writer,
    viewer: &viewer::Handle,
    visit: std::sync::Weak<()>,
    draft: Crop,
) -> Result<(), Error> {
    let document = writer.reader().accepted()?;
    let area = viewer
        .selected()
        .and_then(|photo| photo.area(&document))
        .ok_or(Error::InvalidParameter("Crop source is unavailable"))?;
    editing::edit_photo_geometry(writer, viewer, visit, "Crop", |_, crop| {
        *crop = (draft != Crop::from_region(area)).then_some(draft);
        Ok(())
    })?;
    viewer.fit();
    Ok(())
}

impl CropEdit {
    pub(super) fn install_proposal(&mut self, crop: Crop) {
        self.draft = crop;
        self.ratio = None;
        self.layout = None;
        self.refit = true;
    }
}

impl CropTool {
    fn controls(&mut self, ui: &mut egui::Ui, reset: bool, status: &status::Handle) {
        let mut edit = self.edit.borrow_mut();
        let viewport = &mut self.viewport;
        let area = edit.base.area();
        let composition = edit.base.cropped(edit.draft).unwrap();
        let previous = edit.draft;

        aspect_control(ui, &mut edit, composition);
        angle_control(ui, &mut edit, composition, status);
        ui.checkbox(&mut edit.guides, "Show thirds guides")
            .on_hover_text("Composition aid only; never affects measurements or exports.");

        if reset {
            edit.draft = Crop::from_region(area);
            edit.ratio = None;
            edit.drag = None;
            viewport.fit();
        } else if edit.draft != previous {
            edit.drag = None;
            if let Some(layout) = edit.layout {
                let next = edit.base.cropped(edit.draft).unwrap();
                reframe_crop(
                    viewport,
                    layout,
                    next,
                    ui.ctx().pixels_per_point(),
                    edit.draft.angle != previous.angle,
                );
            }
        }
        if edit.draft != previous {
            ui.ctx().request_repaint();
        }
    }

    fn interact(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        mut layout: CanvasLayout,
        status: &status::Handle,
    ) -> CanvasLayout {
        let mut edit = self.edit.borrow_mut();
        // Disabled widgets may not receive drag_stopped; physical release still
        // ends the owned gesture before gating new canvas interaction.
        if response.drag_stopped_by(egui::PointerButton::Primary)
            || !ui.input(|input| input.pointer.primary_down())
        {
            edit.drag = None;
        }
        if !ui.is_enabled() {
            // Navigation can move the entire photograph offscreen. Keep the
            // current camera even when there is no image to interact with.
            edit.layout = Some(layout);
            return layout;
        }
        let hover = response.hover_pos();
        let handle = match edit.drag {
            Some(CropDrag::Resize { handle, .. }) => Some(handle),
            Some(CropDrag::Move { .. } | CropDrag::Straighten { .. }) => None,
            None => {
                let point = if response.drag_started_by(egui::PointerButton::Primary) {
                    ui.input(|input| input.pointer.press_origin())
                } else {
                    hover
                };
                point.and_then(|point| handle_at(layout.image, point))
            }
        };
        if response.drag_started_by(egui::PointerButton::Primary)
            && let Some(start) = ui.input(|input| input.pointer.press_origin())
        {
            edit.drag = Some(CropDrag::begin(start, edit.draft, layout));
        }
        if response.dragged_by(egui::PointerButton::Primary)
            && let (Some(drag), Some(point)) = (edit.drag, response.interact_pointer_pos())
        {
            let modifiers = ui.input(|input| input.modifiers);
            if let Err(error) = drag.apply(point, modifiers, &mut edit, &mut layout) {
                status.set(format!("Straighten rejected: {error}"));
            }
            layout.composition = edit.base.cropped(edit.draft).unwrap();
            layout.area = layout.composition.region();
            ui.ctx().request_repaint();
        }
        if response.hovered() || response.dragged() {
            // On release, describe the next gesture at the updated frame.
            let handle = if response.drag_stopped_by(egui::PointerButton::Primary) {
                hover.and_then(|point| handle_at(layout.image, point))
            } else {
                handle
            };
            ui.ctx()
                .set_cursor_icon(interaction_cursor(edit.drag, handle, response, layout));
        }
        // Persist this camera for the next pass without changing the normal photo viewport.
        self.viewport
            .reframe(layout, layout.composition, ui.ctx().pixels_per_point());
        edit.layout = Some(layout);
        layout
    }

    fn rotation_cursor(&self, ui: &egui::Ui, response: &egui::Response, layout: CanvasLayout) {
        if !ui.is_enabled() || !response.enabled() {
            return;
        }
        let edit = self.edit.borrow();
        let position = match edit.drag {
            Some(CropDrag::Straighten {
                layout: original, ..
            }) if response.dragged_by(egui::PointerButton::Primary) => response
                .interact_pointer_pos()
                .map(|point| (point, original.image.center())),
            None if response.hovered() && !response.dragged() => response
                .hover_pos()
                .filter(|point| {
                    !layout.image.contains(*point) && handle_at(layout.image, *point).is_none()
                })
                .map(|point| (point, layout.image.center())),
            _ => None,
        };
        let Some((point, pivot)) = position.filter(|(point, _)| layout.canvas.contains(*point))
        else {
            return;
        };
        let angle = (point - pivot).angle() + std::f32::consts::FRAC_PI_2;
        let image =
            ui::icons::rotation_cursor(ui.ctx(), response.id.with("rotation-cursor"), angle);
        ui.ctx().set_cursor_image(Some(image));
    }

    fn paint(&self, ui: &egui::Ui, layout: CanvasLayout) {
        outline::paint(
            ui,
            layout.canvas,
            outline::corners(layout.image),
            self.edit.borrow().guides,
            160,
        );
    }
}

fn aspect_control(ui: &mut egui::Ui, edit: &mut CropEdit, composition: Composition) {
    let area = edit.base.area();
    let full = edit.base.cropped(Crop::from_region(area)).unwrap();
    let size = composition.size();
    let previous_ratio = edit.ratio;
    ui::inspector_row(ui, "Aspect", |ui, label| {
        if ui::icons::button_at(
            ui,
            Icon::Swap,
            edit.ratio.is_some(),
            "Swap portrait / landscape",
            "Swap portrait / landscape",
            ui::INSPECTOR_ROW_HEIGHT,
        )
        .clicked()
        {
            edit.ratio = edit.ratio.map(|r| 1. / r);
        }
        ui::choice_field(
            ui,
            "crop-aspect",
            ui::ChoiceLabel::LabelledBy(label),
            &aspect_label(edit.ratio),
            ui.available_width(),
            |ui| {
                for (label, ratio) in [
                    ("Free", None),
                    ("Current", Some(f64::from(size[0]) / f64::from(size[1]))),
                    (
                        "Original",
                        Some(f64::from(full.size()[0]) / f64::from(full.size()[1])),
                    ),
                    ("1:1", Some(1.)),
                    ("3:2", Some(1.5)),
                    ("4:3", Some(4. / 3.)),
                    ("5:4", Some(1.25)),
                    ("16:9", Some(16. / 9.)),
                ] {
                    ui.selectable_value(&mut edit.ratio, ratio, label);
                }
            },
        );
    });
    if edit.ratio != previous_ratio
        && let Some(ratio) = edit.ratio
    {
        let extent = [f64::from(size[0]), f64::from(size[0]) / ratio];
        let min = [
            (f64::from(size[0]) - extent[0]) * 0.5,
            (f64::from(size[1]) - extent[1]) * 0.5,
        ];
        edit.draft = composition.crop_from_frame(
            FramePoint(min),
            FramePoint([min[0] + extent[0], min[1] + extent[1]]),
        );
    }
}

fn angle_control(
    ui: &mut egui::Ui,
    edit: &mut CropEdit,
    composition: Composition,
    status: &status::Handle,
) {
    let area = edit.base.area();
    let mut degrees = -composition.crop().angle.to_degrees() * composition.handedness();
    let previous_degrees = degrees;
    let mut reset_angle = false;
    ui::inspector_row(ui, "Angle", |ui, label_id| {
        reset_angle = ui::icons::button_at(
            ui,
            Icon::Reset,
            degrees != 0.,
            "Reset straighten",
            "Reset straighten",
            ui::INSPECTOR_ROW_HEIGHT,
        )
        .clicked();
        let angle = ui
            .add_sized(
                [ui.available_width(), ui::INSPECTOR_ROW_HEIGHT],
                egui::DragValue::new(&mut degrees)
                    .range(-180.0..=180.0)
                    .speed(0.1)
                    .fixed_decimals(2)
                    .update_while_editing(false)
                    .suffix("°"),
            )
            .labelled_by(label_id);
        if ui::numeric_cancelled(ui, &angle) || !ui.is_enabled() {
            degrees = previous_degrees;
        }
    });
    if degrees != previous_degrees || reset_angle {
        let angle = if reset_angle {
            0.
        } else {
            -degrees.to_radians() * composition.handedness()
        };
        match edit.draft.straightened(area, angle) {
            Ok(crop) => edit.draft = crop,
            Err(error) => status.set(format!("Straighten rejected: {error}")),
        }
    }
}

impl CropDrag {
    fn begin(start: egui::Pos2, crop: Crop, layout: CanvasLayout) -> Self {
        match handle_at(layout.image, start) {
            Some(handle) => Self::Resize {
                start,
                handle,
                layout,
            },
            None if layout.image.contains(start) => Self::Move {
                start,
                crop,
                layout,
            },
            None => {
                let delta = start - layout.image.center();
                Self::Straighten {
                    start_angle: f64::from(delta.y.atan2(delta.x)),
                    crop,
                    layout,
                }
            }
        }
    }

    fn apply(
        self,
        point: egui::Pos2,
        modifiers: egui::Modifiers,
        edit: &mut CropEdit,
        layout: &mut CanvasLayout,
    ) -> Result<(), Error> {
        match self {
            Self::Move {
                start,
                crop,
                layout: original,
            } => {
                edit.draft = move_crop(original, crop, start, point);
            }
            Self::Resize {
                start,
                handle,
                layout: original,
            } => {
                let delta = (point - start) / original.scale;
                edit.draft =
                    resize_crop(original.composition, handle, delta, edit.ratio, modifiers);
                *layout = resized_layout(original, edit.base.cropped(edit.draft).unwrap());
            }
            Self::Straighten {
                start_angle,
                crop,
                layout: original,
            } => {
                edit.draft = straighten_crop(original, crop, start_angle, point)?;
                let size = original.composition.size().map(|v| v as f32);
                let next = edit
                    .base
                    .cropped(edit.draft)
                    .unwrap()
                    .size()
                    .map(|v| v as f32);
                // Coverage may shrink, but the straighten pivot stays at the frame centre.
                layout.image = egui::Rect::from_center_size(
                    original.image.center(),
                    original.image.size() * egui::vec2(next[0] / size[0], next[1] / size[1]),
                );
                layout.scale = original.scale;
            }
        }
        Ok(())
    }
}

fn move_crop(original: CanvasLayout, crop: Crop, start: egui::Pos2, point: egui::Pos2) -> Crop {
    let a = original
        .composition
        .frame_to_source(original.frame_point(start));
    let b = original
        .composition
        .frame_to_source(original.frame_point(point));
    Crop {
        center: [
            crop.center[0] - (b.0[0] - a.0[0]),
            crop.center[1] - (b.0[1] - a.0[1]),
        ],
        ..crop
    }
    .constrained(original.composition.area())
    .expect("moving a valid frame retains its coverage basis")
}

fn straighten_crop(
    original: CanvasLayout,
    crop: Crop,
    start_angle: f64,
    point: egui::Pos2,
) -> Result<Crop, Error> {
    let delta = point - original.image.center();
    let turn = f64::from(delta.y.atan2(delta.x)) - start_angle;
    let turn = turn.sin().atan2(turn.cos());
    let angle = (crop.angle - turn * original.composition.handedness())
        .clamp(-std::f64::consts::PI, std::f64::consts::PI);
    crop.straightened(original.composition.area(), angle)
}

fn resize_crop(
    composition: Composition,
    handle: [i8; 2],
    delta: egui::Vec2,
    ratio: Option<f64>,
    modifiers: egui::Modifiers,
) -> Crop {
    let dimensions = composition.size().map(f64::from);
    let centered = modifiers.alt;
    let ratio = if modifiers.shift {
        Some(dimensions[0] / dimensions[1])
    } else {
        ratio
    };
    let mut min = [0., 0.];
    let mut max = dimensions;
    for axis in 0..2 {
        // Recentring moves both screen edges: twice the pointer delta changes
        // the full extent while the grabbed edge follows the pointer.
        let extent =
            (dimensions[axis] + 2. * f64::from(handle[axis]) * f64::from(delta[axis])).max(1.);
        if centered {
            min[axis] = (dimensions[axis] - extent) * 0.5;
            max[axis] = min[axis] + extent;
        } else if handle[axis] < 0 {
            min[axis] = dimensions[axis] - extent;
        } else if handle[axis] > 0 {
            max[axis] = extent;
        }
    }
    if let Some(ratio) = ratio {
        constrain_aspect(&mut min, &mut max, dimensions, handle, centered, ratio);
    }
    clip_resize_motion(composition, &mut min, &mut max);
    composition.crop_from_frame(FramePoint(min), FramePoint(max))
}

fn constrain_aspect(
    min: &mut [f64; 2],
    max: &mut [f64; 2],
    dimensions: [f64; 2],
    handle: [i8; 2],
    centered: bool,
    ratio: f64,
) {
    let mut extent = [max[0] - min[0], max[1] - min[1]];
    if handle[0] == 0
        || (handle[1] != 0
            && (extent[1] - dimensions[1]).abs() * ratio > (extent[0] - dimensions[0]).abs())
    {
        extent[0] = extent[1] * ratio;
    } else {
        extent[1] = extent[0] / ratio;
    }
    for axis in 0..2 {
        if centered || handle[axis] == 0 {
            min[axis] = (dimensions[axis] - extent[axis]) * 0.5;
            max[axis] = min[axis] + extent[axis];
        } else if handle[axis] < 0 {
            min[axis] = max[axis] - extent[axis];
        } else {
            max[axis] = min[axis] + extent[axis];
        }
    }
}

fn clip_resize_motion(composition: Composition, min: &mut [f64; 2], max: &mut [f64; 2]) {
    // Clip motion at source coverage without translating the resize anchor.
    let dimensions = composition.size().map(f64::from);
    let area = composition.area();
    let lower = [area.x, area.y].map(f64::from);
    let upper = [area.x + area.width, area.y + area.height].map(f64::from);
    let mut fraction = 1_f64;
    for corner in [[0, 0], [1, 0], [1, 1], [0, 1]] {
        let start = std::array::from_fn(|axis| dimensions[axis] * f64::from(corner[axis]));
        let end = std::array::from_fn(|axis| {
            if corner[axis] == 0 {
                min[axis]
            } else {
                max[axis]
            }
        });
        let source = composition.frame_to_source(FramePoint(start)).0;
        let target = composition.frame_to_source(FramePoint(end)).0;
        for axis in 0..2 {
            let delta = target[axis] - source[axis];
            if delta > 0. {
                fraction = fraction.min((upper[axis] - source[axis]) / delta);
            } else if delta < 0. {
                fraction = fraction.min((lower[axis] - source[axis]) / delta);
            }
        }
    }
    let fraction = fraction.clamp(0., 1.);
    for axis in 0..2 {
        min[axis] *= fraction;
        max[axis] = dimensions[axis] + (max[axis] - dimensions[axis]) * fraction;
    }
}

fn interaction_cursor(
    drag: Option<CropDrag>,
    handle: Option<[i8; 2]>,
    response: &egui::Response,
    layout: CanvasLayout,
) -> egui::CursorIcon {
    let hover = response.hover_pos();
    match handle {
        Some(handle) => outline::resize_cursor(outline::corners(layout.image), handle),
        None if matches!(drag, Some(CropDrag::Straighten { .. }))
            && response.dragged_by(egui::PointerButton::Primary) =>
        {
            egui::CursorIcon::Crosshair
        }
        None if response.dragged() => egui::CursorIcon::Grabbing,
        None if hover.is_some_and(|point| layout.image.contains(point)) => egui::CursorIcon::Grab,
        None => egui::CursorIcon::Crosshair,
    }
}

impl tool::Tool for CropTool {
    fn presentation(&self) -> tool::Presentation {
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Crop,
                title: "Crop",
            },
            actions: tool::Actions::Confirm("Apply".into()),
            warning: self.edit.borrow().auto_problem.clone(),
            guidance: None,
            help: "Drag inside to move the image, an edge or corner to resize, or outside to straighten.\nOption/Alt resizes from the centre; Shift keeps the aspect ratio. You can combine them.",
            navigation_help: None,
            fit_label: "Fit crop",
            inspection: Default::default(),
        }
    }

    fn roll_preview(&self) -> tool::RollPreview {
        let mut preview = tool::RollPreview::default();
        if let Some(problem) = &self.edit.borrow().auto_problem
            && self.visit.strong_count() != 0
            && let Some(photo) = self.viewer.selected()
        {
            preview.warnings.push((photo.id, problem.clone()));
        }
        preview
    }

    fn drawer(&mut self, body: &mut ui::DrawerBody<'_>, cx: &Context<'_>) {
        let (propose, reset) = body.with_tool(
            ui::SectionTool {
                icon: ui::Icon::Reset,
                enabled: true,
                name: "Reset draft",
                help: "Reset crop and angle.",
            },
            |row| {
                row.action(ui::InspectorAction::new(
                    "Auto-crop",
                    "Suggest a crop for this photo.",
                ))
                .clicked()
            },
        );
        body.controls(|ui| self.controls(ui, reset.clicked(), &cx.status_handle()));
        if propose && let Some(photo) = self.viewer.selected() {
            self.request_auto_crop(photo.id, cx);
        }
    }

    fn canvas(&mut self, canvas: &mut Canvas<'_>, cx: &Context<'_>) -> Option<canvas::Paint> {
        self.visit.upgrade()?;
        let base = self.viewer.drawable_composition()?;
        let (composition, dragging, refit) = {
            let mut edit = self.edit.borrow_mut();
            edit.base = base;
            let composition = base.cropped(edit.draft).expect("valid Crop draft");
            (
                composition,
                edit.drag.is_some(),
                std::mem::take(&mut edit.refit),
            )
        };
        if refit {
            self.viewport.fit();
        }
        canvas.set_layout(|viewport, rect, composition, ppp| {
            let mut layout = viewport.layout_crop(crop_canvas(rect), composition, ppp);
            layout.canvas = rect;
            layout
        });
        let layout = canvas.layout(&mut self.viewport, composition);
        let (layout, panning) = if dragging {
            (layout, false)
        } else {
            canvas.navigate_explicit(&mut self.viewport, layout)
        };
        let view = layout.uncropped_view();
        let displayed = self.viewer.paint(canvas, view, &cx.executor());
        // The visible contour already has its final geometry while the first
        // image is being prepared. A drag must not lose its press origin.
        let interactive = view.visible().is_positive()
            && !panning
            && (dragging || !canvas.ui.input(|input| input.key_down(egui::Key::Space)));
        canvas.ui.add_enabled_ui(interactive, |ui| {
            let layout = self.interact(ui, canvas.response, layout, &cx.status_handle());
            self.rotation_cursor(ui, canvas.response, layout);
        });
        // Geometry edits stage the next pass; this contour matches the painted image.
        self.paint(canvas.ui, layout);
        Some(canvas::Paint { layout, displayed })
    }

    fn action(&mut self, action: tool::Action, cx: &Context<'_>) -> tool::Outcome {
        let status = cx.status_handle();
        match action {
            tool::Action::Primary => {
                if let Err(error) = accept_crop(
                    &self.writer,
                    &self.viewer,
                    self.visit.clone(),
                    self.edit.borrow().draft,
                ) {
                    status.set(format!("Crop rejected: {error}"));
                    return tool::Outcome::Stay;
                }
                status.set("Crop applied");
            }
            tool::Action::Dismiss => status.set("Crop cancelled; composition unchanged"),
        }
        tool::Outcome::Finish
    }
}
