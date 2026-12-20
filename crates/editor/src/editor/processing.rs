use super::*;
#[cfg(test)]
use crate::photographic::stages::{grading::Grading, interpretation::InputTransform};
#[cfg(test)]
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
            self.display.renderer.as_deref(),
            &self.document.project_snapshot().rendering.luts(),
        )
    }

    #[cfg(test)]
    pub(super) fn neutral_source_signature(
        &self,
    ) -> Result<crate::photographic::stages::interpretation::InputTransform, Error> {
        self.document
            .visit
            .source
            .ready
            .as_ref()
            .ok_or(Error::InvalidParameter("positive source unavailable"))?;
        let recipe = self.document.photograph()?;
        let (input, matrix) = recipe.neutral.processing_transform()?;
        crate::photographic::stages::interpretation::InputTransform::new(input, matrix)
    }

    #[cfg(test)]
    pub(super) fn prepared_positive_recipe(
        &self,
    ) -> Result<Arc<crate::image_recipe::ImageRecipe>, Error> {
        let recipe = Arc::new(self.document.photograph()?);
        let limits = self
            .document
            .visit
            .preview
            .working
            .device()
            .map(wgpu::Device::limits)
            .unwrap_or_default();
        recipe_stages(&recipe, &limits)?;
        Ok(recipe)
    }
}

#[cfg(test)]
pub(super) mod tests;
