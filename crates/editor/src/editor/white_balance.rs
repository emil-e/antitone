#[cfg(test)]
use super::Editor;
use super::{
    Balance, GpuHandles, SourceId,
    adjustment_layers::{HeldSelection, Target},
    context::Context,
    editing::session::Writer,
    measurement,
    picking::{Display, Picker},
    source,
    viewer::PhotoHandle,
};
use crate::{
    Error, coverage::Coverage, exposure_reference::ReferenceExposure, grade::GradingSnapshot,
    image_recipe::ImageRecipe, scan::DevelopedSource,
};
#[cfg(test)]
use crate::{
    adjustment_layers::AdjustmentLayer, grade::GradeSettings,
    photographic::stages::flat_field::GpuFlatField, processing::InputSettings,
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
    pub index: usize,
}

impl LayerInput {
    #[cfg(test)]
    pub fn capture(editor: &Editor) -> Result<Self, String> {
        Self::for_target(
            &editor.document.editing.reader(),
            editor.document.view().id().ok_or("No selected source")?,
            editor.document.visit.panel.layers.target(),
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
        Ok(Self { recipe, index })
    }

    #[cfg(test)]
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

/// Dependencies of one white balance pick on a fixed photographic visit.
pub(super) struct WhiteBalance {
    pub picker: Rc<Picker>,
    pub viewer: PhotoHandle,
    pub source: source::Capture,
    pub writer: Writer,
    pub gpu: Option<GpuHandles>,
    #[cfg(test)]
    pub gate: Option<measurement::testing::Gate>,
}

enum Sample {
    Film(ImageRecipe),
    Layer(LayerInput),
}

impl WhiteBalance {
    pub(super) fn start_film(self, cx: &Context<'_>) -> Option<crate::application::Task<()>> {
        let pick = self.picker.pick(cx, FILM_BASELINE);
        cx.spawn(async move |cx| {
            let Some(region) = pick.await else {
                return;
            };
            let input = film_wb_input(&self.viewer).map(Sample::Film);
            let Some(value) = self.measure(&cx, FILM_BASELINE, region, input).await else {
                return;
            };
            match set_film_white_balance(&self.writer, value) {
                Ok(()) => cx.status("Film white balance applied"),
                Err(error) => cx.status(error),
            }
        })
    }

    pub(super) fn start_layer(
        self,
        cx: &Context<'_>,
        selection: HeldSelection,
    ) -> Option<crate::application::Task<()>> {
        let pick = self.picker.pick(cx, LAYER);
        cx.spawn(async move |cx| {
            let Some(region) = pick.await else {
                return;
            };
            let Some(photo) = self.viewer.id() else {
                return;
            };
            let target = selection.target();
            drop(selection);

            let photo_target = self.viewer.edit_target();
            let input =
                LayerInput::for_target(&self.writer.reader(), photo, target).map(Sample::Layer);
            let Some(value) = self.measure(&cx, LAYER, region, input).await else {
                return;
            };
            match apply_layer_balance(&self.writer, photo_target, value, (photo, target)) {
                Ok(()) => cx.status("Wb neutral correction applied"),
                Err(error) => cx.status(error),
            }
        })
    }

    async fn measure(
        &self,
        cx: &Context<'_>,
        display: Display,
        region: Coverage,
        input: Result<Sample, String>,
    ) -> Option<Balance> {
        let value = measurement::run(cx, display.label, async move {
            let input = input?;
            let context = self.source.capture()?.await?;
            let field = context
                .correction
                .gpu()
                .map_err(|error| error.to_string())?;
            let gpu = self.gpu.clone();
            measurement::query(
                #[cfg(test)]
                self.gate.clone(),
                move |cancelled| {
                    let gpu = measurement::query_gpu(gpu.as_ref())?;
                    let source = &context.source;
                    let reference = context.reference.as_ref();
                    let stopped = || cancelled.is_cancelled();
                    match input {
                        Sample::Film(recipe) => {
                            query::baseline(gpu, source, reference, field, region, recipe, &stopped)
                        }
                        Sample::Layer(layer) => {
                            query::layer(gpu, source, reference, field, region, layer, &stopped)
                        }
                    }
                },
            )
            .await
        })
        .await?;
        // Film edits belong to the roll, but the pick belongs to this visit.
        self.viewer.is_live().then_some(value)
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
