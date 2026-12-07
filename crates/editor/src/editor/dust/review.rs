use super::*;
use antitone_dust_detection::CALIBRATED_SCORE;
use std::sync::Arc;

mod cells;
mod locations;
mod patches;
#[cfg(target_os = "macos")]
mod strand;
#[cfg(target_os = "macos")]
pub(in crate::editor) use strand::{StrandModels, check_dust_runtime};
#[cfg(any(test, target_os = "macos"))]
mod outline;
type Outline = Vec<Vec<[f64; 2]>>;
mod trial;
#[cfg(not(target_os = "macos"))]
use trial::Finding;
mod tool_ui;
const MIN_SCORE: f64 = cutoff(100.);
const fn cutoff(sensitivity: f64) -> f64 {
    if sensitivity <= 50. {
        CALIBRATED_SCORE + (50. - sensitivity) * 0.04
    } else {
        CALIBRATED_SCORE - (sensitivity - 50.) * 0.09
    }
}
// A strand-admitted member keeps its group visible independently of spot sensitivity.
fn visible_indices(candidates: &[Candidate], sensitivity: f64) -> impl Iterator<Item = usize> + '_ {
    let minimum = cutoff(sensitivity);
    candidates
        .iter()
        .enumerate()
        .filter_map(move |(i, c)| c.spot_score.is_none_or(|s| s >= minimum).then_some(i))
}
#[cfg(test)]
mod tests;

struct Candidate {
    point: [u32; 2],
    spot_score: Option<f64>,
    members: Vec<[u32; 2]>,
    mask: Option<RepairMask>,
    outline: Outline,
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
    task: async_executor::Task<()>,
    thumbnails: Option<async_executor::Task<()>>,
    composition: crate::geometry::Composition,
    inspect: Option<[u32; 2]>,
    selected: Option<[u32; 2]>,
    reveal_selected: bool,
    sensitivity: f64,
    trial: bool,
    outlines: bool,
}
impl Review {
    fn same_frame(&self, editor: &Editor) -> bool {
        editor
            .selected_area()
            .and_then(|area| editor.normal_canvas_composition(area).ok())
            == Some(self.composition)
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
                .map(|(rank, c)| (rank, c.point, c.mask.clone()))
                .collect(),
            _ => return,
        };
        if !selected.is_empty()
            && let Err(e) = self.apply(editor, cx, selected)
        {
            editor.status = e;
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

    pub(super) fn start(editor: &mut Editor, cx: &UiContext<'_, Editor>) -> Result<Self, String> {
        let source = editor
            .document
            .visit
            .current_source
            .ok_or("No selected scan")?;
        let active = editor.selected_area().ok_or("Missing source geometry")?;
        let composition = editor
            .normal_canvas_composition(active)
            .map_err(|error| error.to_string())?;
        let masks = editor
            .dust_repairs(source)
            .into_iter()
            .flat_map(|s| s.repairs())
            .map(|r| r.mask.clone())
            .collect::<Vec<_>>();
        let source_context = editor.capture_source_context()?;
        let services = editor
            .source_services
            .clone()
            .ok_or("Missing display services")?;
        let recipe = editor
            .positive_recipe(
                editor.input(),
                editor.document.project_snapshot().roll,
                editor.photo_settings(),
            )
            .map_err(|e| e.to_string())?;
        let trial = cfg!(target_os = "macos");
        #[cfg(target_os = "macos")]
        let models = editor.strand_models.clone();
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
                    let context = source_context.await?;
                    let developed = context.source.clone();
                    let points: Vec<trial::Finding> = crate::background::run(move |cancel| {
                        #[cfg(target_os = "macos")]
                        {
                            trial::find(&models, &developed, composition, &masks, &cancel)
                        }
                        #[cfg(not(target_os = "macos"))]
                        {
                            Ok::<_, String>(
                                cells::find(&developed, composition, &cancel)?
                                    .into_iter()
                                    .filter(|p| !masks.iter().any(|m| m.contains(p.point)))
                                    .map(|p| Finding {
                                        point: p.point,
                                        spot_score: Some(p.score),
                                        members: vec![p.point],
                                        mask: None,
                                        outline: vec![],
                                    })
                                    .collect(),
                            )
                        }
                    })
                    .await
                    .map_err(|_| "Dust detector worker panicked".to_owned())??;
                    let patches = Arc::new(patches::Capture {
                        context,
                        recipe,
                        services,
                    });
                    Ok::<_, String>((points, patches))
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
                        editor.status = "Dust search cancelled".into();
                        if editor.finding_dust() {
                            editor.end_tool();
                        }
                        return;
                    };
                    let result = response.and_then(|(ps, patches)| {
                        if ps.iter().any(|p| {
                            let [x, y] = p.point;
                            p.spot_score.is_some_and(|s| !s.is_finite())
                                || x < active.x
                                || y < active.y
                                || x >= active.right()
                                || y >= active.bottom()
                        }) {
                            return Err("Invalid detector patch".into());
                        }
                        Ok(Choosing {
                            candidates: ps
                                .into_iter()
                                .map(|p| Candidate {
                                    point: p.point,
                                    spot_score: p.spot_score,
                                    members: p.members,
                                    mask: p.mask,
                                    outline: p.outline,
                                    thumbnail: None,
                                    checked: true,
                                })
                                .collect(),
                            patches,
                        })
                    });
                    match result {
                        Ok(choice) => {
                            *state.borrow_mut() = Phase::Choosing(choice);
                            editor.status = "Review the suggested locations".into();
                        }
                        Err(e) => {
                            *state.borrow_mut() = Phase::Finished(e.clone());
                            editor.status = e;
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
            trial,
            outlines: true,
            inspect: None,
            selected: None,
            reveal_selected: false,
        })
    }

    fn show_candidates(&mut self, ui: &mut egui::Ui, editor: &Editor, cx: &UiContext<'_, Editor>) {
        let mut needed = Vec::new();
        if !self.same_frame(editor) {
            ui.label("Framing changed. Close Find dust and search again.");
            return;
        }
        ui::ToolIdentity {
            icon: ui::icons::Icon::FindDust,
            title: "Find dust",
        }
        .inspector(
            ui,
            |_| (),
            |ui, ()| match &mut *self.phase.borrow_mut() {
                Phase::Finding => {
                    ui.weak("Searching this photograph…");
                }
                Phase::Choosing(Choosing { candidates, .. }) => {
                    ui.small(if cfg!(target_os = "macos") {
                        "Click an outline to select it. Option-click to uncheck."
                    } else {
                        "Click an outline to select it. Alt-click to uncheck."
                    });
                    let help = if self.trial {
                        "Higher sensitivity includes weaker spots. Strand suggestions stay visible."
                    } else {
                        "Higher sensitivity includes weaker suggestions."
                    };
                    ui::ParameterRow::new("dust-sensitivity", "Sensitivity", 0.0..=100.0)
                        .default_value(50.)
                        .step(1.)
                        .decimals(0)
                        .help(help)
                        .show(ui, &mut self.sensitivity);
                    if self.trial {
                        ui.checkbox(&mut self.outlines, "Show location outlines");
                    }
                    let indices: Vec<_> = visible_indices(candidates, self.sensitivity).collect();
                    let visible = indices.len();
                    ui.horizontal(|ui| {
                        ui.label(format!(
                            "{visible} suggestion{}",
                            if visible == 1 { "" } else { "s" }
                        ));
                        if visible > 0 && ui.small_button("Uncheck all").clicked() {
                            for &i in &indices {
                                candidates[i].checked = false;
                            }
                        }
                    });
                    let width = ui.available_width();
                    let cols = ((width / 112.) as usize).clamp(1, visible.max(1));
                    let side = ((width - ui.spacing().item_spacing.x * (cols - 1) as f32)
                        / cols as f32)
                        .floor();
                    for (row, group) in indices.chunks(cols).enumerate() {
                        ui.horizontal_top(|ui| {
                            for (col, &i) in group.iter().enumerate() {
                                let rank = row * cols + col + 1;
                                let candidate = &mut candidates[i];
                                let card = ui.allocate_ui_with_layout(
                                    egui::vec2(side, 0.),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_width(side);
                                        let check =
                                            ui.checkbox(&mut candidate.checked, format!("#{rank}"));
                                        if candidate.members.len() > 1 {
                                            check.on_hover_text(format!(
                                                "{} locations grouped into one repair suggestion.",
                                                candidate.members.len()
                                            ));
                                        }
                                        let Some(Ok(texture)) = &candidate.thumbnail else {
                                            let (rect, response) = ui.allocate_exact_size(
                                                egui::Vec2::splat(side),
                                                egui::Sense::click(),
                                            );
                                            if ui.is_rect_visible(rect) {
                                                if let Some(Err(message)) = &candidate.thumbnail {
                                                    ui.painter().text(
                                                        rect.center(),
                                                        egui::Align2::CENTER_CENTER,
                                                        "Preview unavailable",
                                                        egui::FontId::default(),
                                                        ui.visuals().weak_text_color(),
                                                    );
                                                    response.clone().on_hover_text(message);
                                                } else {
                                                    needed.push((i, candidate.point));
                                                    ui.put(rect, egui::Spinner::new());
                                                }
                                            }
                                            if response.clicked() {
                                                self.inspect = Some(candidate.point);
                                                self.selected = Some(candidate.point);
                                            }
                                            return;
                                        };
                                        let image = egui::Image::new((
                                            texture.id(),
                                            egui::Vec2::splat(side),
                                        ))
                                        .alt_text(format!("Inspect candidate {rank}"));
                                        if ui.add(image.sense(egui::Sense::click())).clicked() {
                                            self.inspect = Some(candidate.point);
                                            self.selected = Some(candidate.point);
                                        }
                                    },
                                );
                                if self.selected == Some(candidate.point) {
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
                }
                Phase::Finished(message) => {
                    ui.label(message.as_str());
                }
            },
        );
        self.request_patches(needed, ui.ctx(), cx);
    }

    fn request_patches(
        &mut self,
        needed: Vec<(usize, [u32; 2])>,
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
        let source = editor
            .document
            .visit
            .current_source
            .ok_or("No selected scan")?;
        let active = editor.selected_area().ok_or("Missing source geometry")?;

        let use_fitted_masks = self.trial;
        let context = editor.capture_source_context()?;
        let recipe = editor
            .positive_recipe(
                editor.input(),
                editor.document.project_snapshot().roll,
                editor.photo_settings(),
            )
            .map_err(|e| e.to_string())?;
        let snapshot = editor
            .document
            .image_recipe(source)
            .map_err(|e| e.to_string())?;
        let services = editor
            .source_services
            .clone()
            .ok_or("Missing repair services")?;
        let state = self.phase.clone();
        let activity = editor.activities.start(
            ActivityOptions::new("Creating dust repairs…")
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
                        let camera = context.source.camera_image().map_err(|e| e.to_string())?;
                        let mut donors = search::prepare(&context, &services, &recipe)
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
                            let compact = if use_fitted_masks {
                                fitted
                            } else {
                                crate::dust_repair::fit_defect_mask(active, p, |[x, y]| {
                                    camera.pixel(x, y).map_or(f32::NAN, |rgb| {
                                        rgb.to_array()
                                            .iter()
                                            .map(|v| v.max(1e-8).ln() as f32)
                                            .sum::<f32>()
                                            / 3.
                                    })
                                })
                            };
                            let Some(mask) = compact else {
                                batch
                                    .notes
                                    .push(format!("#{rank}: no bounded defect shape"));
                                continue;
                            };
                            match donors.find_donor(&mask, None, active, &|| cancel.is_cancelled())
                            {
                                Ok(SearchOutcome::Candidate(offset)) => {
                                    validate_dust_offset(offset, &mask, active)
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
                    .map_err(|_| "Dust repair worker panicked".to_string())?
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
                        editor.status = "Repair creation cancelled; selection kept".into();
                        return;
                    };
                    let outcome = result.and_then(|batch| {
                        let current = editor
                            .document
                            .image_recipe(source)
                            .map_err(|e| e.to_string())?;
                        if editor.document.visit.current_source != Some(source)
                            || current.neutral != snapshot.neutral
                            || current.repairs != snapshot.repairs
                            || current.composition != snapshot.composition
                        {
                            return Err("Scan changed; no repairs created".into());
                        }
                        batch.commit(editor, source)
                    });
                    editor.status = outcome.unwrap_or_else(|e| e);
                    *state.borrow_mut() = Phase::Finished(editor.status.clone());
                    if editor.finding_dust() {
                        editor.end_tool();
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
                .edit_photo("Detected dust repairs")
                .map_err(|e| e.to_string())?;
            tx.update(|project| -> Result<(), Error> {
                let photo = project.source_mut(source)?;
                for (mask, offset) in self.repairs {
                    let id = editor.document.ids.repair(photo)?;
                    photo.repairs.add(crate::dust_repair::Repair {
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
        let mut message = format!("Created {count} dust repairs");
        if !self.notes.is_empty() {
            message.push_str(" · ");
            message.push_str(&self.notes.join("; "));
        }
        Ok(message)
    }
}
