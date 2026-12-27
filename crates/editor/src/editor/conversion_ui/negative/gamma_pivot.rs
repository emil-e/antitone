use super::super::CONTROL_LABEL;
use crate::{
    Error,
    color::Balance,
    coverage::Coverage,
    geometry::SourceRegion,
    processing::{FilmInterpretation, InputInterpretation, Material, NegativeKind},
};
use crate::{
    application::UiContext,
    editor::{
        Editor, GpuHandles,
        editing::{ProjectEdit, session::Writer},
        measurement,
        ui::{self, ControlResponse},
    },
};
use futures_util::{
    FutureExt,
    future::{LocalBoxFuture, Shared},
};
use std::{
    cell::RefCell,
    rc::{Rc, Weak},
    sync::Arc,
};

mod query;
#[cfg(test)]
mod tests;

type Pair = (InputInterpretation, Balance);
type ReferenceWork = Shared<LocalBoxFuture<'static, Result<Arc<query::Evidence>, String>>>;

struct Gesture {
    initial: Pair,
    reference: ReferenceWork,
    work: Rc<RefCell<Work>>,
}

struct Work {
    writer: Writer,
    edit: ProjectEdit,
    pending: Option<Pending>,
}

impl Work {
    fn current(&self) -> bool {
        self.writer.owns(&self.edit)
    }

    fn requested_gamma(&self) -> Option<(f64, Balance)> {
        let pending = self.pending.as_ref()?;
        self.current().then_some(pending.gamma)
    }

    fn solve(
        &mut self,
        candidate: InputInterpretation,
        result: Result<Balance, String>,
    ) -> Result<(), String> {
        self.pending = None;
        self.edit.clear_preview();
        let wb = result?;
        self.edit
            .try_update(|project| {
                let crate::processing::InputSettings::Film {
                    interpretation:
                        FilmInterpretation::Negative {
                            characteristic,
                            material: Material::Colour { gamma_balance },
                            ..
                        },
                    baseline,
                    ..
                } = &mut project.input
                else {
                    return Err(Error::InvalidParameter(
                        "Gamma compensation requires a colour negative",
                    ));
                };
                characteristic.gamma = candidate.gamma();
                *gamma_balance = candidate.gamma_balance();
                baseline.wb = wb;
                Ok(())
            })
            .map_err(|error| error.to_string())
    }
}

/// A held solve belongs to the widget. Only a submitted calculation
/// survives the disappearance of its controls.
#[derive(Default)]
pub(in crate::editor) struct State {
    bypassed: bool,
    active: Weak<RefCell<Work>>,
    submitted: Option<Work>,
    #[cfg(test)]
    pub(in crate::editor) edit_gate: Option<measurement::testing::Gate>,
}

struct Pending {
    gamma: (f64, Balance),
    _task: crate::application::Task<()>,
}

impl Drop for State {
    fn drop(&mut self) {
        // A held widget can outlive the document its solve would update.
        self.cancel_active();
    }
}

impl State {
    pub(in crate::editor) fn requested_gamma(&self) -> Option<(f64, Balance)> {
        if let Some(work) = self.active.upgrade() {
            return work.borrow().requested_gamma();
        }
        self.submitted.as_ref()?.requested_gamma()
    }

    #[cfg(test)]
    pub(in crate::editor) fn calculating(&self) -> bool {
        self.submitted.is_some()
            || self
                .active
                .upgrade()
                .is_some_and(|work| work.borrow().pending.is_some())
    }

    pub(in crate::editor) fn enabled(&self) -> bool {
        !self.bypassed
    }

    fn owns(&self, gesture: &Gesture) -> bool {
        self.active.ptr_eq(&Rc::downgrade(&gesture.work)) && gesture.work.borrow().current()
    }

    fn cancel_active(&mut self) {
        if let Some(work) = std::mem::take(&mut self.active).upgrade() {
            let mut work = work.borrow_mut();
            work.pending = None;
            work.edit.clear_preview();
        }
    }
}

impl Editor {
    fn gamma_pivot_available(&self, input: InputInterpretation) -> bool {
        input.is_colour_negative()
            && self.document.view().id().is_some()
            && input
                .calibration()
                .is_some_and(|calibration| calibration.validate().is_ok())
    }

    pub(super) fn gamma_pivot_tool(&self, input: InputInterpretation) -> ui::SectionTool<'static> {
        let available = self.tool_start_available() && self.gamma_pivot_available(input);
        let enabled = self.document.gamma_pivot.enabled();
        ui::SectionTool {
            icon: ui::icons::Icon::Pin {
                active: available && enabled,
                filled: available && enabled,
            },
            enabled: available,
            name: "Hold midtone colour",
            help: if !available {
                "Select a calibrated negative to hold midtone colour."
            } else if enabled {
                "Turn off Film white-balance compensation for gamma edits."
            } else {
                "Hold this photo’s midtone colour while adjusting gamma."
            },
        }
    }

    pub(in crate::editor) fn toggle_gamma_pivot(&mut self) {
        let state = &mut self.document.gamma_pivot;
        state.bypassed = !state.bypassed;
        state.cancel_active();
        self.status.set(if state.enabled() {
            "Gamma midtone lock on"
        } else {
            "Gamma midtone lock off"
        });
    }

    pub(in crate::editor) fn gamma_control(
        &mut self,
        response: ControlResponse,
        cx: &UiContext<'_, Self>,
        write: impl FnOnce(&mut f64, &mut Balance),
    ) {
        let state = &self.document.gamma_pivot;
        let mut gesture = match self.widgets.take::<Gesture>(response.id) {
            Some(_) if response.cancelled || !response.enabled => return,
            Some(held) if !state.owns(&held) => {
                // Discard the rest of this press, including a changed release.
                if response.active {
                    self.widgets.retain(response.id, held);
                }
                return;
            }
            gesture => gesture,
        };
        let changed = response.changed && response.enabled && !response.cancelled;
        if gesture.is_some()
            || (changed
                && state.enabled()
                && self.gamma_pivot_available(self.input().interpretation()))
        {
            if changed {
                if gesture.is_none() {
                    self.document.gamma_pivot.cancel_active();
                }
                self.propose_gamma(&mut gesture, cx, write);
            }
            if let Some(gesture) = gesture {
                if response.active {
                    self.widgets.retain(response.id, gesture);
                } else {
                    self.release_gamma(gesture);
                }
            }
            return;
        }

        let Some(mut edit) = self.begin_control(response, CONTROL_LABEL) else {
            return;
        };
        match edit.update(|project| {
            if let Some(FilmInterpretation::Negative {
                characteristic,
                material: Material::Colour { gamma_balance },
                ..
            }) = project.input.film_interpretation_mut()
            {
                write(&mut characteristic.gamma, gamma_balance);
            }
        }) {
            Ok(()) => self.commit_control(edit, response),
            Err(error) => self.status.set(format!("Edit rejected: {error}")),
        }
    }

    fn release_gamma(&mut self, gesture: Gesture) {
        let mut work = Rc::into_inner(gesture.work)
            .expect("only the widget owns a held solve")
            .into_inner();
        if work.pending.is_some() {
            // Keep the edit, but don't leave an earlier solution on display after release.
            work.edit.clear_preview();
            self.document.gamma_pivot.submitted = Some(work);
        } else if let Err(error) = work.writer.commit(work.edit) {
            self.status.set(format!("Edit rejected: {error}"));
        }
    }

    fn propose_gamma(
        &mut self,
        held: &mut Option<Gesture>,
        cx: &UiContext<'_, Self>,
        write: impl FnOnce(&mut f64, &mut Balance),
    ) {
        let input = self.input();
        let initial = held.as_ref().map_or_else(
            || {
                let input = &self.document.accepted().project.input;
                (input.interpretation(), input.film_baseline().wb)
            },
            |gesture| gesture.initial,
        );
        let mut candidate = initial.0;
        let InputInterpretation::Negative(negative) = &mut candidate else {
            return;
        };
        let NegativeKind::Colour { gamma_balance, .. } = &mut negative.kind else {
            return;
        };
        write(&mut negative.characteristic.gamma, gamma_balance);
        let gamma = (negative.characteristic.gamma, *gamma_balance);
        if let Some(gesture) = held {
            let mut work = gesture.work.borrow_mut();
            if work.pending.as_ref().is_some_and(|job| job.gamma == gamma) {
                return;
            }
            work.pending = None;
            if candidate == initial.0 {
                // Restore the exact initial pair without losing the captured photo.
                work.edit.clear_preview();
                return;
            }
        }
        if gamma == (input.gamma(), input.gamma_balance()) {
            return;
        }

        let gpu = self.gpu.clone();
        let gesture = match held {
            Some(gesture) => gesture,
            None => {
                let writer = self.document.editing.writer();
                let edit = match writer.edit("Gamma & balance") {
                    Ok(edit) => edit,
                    Err(error) => {
                        self.status.set(format!("Edit rejected: {error}"));
                        return;
                    }
                };
                let reference = match capture_reference(self, initial.0, gpu.clone()) {
                    Ok(reference) => reference,
                    Err(error) => {
                        self.status.set(format!("Edit rejected: {error}"));
                        return;
                    }
                };
                let state = &mut self.document.gamma_pivot;
                state.submitted.take();
                let work = Rc::new(RefCell::new(Work {
                    writer,
                    edit,
                    pending: None,
                }));
                state.active = Rc::downgrade(&work);
                held.insert(Gesture {
                    initial,
                    reference,
                    work,
                })
            }
        };
        let reference = gesture.reference.clone();
        let (starting_input, starting_wb) = initial;
        #[cfg(test)]
        let gate = self.document.gamma_pivot.edit_gate.clone();
        let Some(task) = cx.spawn(move |cx| async move {
            let result = async {
                let captured = reference.await.map_err(|error| {
                    format!("{error}. Turn off Hold midtone colour to edit without compensation")
                })?;
                crate::background::run(move |cancelled| {
                    #[cfg(test)]
                    if let Some(gate) = &gate
                        && !gate.is_after_work()
                    {
                        gate.wait(cancelled.clone()).map_err(Error::Gpu)?;
                    }
                    let gpu = measurement::query_gpu(gpu.as_ref())?;
                    let result = captured.compensate(
                        gpu,
                        starting_input
                            .negative_input()
                            .expect("calibrated gamma gesture"),
                        candidate
                            .negative_input()
                            .expect("calibrated gamma proposal"),
                        starting_wb,
                        &|| cancelled.is_cancelled(),
                    );
                    #[cfg(test)]
                    if let Some(gate) = &gate
                        && gate.is_after_work()
                    {
                        gate.wait(cancelled).map_err(Error::Gpu)?;
                    }
                    result
                })
                .await
                .map_err(|_| "Gamma compensation worker panicked".to_owned())?
                .map_err(|error| error.to_string())
            }
            .await;

            cx.update(|editor| editor.gamma_solved(candidate, result));
        }) else {
            *held = None;
            self.status.set("Application stopped");
            return;
        };
        gesture.work.borrow_mut().pending = Some(Pending {
            gamma: (candidate.gamma(), candidate.gamma_balance()),
            _task: task,
        });
    }

    fn gamma_solved(&mut self, candidate: InputInterpretation, result: Result<Balance, String>) {
        let state = &mut self.document.gamma_pivot;
        let published = if let Some(active) = state.active.upgrade() {
            let mut work = active.borrow_mut();
            if !work.current() {
                work.pending = None;
                return;
            }
            work.solve(candidate, result)
        } else if let Some(mut work) = state.submitted.take() {
            if !work.current() {
                return;
            }
            work.solve(candidate, result).and_then(|()| {
                work.writer
                    .commit(work.edit)
                    .map_err(|error| error.to_string())
            })
        } else {
            return;
        };
        if let Err(error) = published {
            self.status.set(format!("Edit rejected: {error}"));
        }
    }
}

fn capture_reference(
    editor: &Editor,
    input: InputInterpretation,
    gpu: Option<GpuHandles>,
) -> Result<ReferenceWork, String> {
    let coverage = automatic_reference(editor)?;
    let source = editor.capture_source_context()?;
    let negative = input.negative_input().expect("calibrated gamma reference");
    Ok(async move {
        let context = source.await?;
        let field = context
            .correction
            .gpu()
            .map_err(|error| error.to_string())?;
        crate::background::run(move |cancelled| {
            let gpu = measurement::query_gpu(gpu.as_ref())?;
            let active = context.source.area();
            let coverage = coverage.unwrap_or_else(|| inset_reference(active));
            coverage.bounds(active)?;
            let evidence = query::Evidence::capture_midtones(
                gpu,
                &context.source,
                field,
                coverage,
                negative,
                &|| cancelled.is_cancelled(),
            )?;
            Ok::<_, Error>(Arc::new(evidence))
        })
        .await
        .map_err(|_| "Gamma reference worker panicked".to_owned())?
        .map_err(|error| error.to_string())
    }
    .boxed_local()
    .shared())
}

fn automatic_reference(editor: &Editor) -> Result<Option<Coverage>, String> {
    let document = editor.document.accepted();
    let project = &document.project;
    let id = editor.document.view().id().ok_or("No selected photo")?;
    let source = project.source(id).map_err(|error| error.to_string())?;
    if let Some(crop) = source.crop {
        return crop.coverage().map(Some).map_err(|error| error.to_string());
    }
    let spatial = editor.document.spatial.ready();
    if let Some(row) = spatial.source(id)
        && let Some(picture) = row
            .picture_crop()
            .ok()
            .and_then(|crop| crop.coverage().ok())
    {
        let inputs = document.spatial_inputs();
        if spatial.matches_inputs(project, &inputs) {
            return Ok(Some(picture));
        }
    }
    Ok(None)
}

fn inset_reference(active: SourceRegion) -> Coverage {
    // Without picture bounds, avoid the immediate scan border without starting detection.
    let [x, y] = [active.width / 20, active.height / 20];
    Coverage::rectangle(SourceRegion {
        x: active.x + x,
        y: active.y + y,
        width: active.width - 2 * x,
        height: active.height - 2 * y,
    })
}
