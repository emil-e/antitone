//! Donor searches compare the unrepaired photograph, including when a batch already has results.
use super::*;

pub(super) fn prepare<'a>(
    context: &source::Context,
    services: &'a source::Services,
    recipe: &crate::image_recipe::ImageRecipe,
) -> Result<crate::dust_repair::image_source::Source<'a>, Error> {
    let developed = &context.source;
    let recipe =
        crate::photo_preparation::native_recipe(developed, context.reference.as_ref(), recipe)?;
    crate::dust_repair::image_source::Source::from_recipe(
        context.correction.gpu()?,
        &services.evaluation,
        &services.queue,
        developed,
        &recipe,
    )
}

pub(super) struct SearchInput {
    pub support: SupportMask,
    pub previous_offset: Option<[i32; 2]>,
    pub recipe: crate::image_recipe::ImageRecipe,
    pub context: source::Context,
    pub services: Option<source::Services>,
    #[cfg(test)]
    pub worker: Option<search_testing::Search>,
}

pub(super) async fn stroke(input: SearchInput) -> Result<SearchOutcome, String> {
    crate::background::run(move |cancelled| {
        #[cfg(test)]
        let input = {
            let mut input = input;
            if let Some(worker) = input.worker.take() {
                return worker.run(input, cancelled);
            }
            input
        };
        if cancelled.is_cancelled() {
            return Ok(SearchOutcome::Cancelled);
        }
        let services = input
            .services
            .as_ref()
            .ok_or("Repair image-query services unavailable")?;
        let mut source =
            prepare(&input.context, services, &input.recipe).map_err(|error| error.to_string())?;
        source
            .find_donor(
                &input.support,
                input.previous_offset,
                input.context.source.area(),
                &|| cancelled.is_cancelled(),
            )
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Dust search worker panicked".to_owned())?
}
