use crate::editor::editing::ControlScope;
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
        Editor, GpuHandles, measurement,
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
    response: ControlResponse,
    _task: async_executor::Task<()>,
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

    fn gesture(&self, response: ControlResponse) -> Option<&Gesture> {
        self.gesture
            .as_ref()
            .filter(|gesture| gesture.id == response.id)
    }
}

pub(super) fn same_gamma(a: InputInterpretation, b: InputInterpretation) -> bool {
    a.gamma() == b.gamma() && a.gamma_balance() == b.gamma_balance()
}

fn basis_input(mut input: InputInterpretation) -> InputInterpretation {
    if let InputInterpretation::Film(FilmInterpretation::Negative {
        gamma,
        gamma_balance: balance,
        ..
    }) = &mut input
    {
        *gamma = crate::processing::DEFAULT_GAMMA;
        *balance = Balance::default();
    }
    input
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
        if let Some(gesture) = state.gesture.take() {
            self.document.history.finish_control(gesture.id);
        }
        if let Some(pending) = &mut state.pending {
            pending.response.active = false;
        }
        self.status = if state.enabled() {
            "Gamma midtone lock on"
        } else {
            "Gamma midtone lock off"
        }
        .into();
    }

    pub(super) fn gamma_compensation_required(
        &self,
        starting: InputInterpretation,
        proposed: InputInterpretation,
    ) -> bool {
        !same_gamma(starting, proposed)
            && basis_input(starting) == basis_input(proposed)
            && self.gamma_pivot_available(starting)
            && self.document.gamma_pivot.enabled()
    }

    fn gamma_input_pending(&self, response: ControlResponse) -> bool {
        self.document
            .gamma_pivot
            .pending
            .as_ref()
            .is_some_and(|pending| pending.response.id == response.id)
    }

    pub(super) fn prepare_gamma_control(&mut self, response: ControlResponse) -> Option<Pair> {
        self.observe_gamma_control(response);
        if !response.changed && self.gamma_input_pending(response) {
            return None;
        }
        Some(self.gamma_control_initial(response))
    }

    fn observe_gamma_control(&mut self, response: ControlResponse) {
        let state = &mut self.document.gamma_pivot;
        if state.gesture(response).is_some_and(|_| {
            response.started || response.cancelled || (!response.active && !response.changed)
        }) {
            state.gesture = None;
        }
        if let Some(pending) = &mut state.pending
            && pending.response.id == response.id
        {
            if response.cancelled && pending.response.active {
                state.pending = None;
            } else if response.started || !response.active {
                pending.response.active = false;
            }
        }
    }

    fn gamma_control_initial(&self, response: ControlResponse) -> Pair {
        if let Some(gesture) = self.document.gamma_pivot.gesture(response) {
            return gesture.initial;
        }
        let initial = self.control_initial(response, ControlScope::Conversion);
        (
            initial.input.interpretation(),
            initial.input.film_baseline().wb,
        )
    }

    pub(super) fn finish_direct_gamma_control(
        &mut self,
        response: ControlResponse,
        changed: bool,
    ) -> bool {
        let supersedes_proposal = changed || self.gamma_input_pending(response);
        if supersedes_proposal {
            self.document.gamma_pivot.pending = None;
        }
        self.gamma_value_accepted(response);
        supersedes_proposal
    }

    fn gamma_value_accepted(&mut self, response: ControlResponse) {
        let state = &mut self.document.gamma_pivot;
        if !response.active && state.gesture(response).is_some() {
            state.gesture = None;
        }
    }

    pub(super) fn compensate_gamma(
        &mut self,
        initial: Pair,
        candidate: InputInterpretation,
        response: ControlResponse,
        cx: &UiContext<'_, Self>,
    ) {
        let gamma = (candidate.gamma(), candidate.gamma_balance());
        let state = &mut self.document.gamma_pivot;
        let continuing = state.gesture(response).is_some();
        if let Some(pending) = &mut state.pending
            && continuing
            && pending.gamma == gamma
            && pending.response.id == response.id
        {
            pending.response = response;
            if !response.active {
                state.gesture = None;
            }
            return;
        }
        state.pending = None;
        let retained = state
            .gesture
            .take()
            .filter(|gesture| gesture.id == response.id);
        let gpu = self.gpu.clone();
        let reference = match retained
            .map(|gesture| Ok(gesture.reference))
            .unwrap_or_else(|| capture_reference(self, initial.0, gpu.clone()))
        {
            Ok(reference) => reference,
            Err(error) => {
                self.status = format!("Edit rejected: {error}");
                return;
            }
        };
        let (starting_input, starting_wb) = initial;
        if response.active {
            self.document.gamma_pivot.gesture = Some(Gesture {
                id: response.id,
                initial,
                reference: reference.clone(),
            });
        }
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
            cx.update(|editor| {
                let state = &mut editor.document.gamma_pivot;
                let pending = state.pending.take().expect("live gamma proposal");
                let accepted = result.and_then(|wb| {
                    let mut edit = editor
                        .edit_project("Gamma & balance")
                        .map_err(|error| error.to_string())?;
                    edit.update(|project| {
                        let crate::processing::InputSettings::Film {
                            interpretation:
                                FilmInterpretation::Negative {
                                    gamma,
                                    gamma_balance: balance,
                                    ..
                                },
                            baseline,
                            ..
                        } = &mut project.input
                        else {
                            return Err("Gamma compensation requires Film input".to_owned());
                        };
                        *gamma = candidate.gamma();
                        *balance = candidate.gamma_balance();
                        baseline.wb = wb;
                        Ok(())
                    })?;
                    editor.commit_control(edit, pending.response);
                    editor.gamma_value_accepted(pending.response);
                    Ok(())
                });
                if let Err(error) = accepted {
                    editor.status = format!("Edit rejected: {error}");
                    editor.document.history.finish_control(pending.response.id);
                }
            });
        }) else {
            self.status = "Application stopped".into();
            return;
        };
        self.document.gamma_pivot.pending = Some(Pending {
            gamma,
            response,
            _task: task,
        });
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
    let project = &editor.document.state.project;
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
    if let Some((group, row)) = spatial.groups.iter().find_map(|group| {
        let row = group.sources.iter().find(|row| row.input.source == id)?;
        Some((group, row))
    }) && let Some(picture) = row
        .picture_crop()
        .ok()
        .and_then(|crop| crop.coverage().ok())
    {
        let inputs = editor
            .document
            .spatial_inputs_with(&editor.document.initialization);
        if group.sources.iter().all(|row| inputs.contains(&row.input)) {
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
