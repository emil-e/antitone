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
pub(super) const LAYER: Display = Display::sample("WB neutral");

fn film_wb_input(
    viewer: &super::viewer::PhotoHandle,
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
            editor.document.view().handle(),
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
    viewer: super::viewer::PhotoHandle,
    reader: super::editing::session::Reader,
    selection: super::adjustment_layers::HeldSelection,
}

impl LayerPick {
    fn new(editor: &Editor) -> Self {
        Self {
            viewer: editor.document.view().handle(),
            reader: editor.document.editing.reader(),
            selection: editor.document.visit.adjustment_layers.hold_selection(),
        }
    }

    fn capture(&self) -> Result<(LayerInput, (SourceId, Target)), String> {
        let photo = self.viewer.id().ok_or("No selected source")?;
        let target = self.selection.target();
        let input = LayerInput::for_target(&self.reader, photo, target)?;
        Ok((input, (photo, target)))
    }
}

pub(super) async fn pick_layer(cx: UiContext<'_, Editor>) {
    let (picker, ui, source, layer, writer, photo_target) = cx.read(|editor| {
        (
            editor.document.visit.picker.clone(),
            editor.context(&cx),
            editor.source_capture(),
            LayerPick::new(editor),
            editor.document.editing.writer(),
            editor.document.view().edit_target(),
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
    match apply_layer_balance(&writer, photo_target, value, target) {
        Ok(()) => ui.status("Wb neutral correction applied"),
        Err(error) => ui.status(error),
    }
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

#[cfg(test)]
pub(super) fn set_layer(
    editor: &mut Editor,
    value: Balance,
    target: (SourceId, Target),
) -> Result<(), String> {
    apply_layer_balance(
        &editor.document.editing.writer(),
        editor.document.view().edit_target(),
        value,
        target,
    )
}

fn apply_layer_balance(
    writer: &Writer,
    photo_target: super::editing::session::PhotoTarget,
    value: Balance,
    (photo, target): (SourceId, Target),
) -> Result<(), String> {
    let Target::Layer(id) = target else {
        return Err("WB pick has no target layer".into());
    };
    let mut edit = writer
        .edit_photo("Calibration pick", photo_target)
        .map_err(|error| format!("Pick rejected: {error}"))?;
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
