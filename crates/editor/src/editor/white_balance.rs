#[cfg(test)]
use super::Editor;
use super::{
    Balance, GpuHandles, SourceId,
    adjustment_layers::{HeldSelection, Target},
    context::Context,
    editing::{
        ProjectEdit,
        session::{PhotoTarget, Writer},
    },
    measurement,
    picking::{Display, Picker},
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
    pub writer: Writer,
    pub services: measurement::Services,
    #[cfg(test)]
    pub gate: Rc<std::cell::RefCell<Option<measurement::testing::Gate>>>,
}

enum Sample {
    Film(ImageRecipe),
    Layer(LayerInput),
}

impl WhiteBalance {
    fn pick<'s>(
        &self,
        cx: &Context<'s>,
        display: Display,
        target: Option<PhotoTarget>,
    ) -> impl Future<Output = Option<(Coverage, ProjectEdit)>> + use<'s> {
        let writer = self.writer.clone();
        let pick = self.picker.pick_with(cx, display, move |region| {
            (region, writer.begin("Calibration pick", target))
        });
        let cx = cx.clone();
        async move {
            let (region, edit) = pick.await?;
            match edit {
                Ok(edit) => Some((region, edit)),
                Err(error) => {
                    cx.status(error.to_string());
                    None
                }
            }
        }
    }

    pub(super) fn start_film(
        self: Rc<Self>,
        cx: &Context<'_>,
    ) -> Option<crate::application::Task<()>> {
        let pick = self.pick(cx, FILM_BASELINE, None);
        cx.spawn(async move |cx| {
            let Some(patch) = pick.await else {
                return;
            };
            let input = film_wb_input(&self.viewer).map(Sample::Film);
            let Some((value, edit)) = self.measure(&cx, FILM_BASELINE, patch, input).await else {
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
        let pick = self.pick(cx, LAYER, Some(self.viewer.edit_target()));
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
            let Some((value, edit)) = self.measure(&cx, LAYER, patch, input).await else {
                return;
            };
            match apply_layer_balance(&self.writer, edit, value, (photo, target)) {
                Ok(()) => cx.status("Wb neutral correction applied"),
                Err(error) => cx.status(error),
            }
        })
    }

    async fn measure(
        &self,
        cx: &Context<'_>,
        display: Display,
        (region, edit): (Coverage, ProjectEdit),
        input: Result<Sample, String>,
    ) -> Option<(Balance, ProjectEdit)> {
        if !self.writer.owns(&edit) {
            return None;
        }
        #[cfg(test)]
        let gate = self.gate.borrow().clone();
        let value = measurement::run(cx, display.label, async move {
            let input = input?;
            let (source, gpu) = self
                .services
                .inputs(self.viewer.clone(), self.writer.reader());
            let context = source.capture()?.await?;
            let field = context
                .correction
                .gpu()
                .map_err(|error| error.to_string())?;
            measurement::query(
                #[cfg(test)]
                gate,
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
        (self.viewer.is_live() && self.writer.owns(&edit)).then_some((value, edit))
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
