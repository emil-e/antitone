use super::*;
use crate::processing::InputSettings;

#[cfg(test)]
pub(super) fn validate_source(
    device: Option<&wgpu::Device>,
    input: impl Into<InputSettings>,
    roll: RollSettings,
    source: &Source,
) -> Result<(), Error> {
    validate_source_with_matrix(
        device,
        input.into(),
        roll,
        source,
        glam::DMat3::from_cols_array_2d(&source.development.camera_to_ap1),
    )
}

#[cfg(test)]
pub(super) fn validate_source_with_matrix(
    device: Option<&wgpu::Device>,
    input: InputSettings,
    roll: RollSettings,
    source: &Source,
    matrix: glam::DMat3,
) -> Result<(), Error> {
    let snapshot = source.grade_snapshot()?;
    if !input.ready() {
        return Ok(());
    }
    crate::photographic::graph::validate_controls(
        &device.map(|device| device.limits()).unwrap_or_default(),
        input,
        roll,
        &snapshot,
        matrix,
        source.development.active_area.into(),
    )
    .map(|_| ())
}

impl Editor {
    #[cfg(test)]
    pub(super) fn neutral_source_signature(
        &self,
        input: &InputSettings,
    ) -> Result<crate::photographic::stages::interpretation::InputTransform, Error> {
        self.document
            .visit
            .canvas
            .ready
            .as_ref()
            .ok_or(Error::InvalidParameter("positive source unavailable"))?;
        let recipe = self.positive_recipe(
            *input,
            self.document.project_snapshot().roll,
            self.photo_settings(),
        )?;
        let (input, matrix) = recipe.neutral.processing_transform()?;
        crate::photographic::stages::interpretation::InputTransform::new(input, matrix)
    }

    pub(super) fn positive_recipe_for_source(
        &self,
        input: impl Into<InputSettings>,
        roll: RollSettings,
        source: &Source,
        photo: AdjustmentLayerSettings,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let grade = self.adjustment_layer_snapshot(source, photo)?;
        self.capture_recipe(source, input.into(), roll, grade)
    }

    fn capture_recipe(
        &self,
        source: &Source,
        input: InputSettings,
        roll: RollSettings,
        grade: AdjustmentLayerSnapshot,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let project = self.document.project_snapshot();
        source
            .repairs
            .validate(source.development.active_area.into())?;
        let repairs = self
            .dust_recipe_repairs(source)
            .unwrap_or_else(|| source.repairs.repairs().to_vec())
            .into_iter()
            .filter(|repair| repair.enabled)
            .collect();
        Ok(crate::image_recipe::ImageRecipe {
            neutral: crate::image_recipe::SourceRecipe {
                source: source.id,
                source_development: self.document.development_for(source, input),
                input: input.interpretation(),
                reference: self.document.exposure_value(source),
                correction: project
                    .active_flat_field()
                    .map(|correction| correction.map.clone()),
            },
            denoise: input.noise_reduction(),
            roll,
            grade,
            composition: Composition::with_crop(
                source.development.active_area.into(),
                project.orientation,
                source.orientation,
                source.crop,
            )?,
            grain: project.rendering.grain,
            halation: project.rendering.halation,
            luts: project.rendering.luts(),
            repairs,
        })
    }

    pub(super) fn positive_recipe(
        &self,
        input: impl Into<InputSettings>,
        roll: RollSettings,
        photo: AdjustmentLayerSettings,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let id = self
            .document
            .visit
            .current_source
            .ok_or(Error::UnusableSample("no photographic source selected"))?;
        let project = self.document.project_snapshot();
        self.positive_recipe_for_source(input, roll, project.source(id)?, photo)
    }

    #[cfg(test)]
    pub(super) fn validated_positive_recipe(
        &self,
        input: impl Into<InputSettings>,
        roll: RollSettings,
        photo: AdjustmentLayerSettings,
    ) -> Result<Arc<crate::image_recipe::ImageRecipe>, Error> {
        let recipe = Arc::new(self.positive_recipe(input, roll, photo)?);
        let limits = self
            .document
            .visit
            .working_view
            .device()
            .map(wgpu::Device::limits)
            .unwrap_or_default();
        crate::rendering::preview::PhotographRequest::Recipe(recipe.clone()).validate(&limits)?;
        Ok(recipe)
    }
}

#[cfg(test)]
pub(super) mod tests;
