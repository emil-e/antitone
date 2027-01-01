use antitone::{
    Error,
    capture::CaptureInfo,
    geometry::SourceRegion,
    image_recipe::ImageRecipe,
    project::{PhotoId, Project},
};

pub(crate) trait RecipeFixture {
    fn fixture_recipe(&self, id: PhotoId, area: SourceRegion) -> Result<ImageRecipe, Error>;
}

impl RecipeFixture for Project {
    fn fixture_recipe(&self, id: PhotoId, area: SourceRegion) -> Result<ImageRecipe, Error> {
        let basis = CaptureInfo::synthetic(
            [area.x, area.y, area.width, area.height],
            glam::DMat3::IDENTITY.to_cols_array_2d(),
        );
        let photo = self.photo(id)?;
        let bindings = photo.source.inputs(|_| basis.clone().into());
        let source = antitone::source_recipe::SourceRecipe::from_bindings(bindings)?;
        self.image_recipe_from_source(photo, source, None, None)
    }
}
