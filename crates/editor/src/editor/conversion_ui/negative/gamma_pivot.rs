use super::super::CONTROL_SCOPE;
use crate::{
    Error,
    color::Balance,
    coverage::Coverage,
    geometry::SourceRegion,
    processing::{FilmInterpretation, InputInterpretation},
};
use crate::{
    application::UiContext,
    editor::{
        Editor, GpuHandles,
        editing::ProjectEdit,
        measurement,
        ui::{self, ControlResponse},
    },
};
use futures_util::{
    FutureExt,
    future::{LocalBoxFuture, Shared},
};
use std::sync::Arc;

mod query;
#[cfg(test)]
mod tests;

struct Reference {
    camera_to_ap1: glam::DMat3,
    evidence: query::Evidence,
}

type Pair = (InputInterpretation, Balance);
type ReferenceWork = Shared<LocalBoxFuture<'static, Result<Arc<Reference>, String>>>;

struct Gesture {
    id: egui::Id,
    initial: Pair,
    reference: ReferenceWork,
    preview: Option<ProjectEdit>,
    seen: bool,
}

/// The roll owns the toggle and in-flight edit; reference work belongs to one gesture.
#[derive(Default)]
pub(in crate::editor) struct State {
    bypassed: bool,
    gesture: Option<Gesture>,
    pending: Option<Pending>,
    #[cfg(test)]
    pub(in crate::editor) edit_gate: Option<measurement::testing::Gate>,
}

struct Pending {
    gamma: (f64, Balance),
    _task: crate::application::Task<()>,
}

impl State {
    pub(in crate::editor) fn retire_gesture(&mut self) {
        self.gesture = None;
        self.pending = None;
    }

    pub(in crate::editor) fn requested_gamma(&self) -> Option<(f64, Balance)> {
        self.pending.as_ref().map(|pending| pending.gamma)
    }

    #[cfg(test)]
    pub(in crate::editor) fn calculating(&self) -> bool {
        self.pending.is_some()
    }

    pub(in crate::editor) fn enabled(&self) -> bool {
        !self.bypassed
    }

    fn cancel_active(&mut self) {
        if self.gesture.is_some() {
            self.retire_gesture();
        }
    }
}

impl Editor {
    fn gamma_pivot_available(&self, input: InputInterpretation) -> bool {
        self.document.visit.current_source.is_some()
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

    pub(in crate::editor) fn begin_gamma_pass(&mut self, interrupted: bool) {
        let state = &mut self.document.gamma_pivot;
        if interrupted {
            state.cancel_active();
        } else if let Some(gesture) = &mut state.gesture {
            gesture.seen = false;
        }
    }

    pub(in crate::editor) fn end_gamma_pass(&mut self, released: bool) {
        // A release can hide the inspector in the same pass, e.g. entering fullscreen.
        if self
            .document
            .gamma_pivot
            .gesture
            .as_ref()
            .is_some_and(|gesture| !gesture.seen)
        {
            if released {
                self.release_gamma();
            } else {
                self.document.gamma_pivot.cancel_active();
            }
        }
    }

    fn release_gamma(&mut self) {
        let state = &mut self.document.gamma_pivot;
        let Some(gesture) = state.gesture.take() else {
            return;
        };
        // A newer solve owns the release. Its completion will apply just the
        // gamma/WB pair to the then-current project, without reserving the edit.
        if state.pending.is_none()
            && let Some(edit) = gesture.preview
            && let Err(error) = self.commit_project(edit)
        {
            self.status.set(format!("Edit rejected: {error}"));
        }
    }

    pub(in crate::editor) fn gamma_control(
        &mut self,
        response: ControlResponse,
        cx: &UiContext<'_, Self>,
        write: impl FnOnce(&mut f64, &mut Balance),
    ) {
        let state = &mut self.document.gamma_pivot;
        if let Some(gesture) = &mut state.gesture
            && gesture.id == response.id
        {
            if response.cancelled || !response.enabled {
                state.retire_gesture();
                return;
            }
            gesture.seen = true;
            if response.changed {
                self.propose_gamma(response.id, cx, write);
            }
            if !response.active {
                self.release_gamma();
            }
            return;
        }

        if response.changed && response.enabled && !response.cancelled {
            state.cancel_active();
            if state.enabled() && self.gamma_pivot_available(self.input().interpretation()) {
                self.propose_gamma(response.id, cx, write);
                if !response.active {
                    self.release_gamma();
                }
                return;
            }
        }

        let Some(mut edit) = self.begin_control(response, CONTROL_SCOPE) else {
            return;
        };
        self.document.gamma_pivot.retire_gesture();
        match edit.update(|project| {
            if let Some(FilmInterpretation::Negative {
                gamma,
                gamma_balance,
                ..
            }) = project.input.film_interpretation_mut()
            {
                write(gamma, gamma_balance);
            }
        }) {
            Ok(()) => self.commit_control(edit, response),
            Err(error) => self.status.set(format!("Edit rejected: {error}")),
        }
    }

    fn propose_gamma(
        &mut self,
        id: egui::Id,
        cx: &UiContext<'_, Self>,
        write: impl FnOnce(&mut f64, &mut Balance),
    ) {
        let input = self.input();
        let state = &mut self.document.gamma_pivot;
        let initial = state
            .gesture
            .as_ref()
            .map(|gesture| gesture.initial)
            .unwrap_or((input.interpretation(), input.film_baseline().wb));
        let mut candidate = initial.0;
        let InputInterpretation::Film(FilmInterpretation::Negative {
            gamma,
            gamma_balance,
            ..
        }) = &mut candidate
        else {
            return;
        };
        write(gamma, gamma_balance);
        let gamma = (*gamma, *gamma_balance);
        if state.gesture.is_some() && state.requested_gamma() == Some(gamma) {
            return;
        }
        state.pending = None;
        if candidate == initial.0 {
            // Dropping the preview restores the exact original pair, including
            // any manually authored baseline. Keep the gesture's captured photo.
            if let Some(gesture) = &mut state.gesture {
                gesture.preview = None;
            }
        } else if gamma != (input.gamma(), input.gamma_balance()) {
            self.compensate_gamma(initial, candidate, id, cx);
        }
    }

    fn compensate_gamma(
        &mut self,
        initial: Pair,
        candidate: InputInterpretation,
        id: egui::Id,
        cx: &UiContext<'_, Self>,
    ) {
        let gpu = self.gpu.clone();

        let reference = match &self.document.gamma_pivot.gesture {
            Some(gesture) => gesture.reference.clone(),
            None => {
                let reference = match capture_reference(self, initial.0, gpu.clone()) {
                    Ok(reference) => reference,
                    Err(error) => {
                        self.status.set(format!("Edit rejected: {error}"));
                        return;
                    }
                };
                self.document.gamma_pivot.gesture = Some(Gesture {
                    id,
                    initial,
                    reference: reference.clone(),
                    preview: None,
                    seen: true,
                });
                reference
            }
        };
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
                    let result = captured.evidence.compensate(
                        gpu,
                        starting_input
                            .negative_input()
                            .expect("calibrated gamma gesture"),
                        candidate
                            .negative_input()
                            .expect("calibrated gamma proposal"),
                        captured.camera_to_ap1,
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
            self.document.gamma_pivot.retire_gesture();
            self.status.set("Application stopped");
            return;
        };
        self.document.gamma_pivot.pending = Some(Pending {
            gamma: (candidate.gamma(), candidate.gamma_balance()),
            _task: task,
        });
    }

    fn gamma_solved(&mut self, candidate: InputInterpretation, result: Result<Balance, String>) {
        let state = &mut self.document.gamma_pivot;
        state.pending = None;
        let preview = state
            .gesture
            .as_mut()
            .and_then(|gesture| gesture.preview.take());
        let published = result.and_then(|wb| {
            let mut edit = match preview {
                Some(edit) => edit,
                None => self
                    .edit_project("Gamma & balance")
                    .map_err(|error| error.to_string())?,
            };
            edit.try_update(|project| {
                let crate::processing::InputSettings::Film {
                    interpretation:
                        FilmInterpretation::Negative {
                            gamma,
                            gamma_balance,
                            ..
                        },
                    baseline,
                    ..
                } = &mut project.input
                else {
                    return Err(Error::InvalidParameter(
                        "Gamma compensation requires Film input",
                    ));
                };
                *gamma = candidate.gamma();
                *gamma_balance = candidate.gamma_balance();
                baseline.wb = wb;
                Ok(())
            })
            .map_err(|error| error.to_string())?;
            if let Some(gesture) = &mut self.document.gamma_pivot.gesture {
                gesture.preview = Some(edit);
            } else {
                self.commit_project(edit)
                    .map_err(|error| error.to_string())?;
            }
            Ok(())
        });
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
            Ok::<_, Error>(Arc::new(Reference {
                camera_to_ap1: context.source.camera_to_ap1(),
                evidence,
            }))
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
    let id = editor
        .document
        .visit
        .current_source
        .ok_or("No selected photo")?;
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
