use super::{
    Balance, Editor, GpuHandles, SourceId, UiContext,
    adjustment_layers::Target,
    editing::session::Writer,
    measurement,
    picking::{self, Display},
};
use crate::{
    Error, coverage::Coverage, exposure_reference::ReferenceExposure, grade::GradingSnapshot,
    photographic::stages::flat_field::GpuFlatField, scan::DevelopedSource,
};
#[cfg(test)]
use crate::{adjustment_layers::AdjustmentLayer, grade::GradeSettings, processing::InputSettings};
use std::sync::Arc;

mod query;

#[cfg(test)]
mod tests;

pub(super) const FILM_BASELINE: Display = Display::sample("Film WB neutral");
pub(super) const LAYER: Display = Display {
    lock_layer_selection: true,
    ..Display::sample("WB neutral")
};

fn film_wb_input(editor: &Editor) -> Result<crate::image_recipe::ImageRecipe, String> {
    let mut recipe = editor
        .document
        .photograph()
        .map_err(|error| error.to_string())?;
    recipe.baseline.wb = Balance::default();
    Ok(recipe)
}

pub(super) struct LayerInput {
    pub recipe: crate::image_recipe::ImageRecipe,
    pub index: usize,
}

impl LayerInput {
    pub fn capture(editor: &Editor) -> Result<Self, String> {
        let photo =
            editor.document.visit.current_source.ok_or_else(|| {
                Error::UnusableSample("no photographic source selected").to_string()
            })?;
        let project = editor.document.project_snapshot();
        let source = project.source(photo).map_err(|error| error.to_string())?;
        let recipe = editor
            .document
            .photograph_for(photo)
            .map_err(|error| error.to_string())?;
        let Target::Layer(id) = editor.adjustment_layer_target() else {
            return Err("Select an adjustment layer for WB".into());
        };
        let index = source
            .adjustment_layers
            .as_ref()
            .and_then(|layers| layers.records().iter().position(|record| record.id == id))
            .ok_or("Unknown WB layer")?;
        Ok(Self { recipe, index })
    }

    pub fn measure(
        self,
        source: &Arc<DevelopedSource>,
        reference: Option<&ReferenceExposure>,
        field: Option<Arc<GpuFlatField>>,
        region: Coverage,
        gpu: &GpuHandles,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Balance, Error> {
        query::layer(gpu, source, reference, field, region, self, cancelled)
    }
}

pub(super) async fn pick_film_baseline(cx: UiContext<'_, Editor>) {
    let Some((region, captured)) = picking::pick_with(&cx, FILM_BASELINE, |editor| {
        Ok::<_, String>((editor.capture_source_context()?, film_wb_input(editor)?))
    })
    .await
    else {
        return;
    };
    let (source, input) = match captured {
        Ok(input) => input,
        Err(error) => {
            cx.update(|editor| editor.status.set(error));
            return;
        }
    };
    let (ui, gpu, writer) = cx.read(|editor| {
        (
            editor.context(&cx),
            editor.gpu.clone(),
            editor.document.editing.writer(),
        )
    });
    #[cfg(test)]
    let gate = cx.read(|editor| editor.document.visit.measurement_gate.clone());
    let Some(value) = measurement::run(&ui, FILM_BASELINE.label, async move {
        let context = source.await?;
        let field = context
            .correction
            .gpu()
            .map_err(|error| error.to_string())?;
        measurement::query(
            #[cfg(test)]
            gate,
            move |cancelled| {
                let gpu = measurement::query_gpu(gpu.as_ref())?;
                query::baseline(
                    gpu,
                    &context.source,
                    context.reference.as_ref(),
                    field,
                    region,
                    input,
                    &|| cancelled.is_cancelled(),
                )
            },
        )
        .await
    })
    .await
    else {
        return;
    };
    match set_film_white_balance(&writer, value) {
        Ok(()) => ui.status("Film white balance applied"),
        Err(error) => ui.status(error),
    }
}

pub(super) async fn pick_layer(cx: UiContext<'_, Editor>) {
    let Some((region, captured)) = picking::pick_with(&cx, LAYER, |editor| {
        Ok::<_, String>((
            editor.capture_source_context()?,
            LayerInput::capture(editor)?,
            (
                editor
                    .document
                    .visit
                    .current_source
                    .ok_or("No selected source")?,
                editor.adjustment_layer_target(),
            ),
        ))
    })
    .await
    else {
        return;
    };
    let (source, input, target) = match captured {
        Ok(input) => input,
        Err(error) => {
            cx.update(|editor| editor.status.set(error));
            return;
        }
    };
    let (ui, gpu) = cx.read(|editor| (editor.context(&cx), editor.gpu.clone()));
    #[cfg(test)]
    let gate = cx.read(|editor| editor.document.visit.measurement_gate.clone());
    let Some(value) = measurement::run(&ui, LAYER.label, async move {
        let context = source.await?;
        let field = context
            .correction
            .gpu()
            .map_err(|error| error.to_string())?;
        measurement::query(
            #[cfg(test)]
            gate,
            move |cancelled| {
                let gpu = measurement::query_gpu(gpu.as_ref())?;
                input.measure(
                    &context.source,
                    context.reference.as_ref(),
                    field,
                    region,
                    gpu,
                    &|| cancelled.is_cancelled(),
                )
            },
        )
        .await
    })
    .await
    else {
        return;
    };
    cx.update(|editor| {
        if let Err(error) = set_layer(editor, value, target) {
            editor.status.set(error);
        }
    });
}

pub(super) fn set_film_white_balance(writer: &Writer, value: Balance) -> Result<(), String> {
    let mut draft = writer
        .edit("Calibration pick")
        .map_err(|error| error.to_string())?;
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

pub(super) fn set_layer(
    editor: &mut Editor,
    value: Balance,
    target: (SourceId, Target),
) -> Result<(), String> {
    if editor.document.visit.current_source != Some(target.0) {
        return Err("WB pick source is no longer selected".into());
    }
    let Target::Layer(id) = target.1 else {
        return Err("WB pick has no target layer".into());
    };
    editor
        .edit_adjustment_layers_named("Calibration pick", |layers| {
            layers.edit(id, |layer| layer.grade.wb = value)
        })
        .map_err(|error| format!("Pick rejected: {error}"))?;
    editor.status.set("Wb neutral correction applied");
    Ok(())
}
