use super::*;
use crate::cancellation::Cancellation;
use crate::repair::{RepairMask, RepairOrigin, SearchOutcome, validate_offset};
use antitone_dust_detection::search::SuggestionGroup;
use std::{cell::RefCell, rc::Rc, sync::Arc};

impl Editor {
    pub(super) fn finding_dust(&self) -> bool {
        self.document.visit.find_dust.is_active()
    }

    pub(super) fn find_dust_supported(&self) -> bool {
        self.document.accepted().project.input.is_negative()
    }

    pub(super) fn can_start_find_dust(&self) -> bool {
        self.tool_start_available()
            && self.find_dust_supported()
            && self.document.accepted().project.input.ready()
            && self.document.view().area().is_some()
    }

    pub(super) fn begin_find_dust(&mut self, cx: &UiContext<'_, Editor>) {
        if !self.can_start_find_dust() {
            return;
        }
        match Review::start(self, cx) {
            Ok(review) => {
                if self.prepare_tool() {
                    self.document.visit.find_dust = self.document.visit.tools.install(review);
                    self.document.view().set_source(false);
                }
            }
            Err(error) => self.status.set(error),
        }
    }
}

mod locations;
mod patches;
#[cfg(test)]
mod tests;
mod tool_ui;

fn candidate_preview(
    ui: &mut egui::Ui,
    id: egui::Id,
    side: f32,
    rank: usize,
    thumbnail: Option<&Result<egui::TextureHandle, String>>,
) -> egui::Response {
    const UNAVAILABLE: &str = "Preview unavailable";
    let (_, rect) = ui.allocate_space(egui::Vec2::splat(side));
    let response = ui.interact(rect, id, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::Button,
            response.enabled(),
            format!("Inspect candidate {rank}"),
        )
    });

    match thumbnail {
        Some(Ok(texture)) => {
            if ui.is_rect_visible(rect) {
                let uv = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1., 1.));
                ui.painter()
                    .image(texture.id(), rect, uv, egui::Color32::WHITE);
            }
        }
        Some(Err(detail)) => {
            if ui.is_rect_visible(rect) {
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    UNAVAILABLE,
                    egui::FontId::default(),
                    ui.visuals().weak_text_color(),
                );
            }
            ui::ContextualStatus::preview_unavailable(UNAVAILABLE, detail)
                .describe(&response, None);
            return response.on_hover_text(detail);
        }
        None => {
            let diameter = ui.spacing().interact_size.y.min(side);
            egui::Spinner::new().paint_at(
                ui,
                egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(diameter)),
            );
            ui::ContextualStatus::preview_pending().describe(&response, None);
        }
    }
    response
}

fn visible_indices(candidates: &[Candidate], sensitivity: f64) -> impl Iterator<Item = usize> + '_ {
    candidates
        .iter()
        .enumerate()
        .filter_map(move |(i, c)| c.suggestion.visible_at(sensitivity).then_some(i))
}

struct Candidate {
    suggestion: SuggestionGroup,
    thumbnail: Option<Result<egui::TextureHandle, String>>,
    checked: bool,
}

struct Choosing {
    candidates: Vec<Candidate>,
    patches: Arc<patches::Capture>,
}

enum Phase {
    Finished(String),
    Finding,
    Choosing(Choosing),
}

/// The photo tool owns the task, not the document. Dropping the tool or cancelling
/// releases publication rights even while a blocking read or donor search unwinds.
pub(super) struct Review {
    phase: Rc<RefCell<Phase>>,
    task: crate::application::Task<()>,
    thumbnails: Option<crate::application::Task<()>>,
    composition: crate::geometry::Composition,
    inspect: Option<[u32; 2]>,
    selected: Option<[u32; 2]>,
    reveal_selected: bool,
    sensitivity: f64,
    outlines: bool,
}
impl Review {
    fn same_frame(&self, editor: &Editor) -> bool {
        editor.document.view().composition() == Some(self.composition)
    }

    fn checked(
        candidates: &[Candidate],
        sensitivity: f64,
    ) -> impl Iterator<Item = (usize, &Candidate)> {
        visible_indices(candidates, sensitivity)
            .enumerate()
            .filter_map(move |(row, i)| {
                let item = &candidates[i];
                item.checked.then_some((row + 1, item))
            })
    }

    fn approve(&mut self, editor: &mut Editor, cx: &UiContext<'_, Editor>) {
        if editor.interaction_blocked() || !self.same_frame(editor) {
            return;
        }
        let selected: Vec<_> = match &*self.phase.borrow() {
            Phase::Choosing(choice) => Self::checked(&choice.candidates, self.sensitivity)
                .map(|(rank, c)| (rank, c.suggestion.point, c.suggestion.mask.clone()))
                .collect(),
            _ => return,
        };
        if !selected.is_empty()
            && let Err(e) = self.apply(editor, cx, selected)
        {
            editor.status.set(e);
        }
    }
    #[cfg(test)]
    fn active(&self) -> bool {
        !matches!(*self.phase.borrow(), Phase::Finished(_))
    }
    pub(super) fn inspect(
        &mut self,
        view: &mut Viewport,
        composition: crate::geometry::Composition,
    ) {
        if let Some([x, y]) = self.inspect.take()
            && self.composition == composition
        {
            view.inspect_at(composition.source_to_frame(crate::geometry::SourcePoint([
                f64::from(x) + 0.5,
                f64::from(y) + 0.5,
            ])));
        }
    }

    pub(super) fn start(editor: &Editor, cx: &UiContext<'_, Editor>) -> Result<Self, String> {
        if !editor.find_dust_supported() {
            return Err("Find dust is only available for film negatives".into());
        }
        let source = editor.document.view().id().ok_or("No selected scan")?;
        enum NativeSource {
            Acquired(Arc<crate::scan::DevelopedSource>),
            Load {
                key: source_loading::SourceKey,
                provider: Arc<dyn source_loading::SourceProvider>,
            },
        }

        let document = editor.document.accepted();
        let (area, native) = if let Some(ready) = editor.document.view().loaded() {
            (ready.area(), NativeSource::Acquired(ready.developed))
        } else {
            // With no resident lease, the same resolved development supplies the
            // framing grid and the provider's pixel request.
            let key = document.source_key(source).map_err(|e| e.to_string())?;
            let area = key.development().layout.active_area.into();
            let provider = editor
                .source_provider()
                .ok_or("Source services unavailable")?;
            (area, NativeSource::Load { key, provider })
        };
        let composition = editor
            .document
            .view()
            .framing(area)
            .map_err(|error| error.to_string())?;
        let masks = document
            .repairs(source)
            .into_iter()
            .flat_map(|s| s.repairs())
            .map(|r| r.mask.clone())
            .collect::<Vec<_>>();
        // Keep the review's interpretation even if an edit is undone before a patch is drawn.
        let recipe = editor
            .document
            .photograph_for(source)
            .map_err(|e| e.to_string());
        let search = editor.dust_search.clone();
        let phase = Rc::new(RefCell::new(Phase::Finding));
        let state = phase.clone();
        let task = cx
            .spawn(move |cx| async move {
                let activity = cx.read(|editor| {
                    editor.activities.start(
                        ActivityOptions::new("Finding dust…").modal().cancellable(
                            "Cancel search",
                            "Cancelling search…",
                            Cancellation::default(),
                        ),
                    )
                });
                let work = async {
                    let native = match native {
                        NativeSource::Acquired(source) => source,
                        NativeSource::Load { key, provider } => provider
                            .load_source(key, source_loading::Priority::Foreground)
                            .await
                            .map_err(|e| e.to_string())?,
                    };
                    let developed = native.clone();
                    let suggestions = crate::background::run(move |cancel| {
                        search.find(&developed, composition, &masks, || cancel.is_cancelled())
                    })
                    .await
                    .map_err(|_| "Dust detector worker panicked".to_owned())??;
                    Ok::<_, String>((suggestions, native))
                };
                let response = futures_lite::future::or(
                    async {
                        activity.cancelled().await;
                        None
                    },
                    async { Some(work.await) },
                )
                .await;
                drop(activity);
                cx.update(|editor| {
                    let Some(response) = response else {
                        editor.status.set("Dust search cancelled");
                        if editor.finding_dust() {
                            editor.end_tool();
                        }
                        return;
                    };
                    let result = response.map(|(suggestions, source)| Choosing {
                        candidates: suggestions
                            .into_iter()
                            .map(|suggestion| Candidate {
                                suggestion,
                                thumbnail: None,
                                checked: true,
                            })
                            .collect(),
                        patches: Arc::new(patches::Capture { source, recipe }),
                    });
                    match result {
                        Ok(choice) => {
                            *state.borrow_mut() = Phase::Choosing(choice);
                            editor.status.set("Review the suggested locations");
                        }
                        Err(e) => {
                            *state.borrow_mut() = Phase::Finished(e.clone());
                            editor.status.set(e);
                        }
                    }
                });
            })
            .ok_or("Application stopped")?;
        Ok(Self {
            task,
            thumbnails: None,
            composition,
            phase,
            sensitivity: 50.,
            outlines: true,
            inspect: None,
            selected: None,
            reveal_selected: false,
        })
    }

    fn show_candidates(
        &mut self,
        body: &mut ui::DrawerBody<'_>,
        editor: &Editor,
        cx: &UiContext<'_, Editor>,
    ) {
        let mut needed = Vec::new();
        if !self.same_frame(editor) {
            return;
        }
        match &mut *self.phase.borrow_mut() {
            Phase::Finding => {
                body.progress("Searching this photo…");
            }
            Phase::Choosing(Choosing { candidates, .. }) => {
                body.guidance("Select spots to repair.");
                body.controls(|ui| {
                    ui::ParameterRow::new("dust-sensitivity", "Sensitivity", 0.0..=100.0)
                        .default_value(50.)
                        .step(1.)
                        .decimals(0)
                        .help("Raise sensitivity to include fainter spots.")
                        .show(ui, &mut self.sensitivity);
                    ui.checkbox(&mut self.outlines, "Show location outlines");
                });
                let indices: Vec<_> = visible_indices(candidates, self.sensitivity).collect();
                let visible = indices.len();
                let any_checked = indices.iter().any(|&i| candidates[i].checked);
                let count = format!(
                    "{visible} suggestion{}",
                    if visible == 1 { "" } else { "s" }
                );
                if body
                    .status_action(
                        &count,
                        ui::InspectorAction::new("Uncheck all", "Uncheck visible suggestions.")
                            .enabled(any_checked),
                    )
                    .clicked()
                {
                    for &i in &indices {
                        candidates[i].checked = false;
                    }
                }
                body.controls(|ui| {
                    let width = ui.available_width();
                    let cols = ((width / 112.) as usize).clamp(1, visible.max(1));
                    let side = ((width - ui.spacing().item_spacing.x * (cols - 1) as f32)
                        / cols as f32)
                        .floor();
                    let previews = ui.id().with("dust-previews");
                    for (row, group) in indices.chunks(cols).enumerate() {
                        ui.horizontal_top(|ui| {
                            for (col, &i) in group.iter().enumerate() {
                                let rank = row * cols + col + 1;
                                let candidate = &mut candidates[i];
                                let point = candidate.suggestion.point;
                                let card = ui.allocate_ui_with_layout(
                                    egui::vec2(side, 0.),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_width(side);
                                        let check =
                                            ui.checkbox(&mut candidate.checked, format!("#{rank}"));
                                        if candidate.suggestion.members.len() > 1 {
                                            check.on_hover_text(format!(
                                                "{} locations grouped into one repair suggestion.",
                                                candidate.suggestion.members.len()
                                            ));
                                        }
                                        let preview = candidate_preview(
                                            ui,
                                            previews.with(point),
                                            side,
                                            rank,
                                            candidate.thumbnail.as_ref(),
                                        );
                                        if candidate.thumbnail.is_none()
                                            && ui.is_rect_visible(preview.rect)
                                        {
                                            needed.push((i, point));
                                        }
                                        if preview.clicked() {
                                            self.inspect = Some(point);
                                            self.selected = Some(point);
                                        }
                                    },
                                );
                                if self.selected == Some(point) {
                                    ui.painter().rect_stroke(
                                        card.response.rect,
                                        2.,
                                        (2., ui.visuals().selection.stroke.color),
                                        egui::StrokeKind::Inside,
                                    );
                                    if std::mem::take(&mut self.reveal_selected) {
                                        card.response.scroll_to_me(None);
                                    }
                                }
                            }
                        });
                    }
                });
            }
            Phase::Finished(_) => {}
        }
        self.request_patches(needed, editor, body.ctx(), cx);
    }

    fn request_patches(
        &mut self,
        needed: Vec<(usize, [u32; 2])>,
        editor: &Editor,
        ui: &egui::Context,
        cx: &UiContext<'_, Editor>,
    ) {
        if needed.is_empty()
            || self
                .thumbnails
                .as_ref()
                .is_some_and(|task| !task.is_finished())
        {
            return;
        }
        if let Phase::Choosing(choice) = &*self.phase.borrow() {
            self.thumbnails = patches::load_visible(
                needed,
                self.phase.clone(),
                choice.patches.clone(),
                editor,
                ui.clone(),
                cx,
            );
        }
    }

    fn apply(
        &mut self,
        editor: &mut Editor,
        cx: &UiContext<'_, Editor>,
        selected: Vec<(usize, [u32; 2], Option<RepairMask>)>,
    ) -> Result<(), String> {
        let source = editor.document.view().id().ok_or("No selected scan")?;
        let active = editor
            .document
            .view()
            .area()
            .ok_or("Missing source geometry")?;

        if !editor.input().ready() {
            return Err("Measure the film base before creating repairs".into());
        }
        let gpu = editor.gpu.clone().ok_or("Missing repair services")?;
        let context = editor.capture_source_context()?;
        let recipe = editor
            .document
            .photograph_for(source)
            .map_err(|e| e.to_string())?;
        let snapshot = editor
            .document
            .accepted()
            .image_recipe(source)
            .map_err(|e| e.to_string())?;
        let state = self.phase.clone();
        let activity = editor.activities.start(
            ActivityOptions::new("Creating repairs…")
                .modal()
                .cancellable(
                    "Cancel creation",
                    "Cancelling repairs…",
                    Cancellation::default(),
                ),
        );
        let task = cx
            .spawn(move |cx| async move {
                let reporter = activity.reporter();
                let work = async {
                    let context = context.await?;
                    crate::background::run(move |cancel| -> Result<Batch, String> {
                        let total = selected.len();
                        let mut donors = context
                            .repair_source(&gpu, &recipe)
                            .map_err(|e| e.to_string())?;
                        let mut batch = Batch::default();
                        for (index, (rank, p, fitted)) in selected.into_iter().enumerate() {
                            reporter.progress(index, total);
                            if cancel.is_cancelled() {
                                return Err("Cancelled".into());
                            }
                            if batch.repairs.iter().any(|(s, _)| s.contains(p)) {
                                batch.notes.push(format!("#{rank}: already covered"));
                                continue;
                            }
                            let Some(mask) = fitted else {
                                batch
                                    .notes
                                    .push(format!("#{rank}: no bounded defect shape"));
                                continue;
                            };
                            match donors.find_donor(&mask, None, active, &|| cancel.is_cancelled())
                            {
                                Ok(SearchOutcome::Candidate(offset)) => {
                                    validate_offset(offset, &mask, active)
                                        .map_err(|e| e.to_string())?;
                                    batch.repairs.push((mask, offset));
                                }
                                Ok(SearchOutcome::Cancelled) => return Err("Cancelled".into()),
                                Ok(SearchOutcome::Impossible) => {
                                    batch.notes.push(format!("#{rank}: no clean donor"))
                                }
                                Err(e) => batch.notes.push(format!("#{rank}: {e}")),
                            }
                        }
                        Ok(batch)
                    })
                    .await
                    .map_err(|_| "Repair worker panicked".to_string())?
                };
                let result = futures_lite::future::or(
                    async {
                        activity.cancelled().await;
                        None
                    },
                    async { Some(work.await) },
                )
                .await;
                drop(activity);
                cx.update(|editor| {
                    let Some(result) = result else {
                        editor
                            .status
                            .set("Repair creation cancelled; selection kept");
                        return;
                    };
                    let outcome = result.and_then(|batch| {
                        let current = editor
                            .document
                            .accepted()
                            .image_recipe(source)
                            .map_err(|e| e.to_string())?;
                        if editor.document.view().id() != Some(source)
                            || current.neutral != snapshot.neutral
                            || current.repairs != snapshot.repairs
                            || current.composition != snapshot.composition
                        {
                            return Err("Scan changed; no repairs created".into());
                        }
                        batch.commit(editor, source)
                    });
                    match outcome {
                        Ok(message) => {
                            editor.status.set(&message);
                            *state.borrow_mut() = Phase::Finished(message);
                            if editor.finding_dust() {
                                editor.end_tool();
                            }
                        }
                        Err(error) => {
                            editor
                                .status
                                .set(format!("Could not create repairs: {error}"));
                        }
                    }
                });
            })
            .ok_or("Application stopped")?;
        self.task = task;
        Ok(())
    }
}

#[derive(Default)]
struct Batch {
    repairs: Vec<(RepairMask, [i32; 2])>,
    notes: Vec<String>,
}
impl Batch {
    fn commit(self, editor: &mut Editor, source: SourceId) -> Result<String, String> {
        let count = self.repairs.len();
        if count > 0 {
            let mut tx = editor
                .edit_photo("Create repairs from Find dust")
                .map_err(|e| e.to_string())?;
            let document = editor.document.accepted();
            tx.try_update(|project| -> Result<(), Error> {
                let photo = project.source_mut(source)?;
                for (mask, offset) in self.repairs {
                    let id = document.ids.repair(photo)?;
                    photo.repairs.add(crate::repair::Repair {
                        id,
                        origin: RepairOrigin::Detected,
                        mask,
                        offset,
                    })?;
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
            editor.commit_project(tx).map_err(|e| e.to_string())?;
        }
        let mut message = format!(
            "Created {count} repair{}",
            if count == 1 { "" } else { "s" }
        );
        if !self.notes.is_empty() {
            message.push_str(" · ");
            message.push_str(&self.notes.join("; "));
        }
        Ok(message)
    }
}
