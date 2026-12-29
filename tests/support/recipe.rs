use antitone::{
    Error,
    geometry::SourceRegion,
    image_recipe::ImageRecipe,
    project::{Project, SourceId},
    source::SourceInfo,
};

pub(crate) trait RecipeFixture {
    fn fixture_recipe(&self, id: SourceId, area: SourceRegion) -> Result<ImageRecipe, Error>;
}

impl RecipeFixture for Project {
    fn fixture_recipe(&self, id: SourceId, area: SourceRegion) -> Result<ImageRecipe, Error> {
        let basis = SourceInfo::synthetic(
            [area.x, area.y, area.width, area.height],
            glam::DMat3::IDENTITY.to_cols_array_2d(),
        );
        self.image_recipe(id, basis.into())
    }
}
