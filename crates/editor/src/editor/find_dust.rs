//! Candidate review and batch repair for one calibrated negative.
use super::{
    ActivityOptions, Editor, GpuHandles, UiContext, canvas,
    context::Context,
    correction,
    editing::session::Writer,
    source, source_loading, tool, ui,
    viewer::{PhotoHandle, PhotoView},
};
use crate::{
    Error,
    application::Task,
    cancellation::Cancellation,
    geometry::Composition,
    image_recipe::ImageRecipe,
    project::SourceId,
    rendering::preview::PreviewRenderer,
    repair::{RepairMask, RepairOrigin, SearchOutcome, validate_offset},
    viewport::Viewport,
};
use antitone_dust_detection::search::{FindDust, SuggestionGroup};
use std::{cell::RefCell, rc::Rc, sync::Arc};

impl Editor {
    pub(super) fn finding_dust(&self) -> bool {
        self.document.visit.find_dust.is_active()
    }

    pub(super) fn find_dust_supported(&self) -> bool {
        self.document.accepted().project.input.is_negative()
    }

    pub(super) fn can_start_find_dust(&self) -> bool {
        let document = self.document.accepted();
        self.tool_start_available()
            && document.project.input.calibration().is_some()
            && self.document.view().area().is_some()
    }

    fn dust_services(&self) -> Services {
        Services {
            detector: self.dust_search.clone(),
            provider: self.source_provider(),
            renderer: self.display.renderer.clone(),
            gpu: self.gpu.clone(),
            correction: self.document.correction.handle(self.correction_cache()),
        }
    }

    pub(super) fn begin_find_dust(&mut self, cx: &UiContext<'_, Editor>) {
        if !self.can_start_find_dust() {
            return;
        }
        match Review::open(
            self.document.view(),
            self.document.editing.writer(),
            self.dust_services(),
            &self.document.visit.tools.handle(),
            &self.context(cx),
        ) {
            Ok(review) => {
                self.document.visit.find_dust = review.borrow().installation.clone();
                self.enter_tool_view();
            }
            Err(error) => self.status.set(error),
        }
    }
}

struct Services {
    detector: FindDust,
    provider: Option<Arc<dyn source_loading::SourceProvider>>,
    renderer: Option<Arc<PreviewRenderer>>,
    gpu: Option<GpuHandles>,
    correction: correction::Handle,
}

#[derive(Clone)]
struct Photo {
    view: PhotoHandle,
    writer: Writer,
}

impl Photo {
    fn live(&self) -> bool {
        self.view.is_live() && self.writer.reader().accepted().is_ok()
    }

    fn calibrated(&self) -> bool {
        self.writer
            .reader()
            .effective()
            .is_ok_and(|project| project.input.calibration().is_some())
    }
}

mod locations;
mod patches;
#[cfg(test)]
mod standalone;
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
    Failed(String),
    Finding,
    Choosing(Choosing),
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

/// Detection can run on a cold negative even when correction or display preparation fails.
fn detect(
    view: &PhotoView,
    document: &super::Document,
    source: SourceId,
    composition: Composition,
    search: FindDust,
    provider: Option<Arc<dyn source_loading::SourceProvider>>,
) -> Result<impl Future<Output = Result<Choosing, String>> + use<>, String> {
    let native = match view.loaded() {
        Some(ready) => futures_util::future::Either::Left(std::future::ready(Ok(ready.developed))),
        None => {
            let key = document.source_key(source).map_err(|e| e.to_string())?;
            let provider = provider.ok_or("Source services unavailable")?;
            futures_util::future::Either::Right(async move {
                provider
                    .load_source(key, source_loading::Priority::Foreground)
                    .await
                    .map_err(|error| error.to_string())
            })
        }
    };
    let masks = document
        .repairs(source)
        .into_iter()
        .flat_map(|s| s.repairs())
        .map(|r| r.mask.clone())
        .collect::<Vec<_>>();
    // A late patch still depicts the interpretation at the start of review.
    let recipe = view.photograph().map_err(|e| e.to_string());
    Ok(async move {
        let native = native.await?;
        let developed = native.clone();
        let suggestions = crate::background::run(move |cancel| {
            search.find(&developed, composition, &masks, || cancel.is_cancelled())
        })
        .await
        .map_err(|_| "Dust detector worker panicked".to_owned())??;
        Ok::<_, String>(Choosing {
            candidates: suggestions
                .into_iter()
                .map(|suggestion| Candidate {
                    suggestion,
                    thumbnail: None,
                    checked: true,
                })
                .collect(),
            patches: Arc::new(patches::Capture {
                source: native,
                recipe,
            }),
        })
    })
}

async fn cancellable<R>(activity: super::Activity, work: impl Future<Output = R>) -> Option<R> {
    futures_lite::future::or(
        async {
            activity.cancelled().await;
            None
        },
        async { Some(work.await) },
    )
    .await
}

struct Review<T: ?Sized> {
    photo: Photo,
    installation: tool::Installation<T>,
    renderer: Option<Arc<PreviewRenderer>>,
    gpu: Option<GpuHandles>,
    correction: correction::Handle,
    phase: Rc<RefCell<Phase>>,
    task: Option<Task<()>>,
    thumbnails: Option<Task<()>>,
    composition: Composition,
    inspect: Option<[u32; 2]>,
    selected: Option<[u32; 2]>,
    reveal_selected: bool,
    sensitivity: f64,
    outlines: bool,
}

impl<T: ?Sized + tool::Surface> Review<T> {
    fn same_frame(&self) -> bool {
        self.photo.view.composition() == Some(self.composition)
    }

    fn approve(&mut self, cx: &Context<'_>) {
        if !cx.input_available() || !self.same_frame() {
            return;
        }
        let (selected, native) = {
            let phase = self.phase.borrow();
            let Phase::Choosing(choice) = &*phase else {
                return;
            };
            let selected: Vec<_> = checked(&choice.candidates, self.sensitivity)
                .map(|(rank, c)| (rank, c.suggestion.point, c.suggestion.mask.clone()))
                .collect();
            (selected, choice.patches.source.clone())
        };
        if !selected.is_empty()
            && let Err(error) = self.apply(cx, selected, native)
        {
            cx.status(error);
        }
    }

    fn inspect(&mut self, view: &mut Viewport, composition: Composition) {
        if let Some([x, y]) = self.inspect.take()
            && self.composition == composition
        {
            view.inspect_at(composition.source_to_frame(crate::geometry::SourcePoint([
                f64::from(x) + 0.5,
                f64::from(y) + 0.5,
            ])));
        }
    }

    fn open(
        view: &PhotoView,
        writer: Writer,
        services: Services,
        tools: &tool::Tools<T>,
        cx: &Context<'_>,
    ) -> Result<Rc<RefCell<Self>>, String> {
        if !cx.input_available() {
            return Err("Workspace unavailable".into());
        }
        let document = writer.reader().accepted().map_err(|e| e.to_string())?;
        if document.project.input.calibration().is_none() {
            return Err("Find dust requires a calibrated film negative".into());
        }
        let source = view.id().ok_or("No selected scan")?;
        let composition = view.composition().ok_or("Missing source geometry")?;
        let work = detect(
            view,
            &document,
            source,
            composition,
            services.detector,
            services.provider,
        )?;

        let activity = cx
            .activity(ActivityOptions::new("Finding dust…").modal().cancellable(
                "Cancel search",
                "Cancelling search…",
                Cancellation::default(),
            ))
            .ok_or("Application stopped")?;
        let photo = Photo {
            view: view.handle(),
            writer,
        };
        let phase = Rc::new(RefCell::new(Phase::Finding));
        let review = Rc::new(RefCell::new(Self {
            photo: photo.clone(),
            installation: Default::default(),
            renderer: services.renderer,
            gpu: services.gpu,
            correction: services.correction,
            task: None,
            thumbnails: None,
            composition,
            phase: phase.clone(),
            sensitivity: 50.,
            outlines: true,
            inspect: None,
            selected: None,
            reveal_selected: false,
        }));
        let installation = T::install_tool(tools, review.clone()).ok_or("Photo closed")?;
        review.borrow_mut().installation = installation.clone();
        let task = cx.spawn(async move |cx| {
            let response = cancellable(activity, work).await;
            if !installation.is_active() || !photo.live() {
                installation.dismiss();
                return;
            }
            match response {
                None => {
                    installation.dismiss();
                    cx.status("Dust search cancelled");
                }
                Some(Ok(choice)) => {
                    *phase.borrow_mut() = Phase::Choosing(choice);
                    cx.status("Review the suggested locations");
                }
                Some(Err(error)) => {
                    *phase.borrow_mut() = Phase::Failed(error.clone());
                    cx.status(error);
                }
            }
        });
        let Some(task) = task else {
            review.borrow().installation.dismiss();
            return Err("Application stopped".into());
        };
        review.borrow_mut().task = Some(task);
        view.set_source(false);
        Ok(review)
    }

    fn show_candidates(&mut self, body: &mut ui::DrawerBody<'_>, cx: &Context<'_>) {
        let mut needed = Vec::new();
        if !self.same_frame() {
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
            Phase::Failed(_) => {}
        }
        self.request_patches(needed, body.ctx(), cx);
    }

    fn request_patches(
        &mut self,
        needed: Vec<(usize, [u32; 2])>,
        ui: &egui::Context,
        cx: &Context<'_>,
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
                self.renderer.clone(),
                self.photo.clone(),
                ui.clone(),
                cx,
            );
        }
    }

    fn apply(
        &mut self,
        cx: &Context<'_>,
        selected: Vec<(usize, [u32; 2], Option<RepairMask>)>,
        native: Arc<crate::scan::DevelopedSource>,
    ) -> Result<(), String> {
        let photo = self.photo.clone();
        let reader = photo.writer.reader();
        let project = reader.effective().map_err(|e| e.to_string())?;
        if project.input.calibration().is_none() {
            return Err("Measure the film base before creating repairs".into());
        }
        let gpu = self.gpu.clone().ok_or("Missing repair services")?;
        let correction = self.correction.resolve(project.input.flat_field())?;
        let recipe = photo.view.photograph().map_err(|e| e.to_string())?;
        let installation = self.installation.clone();
        let activity = cx
            .activity(
                ActivityOptions::new("Creating repairs…")
                    .modal()
                    .cancellable(
                        "Cancel creation",
                        "Cancelling repairs…",
                        Cancellation::default(),
                    ),
            )
            .ok_or("Application stopped")?;
        let task = cx
            .spawn(async move |cx| {
                let reporter = activity.reporter();
                let work = async {
                    let context = source::Context {
                        source: native,
                        reference: None,
                        correction: correction.acquire().await?.into(),
                    };
                    crate::background::run(move |cancel| -> Result<_, String> {
                        let batch =
                            Batch::find(&context, &gpu, &recipe, selected, reporter, cancel)?;
                        Ok((batch, recipe))
                    })
                    .await
                    .map_err(|_| "Repair worker panicked".to_string())?
                };
                let result = cancellable(activity, work).await;
                if !installation.is_active() || !photo.live() {
                    installation.dismiss();
                    return;
                }
                let Some(result) = result else {
                    cx.status("Repair creation cancelled; selection kept");
                    return;
                };
                let outcome = result.and_then(|(batch, recipe)| batch.commit(&photo, &recipe));
                match outcome {
                    Ok(message) => {
                        installation.dismiss();
                        cx.status(message);
                    }
                    Err(error) => cx.status(format!("Could not create repairs: {error}")),
                }
            })
            .ok_or("Application stopped")?;
        self.task = Some(task);
        Ok(())
    }
}

#[derive(Default)]
struct Batch {
    repairs: Vec<(RepairMask, [i32; 2])>,
    notes: Vec<String>,
}

impl Batch {
    fn find(
        context: &source::Context,
        gpu: &GpuHandles,
        recipe: &ImageRecipe,
        selected: Vec<(usize, [u32; 2], Option<RepairMask>)>,
        reporter: super::activity::Reporter,
        cancel: Cancellation,
    ) -> Result<Self, String> {
        let active = recipe.composition.area();
        let total = selected.len();
        let mut donors = context
            .repair_source(gpu, recipe)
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
            match donors.find_donor(&mask, None, active, &|| cancel.is_cancelled()) {
                Ok(SearchOutcome::Candidate(offset)) => {
                    validate_offset(offset, &mask, active).map_err(|e| e.to_string())?;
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
    }

    fn commit(self, target: &Photo, snapshot: &ImageRecipe) -> Result<String, String> {
        let source = target.view.id().ok_or("No selected scan")?;
        let document = target
            .writer
            .reader()
            .accepted()
            .map_err(|e| e.to_string())?;
        let current = document.image_recipe(source).map_err(|e| e.to_string())?;
        if current.neutral != snapshot.neutral
            || current.repairs != snapshot.repairs
            || current.composition != snapshot.composition
        {
            return Err("Scan changed; no repairs created".into());
        }

        let count = self.repairs.len();
        if count > 0 {
            let mut tx = target
                .writer
                .edit_photo("Create repairs from Find dust", target.view.edit_target())
                .map_err(|e| e.to_string())?;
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
            target.writer.commit(tx).map_err(|e| e.to_string())?;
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
