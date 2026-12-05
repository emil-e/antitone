use super::*;
use crate::{geometry::FramePoint, viewport::CanvasLayout};
use std::{cell::RefCell, rc::Rc};
use ui::icons::Icon;

#[cfg(test)]
pub(super) mod tests;

pub(super) struct CropTool {
    edit: Rc<RefCell<CropEdit>>,
    viewport: Viewport,
    auto_crop_task: Option<async_executor::Task<()>>,
}

impl Editor {
    pub(super) fn cropping(&self) -> bool {
        self.document.hosted_tool.is::<CropTool>()
            || self.document.visit.hosted_tool.is::<CropTool>()
    }
}

impl CropTool {
    fn new(base: Composition) -> Self {
        Self {
            edit: Rc::new(RefCell::new(CropEdit {
                draft: base.crop(),
                base,
                ratio: None,
                drag: None,
                layout: None,
                guides: true,
                auto_problem: None,
                refit: false,
                reveal_controls: true,
            })),
            viewport: Viewport::default(),
            auto_crop_task: None,
        }
    }

    fn request_auto_crop(
        &mut self,
        editor: &mut Editor,
        photo: SourceId,
        cx: &UiContext<'_, Editor>,
    ) {
        let Some(proposal) = auto_crop::propose_photo_crop(editor, photo, cx) else {
            return;
        };
        let edit = self.edit.clone();
        if let Some(task) = cx.spawn(move |cx| async move {
            let Some(result) = proposal.await else {
                return;
            };
            cx.update(|editor| {
                let mut edit = edit.borrow_mut();
                editor.status = match result {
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
                };
            });
        }) {
            self.auto_crop_task = Some(task);
        }
    }
}

pub(super) struct CropEdit {
    pub draft: Crop,
    base: Composition,
    ratio: Option<f64>,
    drag: Option<CropDrag>,
    pub(super) layout: Option<CanvasLayout>,
    pub(super) guides: bool,
    pub(super) auto_problem: Option<String>,
    refit: bool,
    reveal_controls: bool,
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

fn handles(image: egui::Rect) -> [(egui::Pos2, [i8; 2]); 8] {
    [
        (image.min, [-1, -1]),
        (image.right_top(), [1, -1]),
        (image.max, [1, 1]),
        (image.left_bottom(), [-1, 1]),
        (image.left_center(), [-1, 0]),
        (image.right_center(), [1, 0]),
        (image.center_top(), [0, -1]),
        (image.center_bottom(), [0, 1]),
    ]
}

fn handle_at(image: egui::Rect, point: egui::Pos2) -> Option<[i8; 2]> {
    handles(image)
        .into_iter()
        .find(|(position, _)| position.distance(point) <= 9.)
        .map(|(_, handle)| handle)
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
    pub(super) fn begin_crop(&mut self) {
        let Some(area) = self.selected_area() else {
            return;
        };
        let Ok(base) = self.normal_canvas_composition(area) else {
            return;
        };
        if self.activate_tool(tool::Placement::Photo, Box::new(CropTool::new(base))) {
            self.status = "Crop draft; changes are not applied".into();
        }
    }

    pub(super) fn accept_crop(&mut self, draft: Crop) -> Result<(), Error> {
        let area = self
            .selected_area()
            .ok_or(Error::InvalidParameter("Crop source is unavailable"))?;
        self.edit_photo_geometry("Crop", |_, crop| {
            *crop = (draft != Crop::from_region(area)).then_some(draft);
            Ok(())
        })?;
        self.fit_photo_view();
        Ok(())
    }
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
    fn controls(&mut self, ui: &mut egui::Ui, reset: bool, status: &mut String) {
        let mut edit = self.edit.borrow_mut();
        let viewport = &mut self.viewport;
        let area = edit.base.area();
        let composition = edit.base.cropped(edit.draft).unwrap();
        let previous = edit.draft;

        aspect_control(ui, &mut edit, composition);
        ui.add_space(ui::PARAMETER_GAP);
        angle_control(ui, &mut edit, composition, status);
        ui.add_space(ui::PARAMETER_GAP);
        guides_control(ui, &mut edit.guides);
        ui.add_space(ui::PARAMETER_GAP);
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
        status: &mut String,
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
                *status = format!("Straighten rejected: {error}");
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
        let corners = [
            layout.image.min,
            layout.image.right_top(),
            layout.image.max,
            layout.image.left_bottom(),
        ];
        paint_outline(ui, layout.canvas, corners, self.edit.borrow().guides, 160);
    }
}

fn aspect_control(ui: &mut egui::Ui, edit: &mut CropEdit, composition: Composition) {
    let area = edit.base.area();
    let full = edit.base.cropped(Crop::from_region(area)).unwrap();
    let size = composition.size();
    let previous_ratio = edit.ratio;
    ui::inspector_row(ui, "Aspect", |ui, _| {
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
        egui::ComboBox::from_id_salt("crop-aspect")
            .width(96.)
            .selected_text(aspect_label(edit.ratio))
            .show_ui(ui, |ui| {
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
            });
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
    status: &mut String,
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
                [96., ui::INSPECTOR_ROW_HEIGHT - 2.],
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
            Err(error) => *status = format!("Straighten rejected: {error}"),
        }
    }
}

fn guides_control(ui: &mut egui::Ui, guides: &mut bool) {
    ui::inspector_row(ui, "Guides", |ui, _| {
        let size = ui::INSPECTOR_ROW_HEIGHT;
        ui::icons::toggle_at(
            ui,
            Icon::Guides,
            guides,
            "Thirds guides",
            "Show thirds guides. Composition aid only; never affects measurements or exports.",
            size,
        );
    });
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
        Some([x, y]) if x != 0 && y != 0 => {
            if x * y > 0 {
                egui::CursorIcon::ResizeNwSe
            } else {
                egui::CursorIcon::ResizeNeSw
            }
        }
        Some([0, _]) => egui::CursorIcon::ResizeVertical,
        Some(_) => egui::CursorIcon::ResizeHorizontal,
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
    fn presentation(&self, _editor: &Editor) -> tool::Presentation {
        tool::Presentation {
            identity: ui::ToolIdentity {
                icon: ui::icons::Icon::Crop,
                title: "Crop",
            },
            actions: tool::Actions::Confirm("Apply".into()),
            warning: self.edit.borrow().auto_problem.clone(),
            help: "Drag inside to move the image, edges/corners to resize, outside to straighten. Option/Alt resizes from center; Shift keeps the current aspect ratio. Combine both modifiers.",
            navigation_help: None,
            fit_label: "Fit crop",
        }
    }

    fn composition(&self, base: Composition) -> Composition {
        base.cropped(self.edit.borrow().draft)
            .expect("valid Crop draft")
    }

    fn viewport<'a>(&'a mut self, _editor: &'a mut Editor) -> &'a mut Viewport {
        &mut self.viewport
    }

    fn drawer(&mut self, ui: &mut egui::Ui, editor: &mut Editor, cx: &UiContext<'_, Editor>) {
        if std::mem::take(&mut self.edit.borrow_mut().reveal_controls) {
            ui.scroll_to_cursor(Some(egui::Align::Min));
        }
        ui::ToolIdentity {
            icon: ui::icons::Icon::Crop,
            title: "Crop & straighten",
        }
        .inspector(
            ui,
            |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui::icons::button(
                        ui,
                        ui::icons::Icon::Reset,
                        true,
                        "Reset draft",
                        "Reset crop and angle.",
                    )
                    .clicked()
                })
                .inner
            },
            |ui, reset| {
                let propose = ui::TextAction::new("Auto-crop").show(ui).clicked();
                self.controls(ui, reset, &mut editor.status);
                if propose && let Some(photo) = editor.document.visit.current_source {
                    self.request_auto_crop(editor, photo, cx);
                }
            },
        );
    }
    fn canvas(
        &mut self,
        viewer: &mut canvas::Viewer<'_>,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
    ) -> Option<crate::viewport::CanvasLayout> {
        viewer.show(
            self,
            editor,
            cx,
            Editor::photograph_controls,
            |tool, surface, editor, cx| {
                let mut canvas = surface.selected()?;
                tool.edit.borrow_mut().base = canvas.composition;
                let composition = tool::Tool::composition(tool, canvas.composition);
                let (dragging, refit) = {
                    let mut edit = tool.edit.borrow_mut();
                    (edit.drag.is_some(), std::mem::take(&mut edit.refit))
                };
                if refit {
                    tool.viewport.fit();
                }
                let rect = canvas.response.rect;
                let ppp = canvas.ui.ctx().pixels_per_point();
                let relayout = |viewport: &mut Viewport| {
                    let mut layout = viewport.layout_crop(crop_canvas(rect), composition, ppp);
                    layout.canvas = rect;
                    layout
                };
                let mut layout = canvas.layout(&mut tool.viewport, relayout);
                let mut response = canvas.response.clone();
                navigation::consume_primary(&mut response);
                let panning = if dragging {
                    false
                } else {
                    let result = navigation::navigate_view(
                        &mut tool.viewport,
                        canvas.ui,
                        &response,
                        layout,
                        relayout,
                    );
                    layout = result.0;
                    result.1
                };
                let ready = canvas.paint_image(editor, layout, true, cx);
                let interactive = ready
                    && !panning
                    && (dragging || !canvas.ui.input(|input| input.key_down(egui::Key::Space)));
                canvas.ui.add_enabled_ui(interactive, |ui| {
                    let layout = tool.interact(ui, canvas.response, layout, &mut editor.status);
                    tool.rotation_cursor(ui, canvas.response, layout);
                });
                // Geometry edits stage the next pass; this contour matches the painted image.
                tool.paint(canvas.ui, layout);
                Some(layout)
            },
        )
    }
    fn action(&mut self, action: tool::Action, editor: &mut Editor, _cx: &UiContext<'_, Editor>) {
        match action {
            tool::Action::Primary => {
                let draft = self.edit.borrow().draft;
                match editor.accept_crop(draft) {
                    Ok(()) => {
                        editor.status = "Crop applied".into();
                        editor.end_tool();
                    }
                    Err(error) => editor.status = format!("Crop rejected: {error}"),
                }
            }
            tool::Action::Dismiss => {
                editor.status = "Crop cancelled; composition unchanged".into();
                editor.end_tool();
            }
        }
    }
}

pub(super) fn outline_handles(q: [egui::Pos2; 4]) -> [(egui::Pos2, [i8; 2]); 8] {
    [
        (q[0], [-1, -1]),
        (q[1], [1, -1]),
        (q[2], [1, 1]),
        (q[3], [-1, 1]),
        (q[0] + (q[3] - q[0]) * 0.5, [-1, 0]),
        (q[1] + (q[2] - q[1]) * 0.5, [1, 0]),
        (q[0] + (q[1] - q[0]) * 0.5, [0, -1]),
        (q[3] + (q[2] - q[3]) * 0.5, [0, 1]),
    ]
}

/// Shared crop artwork in canvas coordinates, including source-view rotated/reflected frames.
pub(super) fn paint_outline(
    ui: &egui::Ui,
    canvas: egui::Rect,
    q: [egui::Pos2; 4],
    guides: bool,
    shade: u8,
) {
    let painter = ui.painter().with_clip_rect(canvas);
    let u = q[1] - q[0];
    let v = q[3] - q[0];
    let width = u.length();
    let height = v.length();
    if width <= 0. || height <= 0. {
        return;
    }
    let center = q[0] + (q[2] - q[0]) * 0.5;
    let radius =
        center.distance(canvas.min).max(center.distance(canvas.max)) + canvas.size().length();
    let scale = (radius / (width.min(height) * 0.5) + 2.).max(2.);
    let outer = q.map(|p| center + (p - center) * scale);
    // A clipped ring shades only outside the frame, including rotated/offscreen frames.
    let mut mesh = egui::Mesh::default();
    for p in q.into_iter().chain(outer) {
        mesh.colored_vertex(p, egui::Color32::from_black_alpha(shade));
    }
    for i in 0..4 {
        let j = (i + 1) % 4;
        mesh.add_triangle(i, j, 4 + j);
        mesh.add_triangle(i, 4 + j, 4 + i);
    }
    painter.add(egui::Shape::mesh(mesh));
    let bounds = egui::Rect::from_points(&q);
    let aligned = q
        == [
            bounds.min,
            bounds.right_top(),
            bounds.max,
            bounds.left_bottom(),
        ];
    for stroke in [
        egui::Stroke::new(2., egui::Color32::from_black_alpha(180)),
        egui::Stroke::new(0.8, egui::Color32::WHITE),
    ] {
        if aligned {
            painter.rect_stroke(bounds, 0., stroke, egui::StrokeKind::Inside);
        } else {
            painter.add(egui::Shape::closed_line(q.to_vec(), stroke));
        }
    }
    let segment = |a, b, width| {
        painter.line_segment(
            [a, b],
            egui::Stroke::new(width + 1.5, egui::Color32::from_black_alpha(200)),
        );
        painter.line_segment([a, b], egui::Stroke::new(width, egui::Color32::WHITE));
    };
    if guides {
        for fraction in [1. / 3., 2. / 3.] {
            if aligned {
                let x = egui::lerp(bounds.x_range(), fraction);
                let y = egui::lerp(bounds.y_range(), fraction);
                segment(
                    egui::pos2(x, bounds.top()),
                    egui::pos2(x, bounds.bottom()),
                    0.5,
                );
                segment(
                    egui::pos2(bounds.left(), y),
                    egui::pos2(bounds.right(), y),
                    0.5,
                );
            } else {
                segment(q[0] + u * fraction, q[3] + u * fraction, 0.5);
                segment(q[0] + v * fraction, q[1] + v * fraction, 0.5);
            }
        }
    }
    let u = u / width;
    let v = v / height;
    let length = 18_f32.min(width * 0.3).min(height * 0.3);
    for (point, [x, y]) in outline_handles(q) {
        if x != 0 && y != 0 {
            segment(point, point - u * f32::from(x) * length, 2.5);
            segment(point, point - v * f32::from(y) * length, 2.5);
        } else {
            let half = if x == 0 {
                u * 7_f32.min(width * 0.15)
            } else {
                v * 7_f32.min(height * 0.15)
            };
            segment(point - half, point + half, 2.5);
        }
    }
}
