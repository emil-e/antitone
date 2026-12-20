#[cfg(test)]
use super::picking;
use super::{
    Balance, Editor, GpuHandles, SourceId, UiContext, adjustment_layers::Target,
    editing::session::Writer, measurement, picking::Display,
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

fn film_wb_input(
    viewer: &super::viewer::Handle,
) -> Result<crate::image_recipe::ImageRecipe, String> {
    let mut recipe = viewer.photograph().map_err(|error| error.to_string())?;
    recipe.baseline.wb = Balance::default();
    Ok(recipe)
}

pub(super) struct LayerInput {
    pub recipe: crate::image_recipe::ImageRecipe,
    pub index: usize,
}

impl LayerInput {
    #[cfg(test)]
    pub fn capture(editor: &Editor) -> Result<Self, String> {
        LayerPick::new(editor).capture().map(|(input, _)| input)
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
    let (picker, ui, viewer, source, writer) = cx.read(|editor| {
        (
            editor.document.visit.picker.clone(),
            editor.context(&cx),
            editor.document.viewer.handle(),
            editor.source_capture(),
            editor.document.editing.writer(),
        )
    });
    let Some((region, captured)) = picker
        .pick(&ui, FILM_BASELINE, move || {
            Ok::<_, String>((source.capture()?, film_wb_input(&viewer)?))
        })
        .await
    else {
        return;
    };
    let (source, input) = match captured {
        Ok(input) => input,
        Err(error) => {
            ui.status(error);
            return;
        }
    };
    let gpu = cx.read(|editor| editor.gpu.clone());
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

struct LayerPick {
    viewer: super::viewer::Handle,
    reader: super::editing::session::Reader,
    selection: super::adjustment_layers::LayerSelection,
}

impl LayerPick {
    fn new(editor: &Editor) -> Self {
        Self {
            viewer: editor.document.viewer.handle(),
            reader: editor.document.editing.reader(),
            selection: editor.document.visit.adjustment_layers.selection(),
        }
    }

    fn capture(&self) -> Result<(LayerInput, (SourceId, Target)), String> {
        let photo = self.viewer.id().ok_or("No selected source")?;
        let accepted = self.reader.accepted().map_err(|error| error.to_string())?;
        let target = self.selection.target(photo, &accepted);
        let input = LayerInput::for_target(&self.reader, photo, target)?;
        Ok((input, (photo, target)))
    }
}

pub(super) async fn pick_layer(cx: UiContext<'_, Editor>) {
    let (picker, ui, source, layer) = cx.read(|editor| {
        (
            editor.document.visit.picker.clone(),
            editor.context(&cx),
            editor.source_capture(),
            LayerPick::new(editor),
        )
    });
    let Some((region, captured)) = picker
        .pick(&ui, LAYER, move || {
            let source = source.capture()?;
            let (input, target) = layer.capture()?;
            Ok::<_, String>((source, input, target))
        })
        .await
    else {
        return;
    };
    let (source, input, target) = match captured {
        Ok(input) => input,
        Err(error) => {
            ui.status(error);
            return;
        }
    };
    let gpu = cx.read(|editor| editor.gpu.clone());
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
    if editor.document.viewer.id() != Some(target.0) {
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
