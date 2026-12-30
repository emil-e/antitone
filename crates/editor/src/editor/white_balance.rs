#[cfg(test)]
use super::Editor;
use super::{
    Balance, GpuHandles, SourceId,
    adjustment_layers::{HeldSelection, Target},
    context::Context,
    editing::{ProjectEdit, session::Writer},
    measurement,
    picking::Display,
    viewer::PhotoHandle,
};
use crate::{
    Error, coverage::Coverage, exposure_reference::ReferenceExposure, image_recipe::ImageRecipe,
    scan::CapturedSource,
};
#[cfg(test)]
use crate::{
    adjustment_layers::AdjustmentLayer,
    grade::{GradeSettings, GradingSnapshot},
    photographic::stages::flat_field::GpuFlatField,
    processing::InputSettings,
};
use std::rc::Rc;
#[cfg(test)]
use std::sync::Arc;

mod query;

#[cfg(test)]
mod standalone;
#[cfg(test)]
mod tests;

pub(super) const FILM_BASELINE: Display = Display::sample("Film WB neutral");
pub(super) const LAYER: Display = Display::sample("WB neutral");

fn film_wb_input(viewer: &PhotoHandle) -> Result<ImageRecipe, String> {
    let mut recipe = viewer.photograph().map_err(|error| error.to_string())?;
    recipe.baseline.wb = Balance::default();
    Ok(recipe)
}

pub(super) struct LayerInput {
    pub recipe: ImageRecipe,
}

impl LayerInput {
    fn new(mut recipe: ImageRecipe, index: usize) -> Self {
        recipe.grade = recipe.grade.before_layer(index);
        Self { recipe }
    }

    #[cfg(test)]
    pub fn capture(editor: &Editor) -> Result<Self, String> {
        Self::for_target(
            &editor.document.editing.reader(),
            editor.document.view().id().ok_or("No selected source")?,
            editor.document.viewer.visit.panel.layers.target(),
        )
    }

    fn for_target(
        reader: &super::editing::session::Reader,
        photo: SourceId,
        target: Target,
    ) -> Result<Self, String> {
        let project = reader.effective().map_err(|error| error.to_string())?;
        let source = project.source(photo).map_err(|error| error.to_string())?;
        let recipe = reader
            .photograph(photo)
            .map_err(|error| error.to_string())?;
        let Target::Layer(id) = target else {
            return Err("Select an adjustment layer for WB".into());
        };
        let index = source
            .adjustment_layers
            .as_ref()
            .and_then(|layers| layers.records().iter().position(|record| record.id == id))
            .ok_or("Unknown WB layer")?;
        Ok(Self::new(recipe, index))
    }

    #[cfg(test)]
    pub fn measure(
        self,
        source: &CapturedSource,
        reference: Option<&ReferenceExposure>,
        field: Option<Arc<GpuFlatField>>,
        region: Coverage,
        gpu: &GpuHandles,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Balance, Error> {
        query::layer(gpu, source, reference, field, region, self, cancelled)
    }
}

enum Sample {
    Film(ImageRecipe),
    Layer(LayerInput),
}

impl measurement::Visit {
    pub(super) fn start_film(
        self: Rc<Self>,
        cx: &Context<'_>,
    ) -> Option<crate::application::Task<()>> {
        let pick = self.pick(cx, FILM_BASELINE, "Calibration pick", None);
        cx.spawn(async move |cx| {
            let Some((region, edit)) = pick.await else {
                return;
            };
            if !edit.initial().input.is_colour_negative() {
                cx.status("Film white balance requires a colour negative");
                return;
            }
            let input = film_wb_input(&self.viewer).map(Sample::Film);
            let Some((value, edit)) = self
                .measure_balance(&cx, FILM_BASELINE, (region, edit), input)
                .await
            else {
                return;
            };
            match apply_film_balance(&self.writer, edit, value) {
                Ok(()) => cx.status("Film white balance applied"),
                Err(error) => cx.status(error),
            }
        })
    }

    pub(super) fn start_layer(
        self: Rc<Self>,
        cx: &Context<'_>,
        selection: HeldSelection,
    ) -> Option<crate::application::Task<()>> {
        let pick = self.pick(
            cx,
            LAYER,
            "Calibration pick",
            Some(self.viewer.edit_target()),
        );
        cx.spawn(async move |cx| {
            let Some(patch) = pick.await else {
                return;
            };
            let Some(photo) = self.viewer.id() else {
                return;
            };
            let target = selection.target();
            drop(selection);

            let input =
                LayerInput::for_target(&self.writer.reader(), photo, target).map(Sample::Layer);
            let Some((value, edit)) = self.measure_balance(&cx, LAYER, patch, input).await else {
                return;
            };
            match apply_layer_balance(&self.writer, edit, value, (photo, target)) {
                Ok(()) => cx.status("Wb neutral correction applied"),
                Err(error) => cx.status(error),
            }
        })
    }

    async fn measure_balance(
        &self,
        cx: &Context<'_>,
        display: Display,
        patch: (Coverage, ProjectEdit),
        input: Result<Sample, String>,
    ) -> Option<(Balance, ProjectEdit)> {
        let input = match input {
            Ok(input) => input,
            Err(error) => {
                cx.status(error);
                return None;
            }
        };
        self.measure(cx, display, patch, move |gpu, context, region, stopped| {
            let source = &context.source;
            let reference = context.reference.as_ref();
            let field = context.correction.gpu()?;
            match input {
                Sample::Film(recipe) => {
                    query::baseline(gpu, source, reference, field, region, recipe, stopped)
                }
                Sample::Layer(layer) => {
                    query::layer(gpu, source, reference, field, region, layer, stopped)
                }
            }
        })
        .await
    }
}

#[cfg(test)]
pub(super) fn set_film_white_balance(writer: &Writer, value: Balance) -> Result<(), String> {
    let edit = writer
        .edit("Calibration pick")
        .map_err(|error| error.to_string())?;
    apply_film_balance(writer, edit, value)
}

fn apply_film_balance(
    writer: &Writer,
    mut draft: ProjectEdit,
    value: Balance,
) -> Result<(), String> {
    value
        .validate_film_wb()
        .map_err(|error| format!("Pick rejected: {error}"))?;
    draft
        .try_update(|project| {
            let baseline =
                project
                    .input
                    .film_baseline_mut()
                    .ok_or(crate::Error::InvalidParameter(
                        "Film white balance requires Film input",
                    ))?;
            baseline.wb = value;
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    writer.commit(draft).map_err(|error| error.to_string())
}

#[cfg(test)]
pub(super) fn set_layer(
    editor: &mut Editor,
    value: Balance,
    target: (SourceId, Target),
) -> Result<(), String> {
    let writer = editor.document.editing.writer();
    let edit = writer
        .edit_photo("Calibration pick", editor.document.view().edit_target())
        .map_err(|error| error.to_string())?;
    apply_layer_balance(&writer, edit, value, target)
}

fn apply_layer_balance(
    writer: &Writer,
    mut edit: ProjectEdit,
    value: Balance,
    (photo, target): (SourceId, Target),
) -> Result<(), String> {
    let Target::Layer(id) = target else {
        return Err("WB pick has no target layer".into());
    };
    edit.try_update(|project| {
        project
            .source_mut(photo)?
            .adjustment_layers
            .as_mut()
            .ok_or(Error::InvalidParameter("selected layer is unavailable"))?
            .edit(id, |layer| layer.grade.wb = value)
    })
    .and_then(|()| writer.commit(edit))
    .map_err(|error| format!("Pick rejected: {error}"))
}
