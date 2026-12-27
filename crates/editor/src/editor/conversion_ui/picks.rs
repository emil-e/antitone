//! Conversion edits affect the roll, but a measurement belongs to the visit
//! whose pixels were picked. Tasks retain their inputs, not their owner.
use super::negative::calibration::{DMIN, GAMMA, query};
use crate::{
    Error,
    application::Task,
    color::Balance,
    coverage::Coverage,
    editor::{GpuHandles, context::Context, editing::ProjectEdit, measurement::Visit, source},
    processing::{FilmInterpretation, Material},
};
use glam::{DMat3, DVec3};
use std::{cell::RefCell, rc::Rc};

pub(in crate::editor) struct Picks {
    visit: Rc<Visit>,
    pub(in crate::editor) dmin: RefCell<Option<Task<()>>>,
    pub(in crate::editor) gamma: RefCell<Option<Task<()>>>,
    pub(in crate::editor) white_balance: RefCell<Option<Task<()>>>,
}

impl Picks {
    pub(in crate::editor) fn new(visit: Rc<Visit>) -> Rc<Self> {
        Rc::new(Self {
            visit,
            dmin: Default::default(),
            gamma: Default::default(),
            white_balance: Default::default(),
        })
    }

    pub(super) fn start_dmin(&self, cx: &Context<'_>) {
        let visit = self.visit.clone();
        let pick = visit.pick(cx, DMIN, "Calibration pick", None);
        let task = cx.spawn(async move |cx| {
            let Some(patch) = pick.await else {
                return;
            };
            let Some(((value, _), edit)) = visit.measure(&cx, DMIN, patch, reference).await else {
                return;
            };
            match apply_dmin(&visit, edit, value) {
                Ok(()) => cx.status("Dmin measured"),
                Err(error) => cx.status(error.to_string()),
            }
        });
        replace(&self.dmin, task, cx);
    }

    pub(super) fn start_gamma(&self, cx: &Context<'_>) {
        let visit = self.visit.clone();
        let pick = visit.pick(cx, GAMMA, "Set gamma balance from patch", None);
        let task = cx.spawn(async move |cx| {
            let Some((region, edit)) = pick.await else {
                return;
            };
            let Some(negative) = edit.initial().input.negative_input() else {
                cx.status("Measure Dmin before picking gamma balance");
                return;
            };
            let Some(light) = negative.illumination() else {
                cx.status("Gamma balance requires a colour negative");
                return;
            };
            let Some(((patch, matrix), edit)) =
                visit.measure(&cx, GAMMA, (region, edit), reference).await
            else {
                return;
            };
            let result = query::span_balance(patch, negative.calibration, light, matrix)
                .and_then(|balance| apply_gamma_balance(&visit, edit, balance));
            match result {
                Ok(()) => cx.status("Gamma balance set"),
                Err(error) => cx.status(format!("Pick rejected: {error}")),
            }
        });
        replace(&self.gamma, task, cx);
    }

    pub(super) fn start_film(&self, cx: &Context<'_>) {
        replace(&self.white_balance, self.visit.clone().start_film(cx), cx);
    }

    #[cfg(test)]
    pub(super) fn set_dmin(&self, value: DVec3) -> Result<(), Error> {
        let edit = self.visit.writer.edit("Calibration pick")?;
        apply_dmin(&self.visit, edit, value)
    }
}

fn replace(slot: &RefCell<Option<Task<()>>>, task: Option<Task<()>>, cx: &Context<'_>) {
    if task.is_none() {
        cx.status_handle().set("Application stopped");
    }
    slot.replace(task);
}

fn reference(
    gpu: &GpuHandles,
    context: &source::Context,
    region: Coverage,
    cancelled: &dyn Fn() -> bool,
) -> Result<(DVec3, DMat3), Error> {
    let source = &context.source;
    let sample = query::reference(gpu, source, context.correction.gpu()?, region, cancelled)?;
    Ok((sample, source.camera_to_ap1()))
}

fn apply_dmin(visit: &Visit, mut edit: ProjectEdit, value: DVec3) -> Result<(), Error> {
    let was_calibrated = matches!(edit.initial().calibration(), Ok(Some(_)));
    edit.try_update(|project| {
        let Some(FilmInterpretation::Negative { dmin, .. }) =
            project.input.film_interpretation_mut()
        else {
            return Err(Error::InvalidParameter(
                "Film base picks require a negative input",
            ));
        };
        *dmin = Some(value);
        Ok(())
    })?;
    visit.writer.commit(edit)?;
    if !was_calibrated {
        visit.viewer.set_source(false);
    }
    Ok(())
}

fn apply_gamma_balance(
    visit: &Visit,
    mut edit: ProjectEdit,
    balance: Balance,
) -> Result<(), Error> {
    edit.try_update(|project| {
        let Some(FilmInterpretation::Negative {
            material: Material::Colour { gamma_balance },
            ..
        }) = project.input.film_interpretation_mut()
        else {
            return Err(Error::InvalidParameter(
                "Gamma balance requires a colour negative",
            ));
        };
        *gamma_balance = balance;
        Ok(())
    })?;
    visit.writer.commit(edit)
}
