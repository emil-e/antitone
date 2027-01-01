//! A released mask owns its captured edit target, not the interaction that owns its task.
use super::*;

impl Interaction {
    pub(super) fn find_donor(&self, previous: Option<Repair>, mask: RepairMask, cx: &Context<'_>) {
        log::info!(
            pixels = mask.selected_points().count(),
            width = mask.size()[0],
            height = mask.size()[1];
            "repair_stroke_released"
        );
        let source = match self.source.capture() {
            Ok(input) => input,
            Err(error) => {
                cx.status(error);
                return;
            }
        };
        let recipe = match self.photograph() {
            Ok(recipe) => recipe,
            Err(error) => {
                cx.status(error.to_string());
                return;
            }
        };
        if previous.is_none() {
            self.photo.selection.clear(self.photo.id);
        }
        let pending = Rc::new(PendingStroke {
            photo: self.photo.clone(),
            released: std::time::Instant::now(),
            previous,
            neutral: recipe.neutral.clone(),
            mask,
            select: Cell::new(true),
        });
        let gpu = self.gpu.clone();
        let area = self.area;
        let edit = self.edit.clone();
        #[cfg(test)]
        let worker = self.photo.selection.search_worker.borrow().clone();
        let stroke = pending.clone();
        let Some(task) = cx.spawn(async move |cx| {
            let choice = match source.await {
                Ok(context) => {
                    log::info!(
                        seconds = stroke.released.elapsed().as_secs_f64();
                        "repair_source_context_ready"
                    );
                    search(SearchInput {
                        mask: stroke.mask.clone(),
                        previous_offset: stroke.previous.as_ref().map(|repair| repair.offset),
                        recipe,
                        context,
                        gpu,
                        #[cfg(test)]
                        worker,
                    })
                    .await
                }
                Err(error) => Err(error),
            };
            stroke.finish(choice, area, &edit, &cx)
        }) else {
            cx.status_handle()
                .set("Repair not applied: application stopped");
            return;
        };
        let mut searches = self.searches.borrow_mut();
        searches.prune();
        searches.manual_selection();
        searches.tasks.push(PendingSearch {
            stroke: pending,
            task,
        });
    }
}

impl PendingStroke {
    fn finish(
        &self,
        choice: Result<SearchOutcome, String>,
        area: SourceRegion,
        edit: &RefCell<Edit>,
        cx: &Context<'_>,
    ) -> Applied {
        let result = choice.and_then(|outcome| match outcome {
            SearchOutcome::Candidate(offset) => {
                let select = self.select.get() && edit.borrow().mask_draft.is_none();
                validate_offset(offset, &self.mask, area).map_err(|error| error.to_string())?;
                self.accept(offset, select).map(Some)
            }
            SearchOutcome::Impossible => {
                cx.status("Repair skipped: no clean donor found. Try a smaller area.");
                Ok(None)
            }
            SearchOutcome::Cancelled => {
                cx.request_repaint();
                Ok(None)
            }
        });
        match &result {
            Ok(Some(_)) => cx.status("Donor selected"),
            Ok(None) => (),
            Err(error) => cx.status(format!("Repair not applied: {error}")),
        }
        result
    }

    fn accept(&self, offset: [i32; 2], select: bool) -> Result<RepairId, String> {
        let source = self.photo.id;
        let document = self
            .photo
            .writer
            .reader()
            .accepted()
            .map_err(|error| error.to_string())?;
        let current = document
            .image_recipe(source)
            .map_err(|error| error.to_string())?;
        if current.neutral != self.neutral
            || self
                .previous
                .as_ref()
                .is_some_and(|previous| !current.repairs.contains(previous))
        {
            return Err("source or repair changed during donor search".into());
        }
        let target = self.target();
        let label = if target.is_some() {
            "Edit repair mask"
        } else {
            "Add repair"
        };
        let mut transaction = self.photo.edit(label).map_err(|error| error.to_string())?;
        let repair = transaction
            .try_update(|project| -> Result<RepairId, Error> {
                let photo = project.photo_mut(source)?;
                if let Some(target) = target {
                    photo.repairs.set_mask(target, self.mask.clone())?;
                    photo.repairs.set_offset(target, offset)?;
                    Ok(target)
                } else {
                    let id = document.ids.repair(photo)?;
                    photo.repairs.add(Repair {
                        id,
                        origin: RepairOrigin::Manual,
                        mask: self.mask.clone(),
                        offset,
                    })?;
                    Ok(id)
                }
            })
            .map_err(|error| error.to_string())?;
        self.photo
            .writer
            .commit(transaction)
            .map_err(|error| error.to_string())?;
        if select {
            self.photo.selection.set(source, repair);
        }
        log::info!(
            repair = repair.0,
            repairs = current.repairs.len() + usize::from(self.previous.is_none()),
            seconds = self.released.elapsed().as_secs_f64();
            "repair_donor_accepted"
        );
        Ok(repair)
    }
}

pub(super) struct SearchInput {
    pub mask: RepairMask,
    pub previous_offset: Option<[i32; 2]>,
    pub recipe: crate::image_recipe::ImageRecipe,
    pub context: source::Context,
    pub gpu: Option<GpuHandles>,
    #[cfg(test)]
    pub worker: Option<search_testing::Search>,
}

async fn search(input: SearchInput) -> Result<SearchOutcome, String> {
    crate::background::run(move |cancelled| {
        #[cfg(test)]
        let input = {
            let mut input = input;
            if let Some(worker) = input.worker.take() {
                return worker.run(input, cancelled);
            }
            input
        };
        if cancelled.is_cancelled() {
            return Ok(SearchOutcome::Cancelled);
        }
        let gpu = input
            .gpu
            .as_ref()
            .ok_or("Repair image-query services unavailable")?;
        let mut source = input
            .context
            .repair_source(gpu, &input.recipe)
            .map_err(|error| error.to_string())?;
        source
            .find_donor(
                &input.mask,
                input.previous_offset,
                input.recipe.neutral.source.area(),
                &|| cancelled.is_cancelled(),
            )
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Donor search worker panicked".to_owned())?
}
