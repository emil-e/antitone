use antitone::{
    Error,
    geometry::SourceRegion,
    image_recipe::ImageRecipe,
    project::{Project, SourceId},
    source::{Development, DevelopmentWhiteBalance},
};

pub(crate) trait RecipeFixture {
    fn fixture_recipe(&self, id: SourceId, area: SourceRegion) -> Result<ImageRecipe, Error>;
}

impl RecipeFixture for Project {
    fn fixture_recipe(&self, id: SourceId, area: SourceRegion) -> Result<ImageRecipe, Error> {
        let basis = Development::synthetic(
            DevelopmentWhiteBalance::for_input(&self.input),
            [1.; 4],
            [area.x, area.y, area.width, area.height],
            glam::DMat3::IDENTITY.to_cols_array_2d(),
        );
        self.image_recipe(id, basis.into())
    }
}
