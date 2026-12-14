use super::{Choice, LAUNCHERS};
use crate::editor::{
    files::FileAction,
    recent_projects::{RecentProject, now},
    ui::{Icon, embedded_texture, icons, instrument_font, instrument_label},
};
use egui::{Align, Align2, Color32, FontId, Id, Layout, Rect, Response, Ui, pos2, vec2};
use std::path::{Path, PathBuf};

const COMPACT_WIDTH: f32 = 400.;
const WIDE_BODY_WIDTH: f32 = 652.;
const SPLIT_WIDTH: f32 = 596.;
const COLUMN_GAP: f32 = 24.;
const HEADER_GAP: f32 = 14.;
const ROW_HEIGHT: f32 = 52.;
const CARD_MARGIN: i8 = 20;
const SURFACE_GUTTER: f32 = 8.;

pub(super) fn show(
    ui: &mut Ui,
    escape_available: bool,
    recent: &[RecentProject],
) -> Option<Choice> {
    let bounds = ui.available_rect_before_wrap().shrink(SURFACE_GUTTER);
    let card = egui::Frame::popup(ui.style()).inner_margin(CARD_MARGIN);
    let available = (bounds.size() - card.total_margin().sum()).max(egui::Vec2::splat(1.));
    let max_width = if recent.is_empty() {
        COMPACT_WIDTH
    } else {
        WIDE_BODY_WIDTH
    };
    let width = available.x.min(max_width);
    let enabled = ui.is_enabled();
    let context = ui.ctx();
    let id = Id::new("welcome-screen");
    let response = egui::Area::new(id)
        .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .constrain_to(bounds)
        .movable(false)
        .sense(egui::Sense::hover())
        .fade_in(false)
        .enabled(enabled)
        .show(context, |ui| {
            card.show(ui, |ui| {
                ui.set_width(width);
                ui.set_max_height(available.y);
                ui.spacing_mut().item_spacing = egui::Vec2::splat(8.);
                egui::ScrollArea::vertical()
                    .min_scrolled_height(1.)
                    .auto_shrink([false, true])
                    .show(ui, |ui| body(ui, recent))
                    .inner
            })
            .inner
        });
    // The area positions itself using its previous measured size after a resize.
    let size = response.response.rect.size();
    let resized = context.data_mut(|data| {
        let key = id.with("previous-size");
        let previous = data.get_temp::<egui::Vec2>(key);
        data.insert_temp(key, size);
        previous != Some(size)
    });
    if resized {
        context.request_repaint();
    }
    if enabled
        && escape_available
        && context.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        Some(Choice::Dismiss)
    } else {
        response.inner
    }
}

fn body(ui: &mut Ui, recent: &[RecentProject]) -> Option<Choice> {
    let subtitle = if recent.is_empty() {
        "Develop your camera-scanned film negatives."
    } else {
        "Start a new roll or pick up where you left off."
    };
    let dismiss = header(ui, subtitle);
    ui.add_space(8.);
    ui.separator();
    ui.add_space(5.);

    let width = ui.available_width();
    let (start, resume) = if recent.is_empty() {
        (start_actions(ui), None)
    } else if width >= SPLIT_WIDTH {
        let start_width = (width - COLUMN_GAP) * 0.44;
        let recent_width = width - start_width - COLUMN_GAP;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = COLUMN_GAP;
            let start = column(ui, start_width, start_actions);
            let resume = column(ui, recent_width, |ui| recent_projects(ui, recent));
            (start, resume)
        })
        .inner
    } else {
        let start = start_actions(ui);
        ui.add_space(12.);
        let resume = recent_projects(ui, recent);
        (start, resume)
    };

    ui.add_space(5.);
    ui.separator();
    let guide = ui
        .scope(|ui| {
            // Selectable labels replace egui's link accessibility role with static text.
            ui.style_mut().interaction.selectable_labels = false;
            ui.link("Read the getting-started guide ↗").clicked()
        })
        .inner;
    if dismiss {
        Some(Choice::Dismiss)
    } else {
        start
            .map(Choice::File)
            .or_else(|| resume.map(Choice::Recent))
            .or_else(|| guide.then_some(Choice::Guide))
    }
}

fn header(ui: &mut Ui, subtitle: &str) -> bool {
    let icon = embedded_texture(
        ui,
        "Antitone app artwork",
        include_bytes!("../../../../../assets/branding/png/icon-128.png"),
        image::ImageFormat::Png,
    );
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = HEADER_GAP;
        let (icon_width, close_width) = (48., 28.);
        let text_width = ui.available_width() - icon_width - close_width - 2. * HEADER_GAP;
        ui.add(egui::Image::from_texture((
            icon.id(),
            vec2(icon_width, icon_width),
        )));
        column(ui, text_width, |ui| {
            ui.spacing_mut().item_spacing.y = 3.;
            ui.label(
                egui::RichText::new("Welcome to Antitone")
                    .font(instrument_font(27.))
                    .strong(),
            );
            ui.label(egui::RichText::new(subtitle).size(14.));
        });
        icons::button_at(
            ui,
            Icon::Close,
            true,
            "Dismiss welcome",
            "Dismiss welcome (Esc)",
            close_width,
        )
        .clicked()
    })
    .inner
}

fn column<R>(ui: &mut Ui, width: f32, body: impl FnOnce(&mut Ui) -> R) -> R {
    let width = width.max(1.);
    ui.allocate_ui_with_layout(vec2(width, 0.), Layout::top_down(Align::Min), |ui| {
        ui.set_width(width);
        body(ui)
    })
    .inner
}

fn start_actions(ui: &mut Ui) -> Option<FileAction> {
    ui.label(instrument_label("Get started", 11.));
    let mut choice = None;
    for (action, icon, title, detail) in LAUNCHERS {
        let shortcut = action
            .menu_action()
            .and_then(|action| action.shortcut())
            .map_or_else(String::new, |shortcut| ui.ctx().format_shortcut(&shortcut));
        let response = ui
            .push_id(action, |ui| {
                row(
                    ui,
                    Row {
                        icon,
                        title,
                        detail,
                        note: &shortcut,
                        recent: false,
                        primary: action == FileAction::Add,
                    },
                )
            })
            .inner;
        if response.clicked() {
            choice = Some(action);
        }
    }
    choice
}

fn recent_projects(ui: &mut Ui, recent: &[RecentProject]) -> Option<PathBuf> {
    ui.label(instrument_label("Recent projects", 11.));
    let now = now();
    let mut choice = None;
    for entry in recent {
        let title = project_name(&entry.path);
        let folder = compact_parent(&entry.path);
        let path = entry.path.display().to_string();
        let note = last_used(now.saturating_sub(entry.last_used));
        let response = ui
            .push_id(&entry.path, |ui| {
                let response = row(
                    ui,
                    Row {
                        icon: Icon::Project,
                        title: &title,
                        detail: &folder,
                        note: &note,
                        recent: true,
                        primary: false,
                    },
                );
                ui.ctx().accesskit_node_builder(response.id, |node| {
                    node.set_description(path.as_str())
                });
                response.on_hover_text(&path)
            })
            .inner;
        if response.clicked() {
            choice = Some(entry.path.clone());
        }
    }
    choice
}

fn project_name(path: &Path) -> std::borrow::Cow<'_, str> {
    let stem = path.file_stem().unwrap_or(path.as_os_str());
    // Legacy Antitone projects can carry both extensions.
    let stem_path = Path::new(stem);
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        && stem_path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("antitone"))
    {
        return stem_path.file_stem().unwrap_or(stem).to_string_lossy();
    }
    stem.to_string_lossy()
}

fn compact_parent(path: &Path) -> String {
    let parent = path.parent().unwrap_or(path);
    let mut parts = parent.components().rev();
    let mut tail = parts.by_ref().take(3).collect::<Vec<_>>();
    if parts.next().is_none() {
        return parent.display().to_string();
    }
    tail.reverse();
    let shortened: PathBuf = tail.into_iter().collect();
    format!("…{}{}", std::path::MAIN_SEPARATOR, shortened.display())
}

fn last_used(age_seconds: u64) -> String {
    if age_seconds < 60 {
        return "Just now".into();
    }
    match age_seconds / 86_400 {
        0 => "Within 24h".into(),
        1 => "1 day ago".into(),
        days @ 2..=6 => format!("{days} days ago"),
        7..=13 => "1 week ago".into(),
        days => format!("{} weeks ago", days / 7),
    }
}

struct Row<'a> {
    icon: Icon,
    title: &'a str,
    detail: &'a str,
    note: &'a str,
    recent: bool,
    primary: bool,
}

fn row(ui: &mut Ui, row: Row<'_>) -> Response {
    let size = vec2(ui.available_width(), ROW_HEIGHT);
    let accent = ui.visuals().selection.stroke.color;
    let surface = ui.visuals().panel_fill;
    let response = ui
        .scope(|ui| {
            let mut button = egui::Button::new("").min_size(size).corner_radius(6);
            if row.primary {
                button = button.fill(accent);
            } else {
                let idle = &mut ui.visuals_mut().widgets.inactive;
                idle.bg_stroke = egui::Stroke::new(1., idle.weak_bg_fill);
                idle.weak_bg_fill = surface.lerp_to_gamma(idle.weak_bg_fill, 0.5);
            }
            ui.add(button)
        })
        .inner;
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Button, response.enabled(), row.title)
    });
    let rect = response.rect;
    let visuals = ui.style().interact(&response);
    let (ink, sub_ink, glyph_ink) = if row.primary {
        (surface, surface, surface)
    } else {
        (
            ui.visuals().strong_text_color(),
            visuals.fg_stroke.color,
            accent,
        )
    };
    let painter = ui.painter_at(rect);
    if response.has_focus() {
        let stroke = if row.primary { surface } else { accent };
        painter.rect_stroke(
            rect.shrink(2.),
            4.,
            egui::Stroke::new(1.5, stroke),
            egui::StrokeKind::Inside,
        );
    }
    row.icon.paint_at_size(
        ui,
        pos2(rect.left() + 21., rect.center().y),
        16.,
        egui::Stroke::new(1.5, glyph_ink),
    );

    let left = rect.left() + 42.;
    let mut right = rect.right() - 12.;
    if row.recent {
        Icon::ChevronRight.paint_at_size(
            ui,
            pos2(right - 4., rect.center().y),
            12.,
            egui::Stroke::new(1.3, sub_ink),
        );
        right -= 16.;
    }
    let note_y = rect.top() + if row.recent { 29. } else { 9. };
    let note_width = painter
        .text(
            pos2(right, note_y),
            Align2::RIGHT_TOP,
            row.note,
            FontId::proportional(11.),
            sub_ink,
        )
        .width();
    let reserved = note_width + 10.;
    let title_end = if row.recent { right } else { right - reserved };
    let detail_end = if row.recent { right - reserved } else { right };
    single_line(
        ui,
        row.title,
        Rect::from_x_y_ranges(left..=title_end, (rect.top() + 7.)..=rect.bottom()),
        instrument_font(15.),
        ink,
    );
    single_line(
        ui,
        row.detail,
        Rect::from_x_y_ranges(left..=detail_end, (rect.top() + 28.)..=rect.bottom()),
        FontId::proportional(12.),
        sub_ink,
    );
    response
}

fn single_line(ui: &Ui, value: &str, bounds: Rect, font: FontId, ink: Color32) {
    if bounds.width() > 0. {
        let mut job = egui::text::LayoutJob::simple_singleline(value.into(), font, ink);
        job.wrap.max_width = bounds.width();
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
        ui.painter_at(bounds).galley(bounds.min, galley, ink);
    }
}
