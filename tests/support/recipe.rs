use antitone::{
    Error,
    geometry::SourceRegion,
    image_recipe::ImageRecipe,
    project::{Project, SourceId},
    source::Development,
};

pub(crate) trait RecipeFixture {
    fn fixture_recipe(&self, id: SourceId, area: SourceRegion) -> Result<ImageRecipe, Error>;
}

impl RecipeFixture for Project {
    fn fixture_recipe(&self, id: SourceId, area: SourceRegion) -> Result<ImageRecipe, Error> {
        let basis = Development::synthetic(
            antitone::photo_acquisition::development_request(&self.input).mode,
            [1.; 4],
            [area.x, area.y, area.width, area.height],
            glam::DMat3::IDENTITY.to_cols_array_2d(),
        );
        self.image_recipe(id, basis.into())
    }
}
