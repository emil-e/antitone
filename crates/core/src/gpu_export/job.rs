//! Render the accepted photographic recipe for file export.
use super::*;
#[cfg(test)]
use crate::dust_repair::Execution;
use crate::photographic::stages::{display_rendering as drt, look::Looks};
use crate::{image_recipe::ImageRecipe, scan::DevelopedSource};

pub(crate) struct Render<'a> {
    plan: Plan,
    display: Option<Display<'a>>,
}

struct Display<'a> {
    looks: &'a Looks,
    targets: Arc<drt::Targets>,
    target: crate::rendering::OutputTarget,
}

impl<'a> Render<'a> {
    pub(crate) fn resolve<E>(
        plan: Plan,
        display: impl FnOnce() -> Result<(&'a Looks, Arc<drt::Targets>), E>,
    ) -> Result<Self, E> {
        let display = match plan.target() {
            RenderTarget::Display(target) => {
                let (looks, targets) = display()?;
                Some(Display {
                    looks,
                    targets,
                    target,
                })
            }
            RenderTarget::SceneLinearAp0 => None,
        };
        Ok(Self { plan, display })
    }
}

async fn calculation(
    renderer: &crate::rendering::preview::PreviewRenderer,
    source: &Arc<DevelopedSource>,
    recipe: &ImageRecipe,
    render: Render<'_>,
) -> Result<Request, Error> {
    use crate::photographic::graph::composition;
    let image = crate::photographic::graph::composition::native_originals(
        renderer.evaluation.device(),
        &renderer.corrections,
        source,
        recipe,
    )?;
    let definition = match render.display {
        Some(Display {
            looks,
            targets,
            target,
        }) => {
            composition::display(
                image,
                &recipe.luts,
                looks,
                targets.get(target),
                composition::Fidelity::RequireAll,
            )
            .await?
        }
        None => image,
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
    source: &Arc<DevelopedSource>,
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
        &renderer.evaluation,
        &renderer.queue,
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
        let render = Render::resolve(plan, || -> Result<_, Error> {
            Ok((renderer.looks.as_ref(), renderer.targets()?))
        })?;
        Ok(Self { renderer, render })
    }

    pub async fn calculation(
        self,
        source: &Arc<DevelopedSource>,
        recipe: &ImageRecipe,
    ) -> Result<Request, Error> {
        calculation(self.renderer, source, recipe, self.render).await
    }

    #[cfg(test)]
    pub fn write(
        self,
        source: &Arc<DevelopedSource>,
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
