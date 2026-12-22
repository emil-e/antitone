use egui::{CursorIcon, Pos2, Rect};

pub(in crate::editor) fn screen_source_point(
    geometry: crate::viewport::CanvasLayout,
    point: [f64; 2],
) -> Pos2 {
    geometry.screen_frame_point(
        geometry
            .composition
            .source_to_frame(crate::geometry::SourcePoint(point)),
    )
}

pub(in crate::editor) fn distance_to_segment(point: Pos2, start: Pos2, end: Pos2) -> f32 {
    let segment = end - start;
    let length_squared = segment.length_sq();
    if length_squared == 0. {
        return point.distance(start);
    }
    let along = ((point - start).dot(segment) / length_squared).clamp(0., 1.);
    point.distance(start + along * segment)
}

pub(in crate::editor) fn corners(rect: Rect) -> [Pos2; 4] {
    [rect.min, rect.right_top(), rect.max, rect.left_bottom()]
}

pub(in crate::editor) fn hit_handle(q: [Pos2; 4], point: Pos2) -> Option<[i8; 2]> {
    handles(q)
        .into_iter()
        .find(|(position, _)| position.distance(point) <= 9.)
        .map(|(_, handle)| handle)
}

pub(in crate::editor) fn resize_cursor(q: [Pos2; 4], [x, y]: [i8; 2]) -> CursorIcon {
    let direction =
        (q[1] - q[0]).normalized() * f32::from(x) + (q[3] - q[0]).normalized() * f32::from(y);
    let octant = (direction.angle() / std::f32::consts::FRAC_PI_4).round() as i32;
    match octant.rem_euclid(4) {
        0 => CursorIcon::ResizeHorizontal,
        1 => CursorIcon::ResizeNwSe,
        2 => CursorIcon::ResizeVertical,
        _ => CursorIcon::ResizeNeSw,
    }
}

pub(in crate::editor) fn handles(q: [Pos2; 4]) -> [(Pos2, [i8; 2]); 8] {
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
pub(in crate::editor) fn paint(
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
    let aligned = q == corners(bounds);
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
    for (point, [x, y]) in handles(q) {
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
