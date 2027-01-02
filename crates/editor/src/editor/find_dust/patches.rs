use super::*;
use crate::{
    evaluation::{CellRegion, Demand},
    geometry::SourcePoint,
    image_recipe::ImageRecipe,
    photographic::stages::grading::Grading,
    rendering::{OutputTarget, original_sample_window, preview::PreviewRenderer},
};
use std::sync::Arc;

// An odd side keeps the nominated source cell centred on exact orientations.
const PATCH_SIZE: [u32; 2] = [65; 2];

pub(super) struct Inputs {
    pub(super) source: Arc<crate::source_recipe::LoadedSource>,
    pub(super) recipe: Result<ImageRecipe, String>,
}

async fn read_patches<T: Send + 'static>(
    renderer: &PreviewRenderer,
    demands: Vec<Demand>,
    finish: impl Fn(Vec<[f32; 4]>) -> Result<T, Error> + Send + 'static,
) -> Result<Vec<T>, Error> {
    let evaluation = renderer.evaluation().clone();
    let queue = renderer.queue().clone();
    crate::background::run(move |cancel| {
        let mut patches: Vec<_> = demands
            .iter()
            .map(|demand| {
                let bounds = demand.bounds();
                vec![[0.; 4]; bounds.width as usize * bounds.height as usize]
            })
            .collect();
        evaluation
            .read_many(
                &queue,
                &demands,
                || cancel.is_cancelled(),
                |index, block, pixels| {
                    let bounds = demands[index].bounds();
                    let patch = &mut patches[index];
                    for (row, samples) in pixels.chunks_exact(block.width as usize).enumerate() {
                        let start = bounds.index([block.x, block.y + row as i32]);
                        patch[start..start + samples.len()].copy_from_slice(samples);
                    }
                    Ok(())
                },
            )?
            .ok_or(Error::Cancelled)?;
        patches
            .into_iter()
            .map(|patch| {
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                finish(patch)
            })
            .collect()
    })
    .await
    .map_err(|_| Error::Gpu("Dust patch worker failed".into()))?
}

pub(super) fn load_visible(
    needed: Vec<(usize, [u32; 2])>,
    phase: Rc<RefCell<Phase>>,
    inputs: Arc<Inputs>,
    renderer: Option<Arc<PreviewRenderer>>,
    photo: Photo,
    ui: egui::Context,
    cx: &Context<'_>,
) -> Option<crate::application::Task<()>> {
    cx.spawn(async move |cx| {
        let result = async {
            let renderer = renderer.ok_or("Missing display services")?;
            let points = needed.iter().map(|(_, p)| *p).collect();
            let recipe = inputs.recipe.as_ref().map_err(Clone::clone)?;
            render(points, &inputs.source, recipe, &renderer)
                .await
                .map_err(|e| e.to_string())
        }
        .await;
        if photo.live() {
            if let Phase::Choosing(Choosing { candidates, .. }) = &mut *phase.borrow_mut() {
                match result {
                    Ok(images) => {
                        for ((i, _), rgb) in needed.into_iter().zip(images) {
                            candidates[i].thumbnail = Some(Ok(ui.load_texture(
                                format!("dust patch {i}"),
                                egui::ColorImage::from_rgb(
                                    PATCH_SIZE.map(|side| side as usize),
                                    &rgb,
                                ),
                                egui::TextureOptions::LINEAR,
                            )));
                        }
                    }
                    Err(reason) => {
                        for (i, _) in needed {
                            candidates[i].thumbnail = Some(Err(reason.clone()));
                        }
                    }
                }
            }
            cx.request_repaint();
        }
    })
}

pub(super) async fn render(
    proposals: Vec<[u32; 2]>,
    source: &Arc<crate::source_recipe::LoadedSource>,
    recipe: &ImageRecipe,
    renderer: &PreviewRenderer,
) -> Result<Vec<Vec<u8>>, Error> {
    let graded = renderer.graded_positive(source, recipe)?;
    if proposals.is_empty() {
        return Ok(Vec::new());
    }
    let area = crate::geometry::cell_region(recipe.neutral.source.area())?;
    let mut regions = Vec::with_capacity(proposals.len());
    for &[x, y] in &proposals {
        let site = CellRegion::try_from([x, y, 1, 1])?;
        if !area.contains_region(site) {
            return Err(Error::InvalidParameter("dust proposal outside photograph"));
        }
        regions.push(Demand::region(
            graded.clone(),
            site.expanded([12; 2], Some(area))?,
        )?);
    }
    let exposures = read_patches(renderer, regions, |pixels| {
        let mut luma = pixels
            .into_iter()
            .map(|[r, g, b, _]| 0.27223 * r + 0.67408 * g + 0.05369 * b)
            .collect::<Vec<_>>();
        let mid = luma.len() / 2;
        let median = *luma.select_nth_unstable_by(mid, f32::total_cmp).1;
        // A common gain keeps chromaticity; cap shadow lift so near-black grain does not set the viewing exposure.
        Ok(((0.18 / median.max(1e-6)).log2().clamp(-5., 3.) * 2.).round() as i32)
    })
    .await?;

    let target = OutputTarget::Srgb;
    let mut graphs = std::collections::BTreeMap::new();
    let mut windows = Vec::with_capacity(proposals.len());
    for ([x, y], half_stops) in proposals.into_iter().zip(exposures) {
        if let std::collections::btree_map::Entry::Vacant(slot) = graphs.entry(half_stops) {
            let normalized = Grading::baseline_image(
                graded.clone(),
                crate::processing::FilmBaseline {
                    exposure: f64::from(half_stops) / 2.,
                    ..Default::default()
                },
            )?;
            let scene = renderer
                .preview_scene(normalized, &recipe.treatments)
                .await?;
            slot.insert(renderer.targets()?.get(target).apply(scene)?);
        }
        let window = original_sample_window(
            graphs[&half_stops].clone(),
            recipe.composition,
            SourcePoint([f64::from(x) + 0.5, f64::from(y) + 0.5]),
            PATCH_SIZE,
        )?;
        windows.push(Demand::full(window)?);
    }
    read_patches(renderer, windows, move |pixels| {
        let mut rgb = Vec::with_capacity(pixels.len() * 3);
        for [r, g, b, _] in pixels {
            for value in [r, g, b] {
                let code = target.encode(f64::from(value).clamp(0., 1.))?;
                rgb.push((255. * code).round() as u8);
            }
        }
        Ok(rgb)
    })
    .await
}
