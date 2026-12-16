use super::*;
#[cfg(test)]
use crate::photographic::stages::{grading::Grading, interpretation::InputTransform};
use crate::processing::InputSettings;

#[cfg(test)]
pub(super) fn source_stages(
    device: Option<&wgpu::Device>,
    input: impl Into<InputSettings>,
    roll: FilmBaseline,
    source: &Source,
    area: [u32; 4],
) -> Result<(InputTransform, Grading), Error> {
    source_stages_with_matrix(
        device,
        input.into(),
        roll,
        source,
        area,
        glam::DMat3::IDENTITY,
    )
}

#[cfg(test)]
pub(super) fn source_stages_with_matrix(
    device: Option<&wgpu::Device>,
    input: InputSettings,
    roll: FilmBaseline,
    source: &Source,
    area: [u32; 4],
    matrix: glam::DMat3,
) -> Result<(InputTransform, Grading), Error> {
    Ok((
        InputTransform::new(input, matrix)?,
        Grading::new(
            &device.map(wgpu::Device::limits).unwrap_or_default(),
            roll,
            source.grade_snapshot(),
            area.into(),
        )?,
    ))
}

#[cfg(test)]
pub(super) fn recipe_stages(
    recipe: &crate::image_recipe::ImageRecipe,
    limits: &wgpu::Limits,
) -> Result<(InputTransform, Grading), Error> {
    let (input, matrix) = recipe.neutral.processing_transform()?;
    Ok((
        InputTransform::new(input, matrix)?,
        Grading::new(
            limits,
            recipe.baseline,
            recipe.grade.clone(),
            recipe.composition.area(),
        )?,
    ))
}

impl Editor {
    pub(super) fn project_display_issue(&self) -> Option<crate::rendering::preview::DisplayIssue> {
        crate::rendering::preview::PreviewRenderer::display_issue(
            self.source_services
                .as_ref()
                .map(|services| services.display.as_ref()),
            &self.document.project.rendering.luts(),
        )
    }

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
        let recipe = self.positive_recipe(input, self.photo_settings())?;
        let (input, matrix) = recipe.neutral.processing_transform()?;
        crate::photographic::stages::interpretation::InputTransform::new(input, matrix)
    }

    pub(super) fn positive_recipe_for_source(
        &self,
        input: impl Into<InputSettings>,
        source: &Source,
        photo: GradeSettings,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let grade = self.adjustment_layer_snapshot(source, photo)?;
        self.capture_recipe(source, input.into(), grade)
    }

    fn capture_recipe(
        &self,
        source: &Source,
        input: InputSettings,
        grade: GradingSnapshot,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let project = self.document.project_snapshot();
        let interpretation = input.interpretation();
        let facts = self.document.photo_facts(source);
        let binding =
            facts.binding(crate::photo_acquisition::development_request(interpretation).mode)?;
        let active = binding.development().layout.active_area.into();
        source.repairs.require_area(active)?;
        let orientation =
            crate::project::require_orientation(source.orientation, facts.initial_orientation())?;
        let repairs = self
            .dust_recipe_repairs(source)
            .unwrap_or_else(|| source.repairs.repairs().to_vec());
        Ok(crate::image_recipe::ImageRecipe {
            neutral: crate::image_recipe::SourceRecipe {
                binding,
                input: interpretation,
                reference: facts.reference.get().cloned(),
                correction: input.flat_field().map(|correction| correction.map.clone()),
            },
            denoise: input.noise_reduction(),
            baseline: input.film_baseline(),
            grade: grade.with_project_grade(project.grade)?,
            composition: Composition::with_crop(
                active,
                input.scan_orientation(),
                orientation,
                source.crop,
            )?,
            grain: project.rendering.grain,
            grain_seed: source.id.0,
            halation: project.rendering.halation,
            luts: project.rendering.luts(),
            repairs,
        })
    }

    pub(super) fn positive_recipe(
        &self,
        input: impl Into<InputSettings>,
        photo: GradeSettings,
    ) -> Result<crate::image_recipe::ImageRecipe, Error> {
        let id = self
            .document
            .visit
            .current_source
            .ok_or(Error::UnusableSample("no photographic source selected"))?;
        let project = self.document.project_snapshot();
        self.positive_recipe_for_source(input, project.source(id)?, photo)
    }

    #[cfg(test)]
    pub(super) fn prepared_positive_recipe(
        &self,
        input: impl Into<InputSettings>,
        photo: GradeSettings,
    ) -> Result<Arc<crate::image_recipe::ImageRecipe>, Error> {
        let recipe = Arc::new(self.positive_recipe(input, photo)?);
        let limits = self
            .document
            .visit
            .working_view
            .device()
            .map(wgpu::Device::limits)
            .unwrap_or_default();
        recipe_stages(&recipe, &limits)?;
        Ok(recipe)
    }
}

#[cfg(test)]
pub(super) mod tests;
