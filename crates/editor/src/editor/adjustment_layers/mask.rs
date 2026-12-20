use super::{Stack, Target};
#[cfg(test)]
use crate::editor::*;
use crate::editor::{canvas, context, status, tool, ui};
use crate::{
    Error,
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    geometry::SourcePoint,
    grade::GradeSettings,
    project::{AdjustmentLayerId, AdjustmentLayers, Source},
    viewport::CanvasLayout,
};
use glam::DVec2;
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

pub(super) const DEFAULT_RADIAL_FEATHER: f64 = 0.8;

mod hosted;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Kind {
    Linear,
    Radial,
}

impl Kind {
    fn of(mask: AdjustmentLayerCoverage) -> Option<Self> {
        match mask {
            AdjustmentLayerCoverage::Linear { .. } => Some(Self::Linear),
            AdjustmentLayerCoverage::Radial { .. } => Some(Self::Radial),
            AdjustmentLayerCoverage::Global {} => None,
        }
    }

    fn validate(self, stack: &Stack, id: Option<AdjustmentLayerId>) -> Result<(), Error> {
        let project = stack.effective()?;
        let source_id = stack
            .id()
            .ok_or(Error::InvalidParameter("no selected source"))?;
        let source = project.source(source_id)?;
        let Some(id) = id else {
            return Ok(());
        };
        let layer = source
            .adjustment_layers
            .as_ref()
            .and_then(|layers| layers.get(id))
            .ok_or(Error::InvalidParameter("unknown adjustment-layer ID"))?;
        let actual = Self::of(layer.adjustment.mask).ok_or(Error::InvalidParameter(
            "global layers have no editable mask",
        ))?;
        if actual != self {
            return Err(Error::InvalidParameter("mask and tool differ"));
        }
        Ok(())
    }

    fn title(self) -> &'static str {
        match self {
            Self::Linear => "Linear gradient",
            Self::Radial => "Radial gradient",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Linear => {
                "Drag endpoints to change the fade; drag the connector to move it. Release accepts each gesture."
            }
            Self::Radial => {
                "Drag inside to move, squares to reshape, the outer handle to rotate, or the inner diamond to feather. Release accepts each gesture."
            }
        }
    }
}

enum MaskDrag {
    Linear(LinearDrag),
    Radial(RadialDrag),
}

impl MaskDrag {
    fn update(&self, layout: CanvasLayout, point: egui::Pos2) -> AdjustmentLayerCoverage {
        match self {
            Self::Linear(drag) => drag.update(layout, point),
            Self::Radial(drag) => drag.update(layout, point),
        }
    }
}

/// The tool's target and unfinished gesture; accepted geometry stays in the layer.
pub(in crate::editor) struct MaskEdit {
    target: Option<AdjustmentLayerId>,
    kind: Kind,
    gesture: Option<MaskGesture>,
    error: Option<String>,
}

struct MaskGesture {
    original: Option<AdjustmentLayerCoverage>,
    mask: Option<AdjustmentLayerCoverage>,
    drag: MaskDrag,
}

#[derive(Clone, Copy)]
enum Handle {
    New,
    Start,
    End,
    Body,
}

struct LinearDrag {
    handle: Handle,
    point: SourcePoint,
    mask: Option<AdjustmentLayerCoverage>,
}

impl MaskEdit {
    pub(in crate::editor) fn creating(&self) -> bool {
        self.target.is_none()
    }

    #[cfg(test)]
    pub(in crate::editor) fn valid(&self) -> bool {
        self.gesture
            .as_ref()
            .and_then(|gesture| gesture.mask)
            .is_some_and(|mask| mask.validate().is_ok())
    }

    pub(in crate::editor) fn dragging(&self) -> bool {
        self.gesture.is_some()
    }

    fn begin_drag(
        &mut self,
        layout: CanvasLayout,
        origin: egui::Pos2,
        mask: Option<AdjustmentLayerCoverage>,
    ) {
        let mask = if self.creating() { None } else { mask };
        let drag = match self.kind {
            Kind::Linear => MaskDrag::Linear(LinearDrag {
                handle: handle_at(mask, layout, origin),
                point: source_point(layout, origin),
                mask,
            }),
            Kind::Radial => MaskDrag::Radial(RadialDrag::begin(
                mask,
                layout,
                origin,
                match mask {
                    Some(AdjustmentLayerCoverage::Radial { feather, .. }) => feather,
                    _ => DEFAULT_RADIAL_FEATHER,
                },
            )),
        };
        self.gesture = Some(MaskGesture {
            original: mask,
            mask,
            drag,
        });
    }

    fn preview_source(&self, source: &Source) -> Option<Source> {
        if self.creating() || !self.dragging() {
            return None;
        }
        let mut source = source.clone();
        self.apply(source.adjustment_layers.as_mut()?, None, || {
            unreachable!("a mask preview edits an existing layer")
        })
        .ok()?;
        Some(source)
    }

    fn accept(&self, stack: &Stack) -> Result<AdjustmentLayerId, Error> {
        let above = match stack.target() {
            Target::Layer(id) => Some(id),
            Target::None => None,
        };
        let source = stack
            .id()
            .ok_or(Error::InvalidParameter("no selected photo"))?;
        let document = stack.accepted()?;
        stack.edit("Adjustment layers", |layers| {
            self.apply(layers, above, || {
                document.ids.layer(document.project.source(source)?)
            })
        })
    }

    fn apply(
        &self,
        layers: &mut AdjustmentLayers,
        above: Option<AdjustmentLayerId>,
        allocate: impl FnOnce() -> Result<AdjustmentLayerId, Error>,
    ) -> Result<AdjustmentLayerId, Error> {
        let gesture = self
            .gesture
            .as_ref()
            .ok_or(Error::InvalidParameter("draw a gradient first"))?;
        let mask = gesture
            .mask
            .ok_or(Error::InvalidParameter("draw a gradient first"))?;
        if let Some(id) = self.target {
            let record = layers
                .get(id)
                .ok_or(Error::InvalidParameter("unknown adjustment-layer ID"))?;
            if Some(record.adjustment.mask) != gesture.original {
                return Err(Error::InvalidParameter("mask geometry changed"));
            }
            layers.edit(id, |layer| layer.mask = mask)?;
            Ok(id)
        } else {
            let id = allocate()?;
            let kind = if self.kind == Kind::Linear {
                "Linear"
            } else {
                "Radial"
            };
            layers.insert_above(
                above,
                crate::project::AdjustmentLayerRecord {
                    id,
                    name: format!("{kind} {}", id.0),
                    adjustment: AdjustmentLayer {
                        mask,
                        grade: GradeSettings::default(),
                        enabled: true,
                        invert: false,
                        strength: 1.,
                    },
                },
            )?;
            Ok(id)
        }
    }
}

fn source_point(layout: CanvasLayout, point: egui::Pos2) -> SourcePoint {
    layout
        .composition
        .frame_to_source(layout.frame_point(point))
}

fn screen_point(layout: CanvasLayout, point: SourcePoint) -> egui::Pos2 {
    layout.screen_frame_point(layout.composition.source_to_frame(point))
}

fn handle_at(
    mask: Option<AdjustmentLayerCoverage>,
    layout: CanvasLayout,
    point: egui::Pos2,
) -> Handle {
    let Some(AdjustmentLayerCoverage::Linear { start, end }) = mask else {
        return Handle::New;
    };
    let a = screen_point(layout, start);
    let b = screen_point(layout, end);
    if a.distance(point) <= 9. {
        return Handle::Start;
    }
    if b.distance(point) <= 9. {
        return Handle::End;
    }
    let delta = b - a;
    let t = ((point - a).dot(delta) / delta.length_sq()).clamp(0., 1.);
    if (a + delta * t).distance(point) <= 7. {
        Handle::Body
    } else {
        Handle::New
    }
}

impl LinearDrag {
    fn update(&self, layout: CanvasLayout, point: egui::Pos2) -> AdjustmentLayerCoverage {
        let next = source_point(layout, point);
        if next == self.point
            && let Some(mask) = self.mask
        {
            return mask;
        }
        let delta = DVec2::from_array(next.0) - DVec2::from_array(self.point.0);
        match (self.handle, self.mask) {
            (Handle::Start, Some(AdjustmentLayerCoverage::Linear { start, end })) => {
                AdjustmentLayerCoverage::Linear {
                    start: SourcePoint((DVec2::from_array(start.0) + delta).to_array()),
                    end,
                }
            }
            (Handle::End, Some(AdjustmentLayerCoverage::Linear { start, end })) => {
                AdjustmentLayerCoverage::Linear {
                    start,
                    end: SourcePoint((DVec2::from_array(end.0) + delta).to_array()),
                }
            }
            (Handle::Body, Some(AdjustmentLayerCoverage::Linear { start, end })) => {
                AdjustmentLayerCoverage::Linear {
                    start: SourcePoint((DVec2::from_array(start.0) + delta).to_array()),
                    end: SourcePoint((DVec2::from_array(end.0) + delta).to_array()),
                }
            }
            _ => AdjustmentLayerCoverage::Linear {
                start: next,
                end: self.point,
            },
        }
    }
}

fn hits(mask: AdjustmentLayerCoverage, layout: CanvasLayout, point: egui::Pos2) -> bool {
    match mask {
        AdjustmentLayerCoverage::Global {} => false,
        AdjustmentLayerCoverage::Linear { .. } => {
            !matches!(handle_at(Some(mask), layout, point), Handle::New)
        }
        AdjustmentLayerCoverage::Radial { .. } => radial_hit(mask, layout, point),
    }
}

fn selected_mask(stack: &Stack) -> Option<AdjustmentLayer> {
    let Target::Layer(id) = stack.target() else {
        return None;
    };
    stack
        .accepted()
        .ok()?
        .project
        .source(stack.id()?)
        .ok()?
        .adjustment_layers
        .as_ref()?
        .get(id)
        .map(|record| record.adjustment)
        .filter(|layer| Kind::of(layer.mask).is_some())
}

fn paint_geometry(
    ui: &egui::Ui,
    layout: CanvasLayout,
    mask: AdjustmentLayerCoverage,
    invert: bool,
    coverage: bool,
    dragging: bool,
) {
    let painter = ui.painter().with_clip_rect(layout.canvas);
    if coverage {
        paint_coverage(
            &painter,
            layout,
            mask,
            invert,
            ui.visuals().selection.stroke.color,
        );
    }
    if let AdjustmentLayerCoverage::Radial { .. } = mask {
        paint_radial(&painter, layout, mask);
        return;
    }
    let AdjustmentLayerCoverage::Linear { start, end } = mask else {
        unreachable!()
    };
    let a = screen_point(layout, start);
    let b = screen_point(layout, end);
    if !a.is_finite() || !b.is_finite() {
        return;
    }
    let delta = b - a;
    if !delta.is_finite() || !delta.length_sq().is_finite() {
        return;
    }
    let stroke = egui::Stroke::new(1., egui::Color32::WHITE);
    painter.line_segment([a, b], stroke);
    if delta.length_sq() > 0. {
        let extent = egui::vec2(-delta.y, delta.x).normalized() * layout.canvas.size().length();
        for point in [a, b] {
            painter.line_segment([point - extent, point + extent], stroke);
        }
        let direction = delta.normalized() * if invert { -1. } else { 1. };
        let tip = a + delta * 0.5 + direction * 7.;
        let side = egui::vec2(-direction.y, direction.x) * 4.;
        painter.add(egui::Shape::convex_polygon(
            vec![
                tip,
                tip - direction * 10. + side,
                tip - direction * 10. - side,
            ],
            egui::Color32::WHITE,
            egui::Stroke::new(1., egui::Color32::BLACK),
        ));
    }
    let hover = ui.input(|input| input.pointer.hover_pos());
    for (point, full) in [(a, invert), (b, !invert)] {
        painter.circle_filled(point, 6., egui::Color32::BLACK);
        painter.circle(
            point,
            4.,
            if full {
                egui::Color32::WHITE
            } else {
                egui::Color32::BLACK
            },
            stroke,
        );
        if dragging || hover.is_some_and(|hover| hover.distance(point) < 15.) {
            let text = if full { "100%" } else { "0%" };
            let galley = painter.layout_no_wrap(
                text.into(),
                egui::FontId::proportional(12.),
                egui::Color32::WHITE,
            );
            let rect =
                egui::Rect::from_min_size(point + egui::vec2(9., -18.), galley.size()).expand(3.);
            painter.rect_filled(rect, 2., egui::Color32::BLACK);
            painter.galley(rect.min + egui::vec2(3., 3.), galley, egui::Color32::WHITE);
        }
    }
}

// Derived UI tessellation only; the photographic mask remains analytic and source-owned.
fn paint_coverage(
    painter: &egui::Painter,
    layout: CanvasLayout,
    mask: AdjustmentLayerCoverage,
    invert: bool,
    color: egui::Color32,
) {
    let rect = layout.image.intersect(layout.canvas);
    if !rect.is_positive() {
        return;
    }
    let columns = ((rect.width() / 8.).ceil() as usize).clamp(1, 160);
    let rows = ((rect.height() / 8.).ceil() as usize).clamp(1, 160);
    let mut mesh = egui::Mesh::default();
    for y in 0..=rows {
        for x in 0..=columns {
            let point = egui::pos2(
                rect.left() + rect.width() * x as f32 / columns as f32,
                rect.top() + rect.height() * y as f32 / rows as f32,
            );
            let coverage = mask.coverage(source_point(layout, point)).unwrap_or(0.);
            let coverage = if invert { 1. - coverage } else { coverage };
            mesh.colored_vertex(point, color.linear_multiply(coverage as f32 * 0.28));
        }
    }
    for y in 0..rows {
        for x in 0..columns {
            let a = (y * (columns + 1) + x) as u32;
            let b = a + columns as u32 + 1;
            mesh.add_triangle(a, a + 1, b);
            mesh.add_triangle(a + 1, b + 1, b);
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

/// Weak observation of the photo-owned tool; leaving the tool releases its unfinished mask.
pub(super) struct MaskEditor<T: ?Sized + tool::Surface> {
    installation: tool::Installation<T>,
    active: Weak<RefCell<MaskEdit>>,
}

impl<T: ?Sized + tool::Surface> Drop for MaskEditor<T> {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl<T: ?Sized + tool::Surface> Default for MaskEditor<T> {
    fn default() -> Self {
        Self {
            installation: Default::default(),
            active: Weak::new(),
        }
    }
}

impl<T: ?Sized + tool::Surface> MaskEditor<T> {
    pub(super) fn active(&self) -> Option<Rc<RefCell<MaskEdit>>> {
        if !self.installation.is_active() {
            return None;
        }
        self.active.upgrade()
    }

    pub(super) fn target(&self) -> Option<AdjustmentLayerId> {
        self.active()?.borrow().target
    }

    pub(super) fn cancel(&self) {
        self.installation.dismiss();
    }

    pub(super) fn begin(
        &mut self,
        stack: &Rc<Stack>,
        tools: &tool::Tools<T>,
        kind: Kind,
        id: Option<AdjustmentLayerId>,
        status: &status::Handle,
    ) -> bool {
        if let Err(error) = kind.validate(stack, id) {
            status.set(format!("Mask unavailable: {error}"));
            return false;
        }
        let edit = Rc::new(RefCell::new(MaskEdit {
            target: id,
            kind,
            gesture: None,
            error: None,
        }));
        let tool = Rc::new(RefCell::new(MaskTool {
            stack: stack.clone(),
            edit: edit.clone(),
            installation: Default::default(),
        }));
        let Some(installation) = T::install_tool(tools, tool.clone()) else {
            return false;
        };
        tool.borrow_mut().installation = installation.clone();
        self.installation = installation;
        self.active = Rc::downgrade(&edit);

        if let Some(id) = id {
            stack.select(Target::Layer(id));
        }
        status.set(if id.is_some() {
            format!("Edit {} · Done to finish", kind.title().to_lowercase())
        } else {
            format!("Draw {} · Escape cancels", kind.title().to_lowercase())
        });
        true
    }
}

struct MaskTool<T: ?Sized> {
    stack: Rc<Stack>,
    edit: Rc<RefCell<MaskEdit>>,
    installation: tool::Installation<T>,
}

impl MaskEdit {
    fn cancel_gesture(&mut self) {
        self.gesture = None;
        self.error = None;
    }

    fn update(&mut self, layout: CanvasLayout, point: egui::Pos2) {
        if let Some(gesture) = &self.gesture {
            self.propose(gesture.drag.update(layout, point));
        }
    }

    fn propose(&mut self, mask: AdjustmentLayerCoverage) {
        let collapsed = match mask {
            AdjustmentLayerCoverage::Linear { start, end } => start == end,
            AdjustmentLayerCoverage::Radial { radii, .. } => radii.contains(&0.),
            AdjustmentLayerCoverage::Global {} => false,
        };
        self.gesture.as_mut().expect("active mask drag").mask = (!collapsed).then_some(mask);
    }

    fn paint(
        &self,
        ui: &egui::Ui,
        layout: CanvasLayout,
        selected: Option<AdjustmentLayer>,
        coverage: bool,
    ) {
        if let Some(mask) = self
            .gesture
            .as_ref()
            .and_then(|gesture| gesture.mask)
            .or_else(|| {
                selected
                    .map(|layer| layer.mask)
                    .filter(|_| !self.creating())
            })
        {
            paint_geometry(
                ui,
                layout,
                mask,
                !self.creating() && selected.is_some_and(|layer| layer.invert),
                coverage,
                self.dragging(),
            );
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum RadialHandle {
    New,
    Center,
    Axis(usize, f64),
    Rotate,
    Feather,
}

struct RadialDrag {
    handle: RadialHandle,
    point: SourcePoint,
    mask: Option<AdjustmentLayerCoverage>,
    feather: f64,
}

fn axes(angle: f64) -> [DVec2; 2] {
    let (sin, cos) = angle.sin_cos();
    [DVec2::new(cos, sin), DVec2::new(-sin, cos)]
}

fn position(center: SourcePoint, radii: [f64; 2], angle: f64, unit: DVec2) -> SourcePoint {
    let [x, y] = axes(angle);
    SourcePoint(
        (DVec2::from_array(center.0) + x * radii[0] * unit.x + y * radii[1] * unit.y).to_array(),
    )
}

fn normalized_radius(point: SourcePoint, center: SourcePoint, radii: [f64; 2], angle: f64) -> f64 {
    let delta = DVec2::from_array(point.0) - DVec2::from_array(center.0);
    let [x, y] = axes(angle);
    (delta.dot(x) / radii[0]).hypot(delta.dot(y) / radii[1])
}

fn handles(mask: AdjustmentLayerCoverage, layout: CanvasLayout) -> Vec<(egui::Pos2, RadialHandle)> {
    let AdjustmentLayerCoverage::Radial {
        center,
        radii,
        angle,
        feather,
    } = mask
    else {
        return Vec::new();
    };
    let screen = screen_point(layout, center);
    let x_end = screen_point(layout, position(center, radii, angle, DVec2::X));
    let x_direction = x_end - screen;
    let mut result = vec![(screen, RadialHandle::Center)];
    for axis in 0..2 {
        for sign in [-1., 1.] {
            let unit = if axis == 0 {
                DVec2::new(sign, 0.)
            } else {
                DVec2::new(0., sign)
            };
            result.push((
                screen_point(layout, position(center, radii, angle, unit)),
                RadialHandle::Axis(axis, sign),
            ));
        }
    }
    if x_direction.is_finite()
        && x_direction.length_sq().is_finite()
        && x_direction.length_sq() > 0.
    {
        result.push((x_end + x_direction.normalized() * 28., RadialHandle::Rotate));
    }
    // At full feather the inner boundary collapses; the slider remains available.
    if feather < 1. {
        let diagonal = DVec2::splat(std::f64::consts::FRAC_1_SQRT_2 * (1. - feather));
        result.push((
            screen_point(layout, position(center, radii, angle, diagonal)),
            RadialHandle::Feather,
        ));
    }
    result
}

fn radial_hit(mask: AdjustmentLayerCoverage, layout: CanvasLayout, point: egui::Pos2) -> bool {
    radial_handle_at(Some(mask), layout, point) != RadialHandle::New
}

fn radial_handle_at(
    mask: Option<AdjustmentLayerCoverage>,
    layout: CanvasLayout,
    point: egui::Pos2,
) -> RadialHandle {
    let Some(
        mask @ AdjustmentLayerCoverage::Radial {
            center,
            radii,
            angle,
            ..
        },
    ) = mask
    else {
        return RadialHandle::New;
    };
    if radii
        .iter()
        .any(|radius| !radius.is_finite() || *radius <= 0.)
    {
        return RadialHandle::New;
    }
    if let Some((_, handle)) = handles(mask, layout)
        .into_iter()
        .filter(|(position, _)| position.is_finite() && position.distance(point) <= 9.)
        .min_by(|(a, _), (b, _)| a.distance_sq(point).total_cmp(&b.distance_sq(point)))
    {
        return handle;
    }
    if normalized_radius(source_point(layout, point), center, radii, angle) < 1. {
        RadialHandle::Center
    } else {
        RadialHandle::New
    }
}

impl RadialDrag {
    fn begin(
        mask: Option<AdjustmentLayerCoverage>,
        layout: CanvasLayout,
        point: egui::Pos2,
        feather: f64,
    ) -> Self {
        Self {
            handle: radial_handle_at(mask, layout, point),
            point: source_point(layout, point),
            mask,
            feather,
        }
    }

    fn update(&self, layout: CanvasLayout, point: egui::Pos2) -> AdjustmentLayerCoverage {
        let next = source_point(layout, point);
        if next == self.point
            && let Some(mask) = self.mask
        {
            return mask;
        }
        if let Some(AdjustmentLayerCoverage::Radial {
            mut center,
            mut radii,
            mut angle,
            mut feather,
        }) = self.mask
            && self.handle != RadialHandle::New
        {
            let delta = DVec2::from_array(next.0) - DVec2::from_array(self.point.0);
            match self.handle {
                RadialHandle::Center => {
                    center = SourcePoint((DVec2::from_array(center.0) + delta).to_array())
                }
                RadialHandle::Axis(axis, sign) => {
                    radii[axis] = (radii[axis] + sign * delta.dot(axes(angle)[axis])).abs()
                }
                RadialHandle::Rotate => {
                    let before = DVec2::from_array(self.point.0) - DVec2::from_array(center.0);
                    let after = DVec2::from_array(next.0) - DVec2::from_array(center.0);
                    if before.length_squared() > 0. && after.length_squared() > 0. {
                        let rotation = after.y.atan2(after.x) - before.y.atan2(before.x);
                        angle += rotation.sin().atan2(rotation.cos());
                    }
                }
                RadialHandle::Feather => {
                    let before = normalized_radius(self.point, center, radii, angle);
                    let after = normalized_radius(next, center, radii, angle);
                    feather = (feather + before - after).clamp(0., 1.);
                }
                RadialHandle::New => unreachable!(),
            }
            return AdjustmentLayerCoverage::Radial {
                center,
                radii,
                angle,
                feather,
            };
        }
        let start = layout.composition.source_to_frame(self.point);
        let end = layout.composition.source_to_frame(next);
        let horizontal = layout
            .composition
            .frame_to_source(crate::geometry::FramePoint([start.0[0] + 1., start.0[1]]));
        let direction = DVec2::from_array(horizontal.0) - DVec2::from_array(self.point.0);
        AdjustmentLayerCoverage::Radial {
            center: self.point,
            radii: [(end.0[0] - start.0[0]).hypot(end.0[1] - start.0[1]); 2],
            angle: direction.y.atan2(direction.x),
            feather: self.feather,
        }
    }
}

fn paint_radial(painter: &egui::Painter, layout: CanvasLayout, mask: AdjustmentLayerCoverage) {
    let AdjustmentLayerCoverage::Radial {
        center,
        radii,
        angle,
        feather,
    } = mask
    else {
        return;
    };
    let screen = screen_point(layout, center);
    let x_end = screen_point(layout, position(center, radii, angle, DVec2::X));
    let y_end = screen_point(layout, position(center, radii, angle, DVec2::Y));
    if ![screen, x_end, y_end].iter().all(|point| point.is_finite()) {
        return;
    }
    let radius = screen.distance(x_end).max(screen.distance(y_end));
    if !radius.is_finite() {
        return;
    }
    // This bounds UI-guide tessellation only; photographic masks remain analytic.
    let segments = (std::f32::consts::PI * (radius / 0.5).sqrt())
        .ceil()
        .clamp(32., 1024.) as usize;
    let stroke = egui::Stroke::new(1., egui::Color32::WHITE);
    for scale in [1., 1. - feather] {
        if scale == 0. {
            continue;
        }
        let points: Vec<_> = (0..=segments)
            .map(|index| {
                let theta = std::f64::consts::TAU * index as f64 / segments as f64;
                screen_point(
                    layout,
                    position(
                        center,
                        radii,
                        angle,
                        DVec2::new(theta.cos(), theta.sin()) * scale,
                    ),
                )
            })
            .collect();
        if points.iter().all(|point| point.is_finite()) {
            painter.add(egui::Shape::line(points, stroke));
        }
        if feather == 0. {
            break;
        }
    }
    for (point, handle) in handles(mask, layout) {
        if !point.is_finite() {
            continue;
        }
        match handle {
            RadialHandle::Axis(..) => {
                painter.rect(
                    egui::Rect::from_center_size(point, egui::vec2(7., 7.)),
                    0.,
                    egui::Color32::BLACK,
                    stroke,
                    egui::StrokeKind::Middle,
                );
            }
            RadialHandle::Feather => {
                let points = [
                    egui::vec2(0., -5.),
                    egui::vec2(5., 0.),
                    egui::vec2(0., 5.),
                    egui::vec2(-5., 0.),
                ]
                .map(|delta| point + delta)
                .to_vec();
                painter.add(egui::Shape::convex_polygon(
                    points,
                    egui::Color32::BLACK,
                    stroke,
                ));
            }
            RadialHandle::Center | RadialHandle::Rotate => {
                if handle == RadialHandle::Rotate {
                    painter.line_segment([x_end, point], stroke);
                }
                painter.circle_filled(point, 4., egui::Color32::BLACK);
                painter.circle_stroke(point, 4., stroke);
            }
            RadialHandle::New => {}
        }
    }
}

#[cfg(test)]
mod contextual_tests;
#[cfg(test)]
mod radial_tests;
#[cfg(test)]
mod save_tests;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
