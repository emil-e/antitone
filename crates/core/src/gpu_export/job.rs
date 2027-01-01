//! Render the accepted photographic recipe for file export.
use super::*;
use crate::photographic::stages::display_rendering as drt;
#[cfg(test)]
use crate::repair::Execution;
#[cfg(test)]
use crate::scan::LoadedCapture;
use crate::{image_recipe::ImageRecipe, source_recipe::SourcePixels};

pub(crate) struct Render<'a> {
    plan: Plan,
    display: Option<&'a drt::Target>,
}

impl<'a> Render<'a> {
    pub(crate) fn resolve<E>(
        plan: Plan,
        targets: impl FnOnce() -> Result<&'a drt::Targets, E>,
    ) -> Result<Self, E> {
        let display = match plan.target() {
            RenderTarget::Display(target) => Some(targets()?.get(target)),
            RenderTarget::SceneLinearAp0 => None,
        };
        Ok(Self { plan, display })
    }
}

async fn calculation(
    renderer: &crate::rendering::preview::PreviewRenderer,
    source: &impl SourcePixels,
    recipe: &ImageRecipe,
    render: Render<'_>,
) -> Result<Request, Error> {
    let field = renderer
        .corrections()
        .gpu(recipe.neutral.source.correction())?;
    let light = recipe.neutral.source.original(source, field.clone())?;
    let scene = renderer.export_scene(light, field, recipe).await?;
    let definition = match render.display {
        Some(target) => target.apply(scene)?,
        None => scene,
    };
    Ok(Request {
        definition,
        composition: recipe.composition,
        plan: render.plan,
    })
}

#[cfg(test)]
fn write(
    renderer: &crate::rendering::preview::PreviewRenderer,
    source: &Arc<LoadedCapture>,
    recipe: &ImageRecipe,
    render: Render<'_>,
    destination: (&Path, Overwrite),
    execution: &mut Execution<'_>,
    mut check: impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    let mut check = || {
        check()?;
        if (execution.cancelled)() {
            return Err(Error::Cancelled);
        }
        Ok(())
    };
    check()?;
    let request = pollster::block_on(calculation(renderer, source, recipe, render))?;
    super::write_checked(
        renderer.evaluation(),
        renderer.queue(),
        request,
        destination.0,
        destination.1,
        check,
    )
}

/// One export plan with all required display transforms resolved before file work.
pub struct PreparedExport<'a> {
    renderer: &'a crate::rendering::preview::PreviewRenderer,
    render: Render<'a>,
}

impl<'a> PreparedExport<'a> {
    pub fn new(
        renderer: &'a crate::rendering::preview::PreviewRenderer,
        plan: Plan,
    ) -> Result<Self, Error> {
        let render = Render::resolve(plan, || renderer.targets().map(Arc::as_ref))?;
        Ok(Self { renderer, render })
    }

    pub async fn calculation(
        self,
        source: &impl SourcePixels,
        recipe: &ImageRecipe,
    ) -> Result<Request, Error> {
        calculation(self.renderer, source, recipe, self.render).await
    }

    #[cfg(test)]
    pub fn write(
        self,
        source: &Arc<LoadedCapture>,
        recipe: &ImageRecipe,
        destination: (&Path, Overwrite),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), Error> {
        write(
            self.renderer,
            source,
            recipe,
            self.render,
            destination,
            &mut Execution { cancelled },
            || Ok(()),
        )
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
