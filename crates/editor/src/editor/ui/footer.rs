use super::{Icon, Progress, icons};
use egui::{Align, InnerResponse, Layout, Rect, TextStyle, Ui, UiBuilder};

pub(in crate::editor) const FOOTER_HEIGHT: f32 = 23.;
const GAP: f32 = 6.;
const SPINNER: f32 = 12.;
const CANCEL_SLOT: f32 = 22.;

#[derive(Clone, Copy)]
pub(in crate::editor) struct ActivityCancel<'a> {
    pub name: &'a str,
    pub enabled: bool,
}

pub(in crate::editor) struct FooterActivity<'a> {
    pub title: &'a str,
    pub progress: Progress<'a>,
    pub cancel: Option<ActivityCancel<'a>>,
}

/// The footer, not its contents, reserves workspace space.
pub(in crate::editor) fn status_footer(
    ui: &mut Ui,
    status: impl FnOnce(&mut Ui),
    activity: Option<FooterActivity<'_>>,
) -> InnerResponse<bool> {
    let frame = egui::Frame::side_top_panel(ui.style()).inner_margin(egui::Margin::symmetric(8, 0));
    egui::Panel::bottom("status")
        .exact_size(FOOTER_HEIGHT)
        .resizable(false)
        .frame(frame)
        .show(ui, |ui| {
            let strip = ui.max_rect().intersect(ui.clip_rect());
            let mut status_rect = strip;
            let activity_rect = activity.as_ref().map(|activity| {
                let mut rect = strip;
                // Keep some room for status when both strings are long. Reserve the
                // controls before either text region as the window narrows.
                let cap = (strip.width() * (2. / 3.)).max(activity.controls_width());
                let width = activity.width(ui).min(cap).min(strip.width());
                rect.min.x = strip.right() - width;
                status_rect.max.x = (rect.left() - GAP).max(strip.left());
                rect
            });
            if status_rect.width() > 0. {
                status(&mut row(ui, "status-message", status_rect));
            }
            activity
                .zip(activity_rect)
                .is_some_and(|(activity, rect)| activity.show(ui, rect))
        })
}

// These children do not advance the panel's layout. A taller widget is clipped
// inside its row instead of being allowed to change the workspace bounds.
fn row(ui: &mut Ui, id: &str, rect: Rect) -> Ui {
    let mut child = ui.new_child(
        UiBuilder::new()
            // The optional count must not change Cancel's widget ID mid-click or while focused.
            .id(ui.id().with(id))
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}

impl FooterActivity<'_> {
    fn count(&self) -> String {
        match self.progress {
            Progress::Measured { label, .. } => format!("· {label}"),
            Progress::Indeterminate => String::new(),
        }
    }

    fn text_width(ui: &Ui, text: &str) -> f32 {
        ui.painter()
            .layout_no_wrap(
                text.to_owned(),
                TextStyle::Body.resolve(ui.style()),
                ui.visuals().text_color(),
            )
            .size()
            .x
            .ceil()
    }

    fn controls_width(&self) -> f32 {
        SPINNER
            + if self.cancel.is_some() {
                GAP + CANCEL_SLOT
            } else {
                0.
            }
    }

    fn width(&self, ui: &Ui) -> f32 {
        let count = self.count();
        self.controls_width()
            + GAP
            + Self::text_width(ui, self.title)
            + if count.is_empty() {
                0.
            } else {
                GAP + Self::text_width(ui, &count)
            }
    }

    fn show(&self, ui: &mut Ui, bounds: Rect) -> bool {
        let mut contents = row(ui, "footer-activity", bounds);
        let cancel_left = if self.cancel.is_some() {
            (bounds.right() - CANCEL_SLOT).max(bounds.left())
        } else {
            bounds.right()
        };
        let spinner = contents.put(
            Rect::from_min_size(bounds.min, egui::vec2(SPINNER, bounds.height())),
            egui::Spinner::new()
                .size(SPINNER)
                .color(ui.visuals().weak_text_color()),
        );
        spinner.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(
                egui::WidgetType::ProgressIndicator,
                spinner.enabled(),
                self.title,
            );
            if let Progress::Measured { fraction, label } = self.progress {
                info.value = Some(f64::from(fraction) * 100.);
                info.current_text_value = Some(label.into());
            }
            info
        });

        let mut text = bounds;
        text.min.x += SPINNER + GAP;
        text.max.x = cancel_left - if self.cancel.is_some() { GAP } else { 0. };
        if text.width() > 0. {
            let count = self.count();
            if !count.is_empty() {
                let count_width = Self::text_width(ui, &count).min(text.width() * 0.5);
                let mut count_rect = text;
                count_rect.min.x = count_rect.right() - count_width;
                row(&mut contents, "activity-count", count_rect)
                    .add(egui::Label::new(egui::RichText::new(count).weak()).truncate());
                text.max.x = (count_rect.left() - GAP).max(text.left());
            }
            row(&mut contents, "activity-title", text).add(egui::Label::new(self.title).truncate());
        }

        self.cancel.is_some_and(|cancel| {
            let mut rect = bounds;
            rect.min.x = cancel_left;
            let mut button = row(&mut contents, "activity-cancel", rect);
            icons::button_at(
                &mut button,
                Icon::Close,
                cancel.enabled,
                cancel.name,
                cancel.name,
                CANCEL_SLOT.min(rect.height()).min(rect.width()),
            )
            .clicked()
        })
    }
}
