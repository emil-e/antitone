use super::*;
use crate::{
    evaluation::{CellRegion, Region, Tiling, Value},
    geometry::SourcePoint,
    image_recipe::ImageRecipe,
    photographic::stages::grading::Grading,
    rendering::{OutputTarget, original_sample_window, preview::PreviewRenderer},
};
use std::sync::Arc;

// An odd side keeps the nominated source cell centred on exact orientations.
const PATCH_SIZE: [u32; 2] = [65; 2];

pub(super) struct Capture {
    pub(super) source: Arc<crate::scan::DevelopedSource>,
    pub(super) recipe: Result<ImageRecipe, String>,
}

async fn read(
    renderer: &PreviewRenderer,
    image: &Value,
    bounds: CellRegion,
) -> Result<Vec<[f32; 4]>, Error> {
    let evaluation = renderer.evaluation().clone();
    let queue = renderer.queue().clone();
    let image = image.clone();
    crate::background::run(move |cancel| {
        let query = evaluation.request(
            image.clone(),
            Region {
                bounds,
                grid: image.domain().grid,
            },
            Tiling { tile: [256, 256] },
        )?;
        let mut output = vec![[0.; 4]; bounds.width as usize * bounds.height as usize];
        evaluation
            .read(
                &queue,
                &query,
                || cancel.is_cancelled(),
                |r, p| {
                    for (row, samples) in p.chunks_exact(r.width as usize).enumerate() {
                        let start = bounds.index([r.x, r.y + row as i32]);
                        output[start..start + samples.len()].copy_from_slice(samples);
                    }
                    Ok(())
                },
            )?
            .ok_or(Error::Cancelled)?;
        Ok(output)
    })
    .await
    .map_err(|_| Error::Gpu("Dust patch worker failed".into()))?
}

pub(super) fn load_visible(
    needed: Vec<(usize, [u32; 2])>,
    phase: Rc<RefCell<Phase>>,
    capture: Arc<Capture>,
    editor: &Editor,
    ui: egui::Context,
    cx: &UiContext<'_, Editor>,
) -> Option<crate::application::Task<()>> {
    let renderer = editor.display.renderer.clone();
    cx.spawn(move |cx| async move {
        let result = async {
            let renderer = renderer.ok_or("Missing display services")?;
            let points = needed.iter().map(|(_, p)| *p).collect();
            let recipe = capture.recipe.as_ref().map_err(Clone::clone)?;
            render(points, &capture.source, recipe, &renderer)
                .await
                .map_err(|e| e.to_string())
        }
        .await;
        cx.update(|_| {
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
            ui.request_repaint();
        });
    })
}

pub(super) async fn render(
    proposals: Vec<[u32; 2]>,
    source: &Arc<crate::scan::DevelopedSource>,
    recipe: &ImageRecipe,
    renderer: &PreviewRenderer,
) -> Result<Vec<Vec<u8>>, Error> {
    let grade = renderer.processed_originals(source, recipe)?;
    let target = OutputTarget::Srgb;
    let mut graphs = std::collections::BTreeMap::new();
    let area = source.area();
    let mut output = Vec::new();
    for [x, y] in proposals {
        if x < area.x || y < area.y || x >= area.right() || y >= area.bottom() {
            return Err(Error::InvalidParameter("dust proposal outside photograph"));
        }
        let region = |radius: u32| {
            let a = x.saturating_sub(radius).max(area.x);
            let b = y.saturating_sub(radius).max(area.y);
            CellRegion::try_from([
                a,
                b,
                (x + radius + 1).min(area.right()) - a,
                (y + radius + 1).min(area.bottom()) - b,
            ])
        };
        let mut luma = read(renderer, &grade, region(12)?)
            .await?
            .into_iter()
            .map(|[r, g, b, _]| 0.27223 * r + 0.67408 * g + 0.05369 * b)
            .collect::<Vec<_>>();
        let mid = luma.len() / 2;
        let median = *luma.select_nth_unstable_by(mid, f32::total_cmp).1;
        // A common gain keeps chromaticity; cap shadow lift so near-black grain does not set the viewing exposure.
        let half_stops = ((0.18 / median.max(1e-6)).log2().clamp(-5., 3.) * 2.).round() as i32;
        if let std::collections::btree_map::Entry::Vacant(slot) = graphs.entry(half_stops) {
            let normalized = Grading::baseline_image(
                grade.clone(),
                crate::processing::FilmBaseline {
                    exposure: f64::from(half_stops) / 2.,
                    ..Default::default()
                },
            )?;
            slot.insert(
                renderer
                    .display_output(normalized, &recipe.treatments, target)
                    .await?,
            );
        }
        let window = original_sample_window(
            graphs[&half_stops].clone(),
            recipe.composition,
            SourcePoint([f64::from(x) + 0.5, f64::from(y) + 0.5]),
            PATCH_SIZE,
        )?;
        let pixels = read(renderer, &window, window.domain().finite()?).await?;
        let mut rgb = Vec::with_capacity(pixels.len() * 3);
        for [r, g, b, _] in pixels {
            for value in [r, g, b] {
                let code = target.encode(f64::from(value).clamp(0., 1.))?;
                rgb.push((255. * code).round() as u8);
            }
        }
        output.push(rgb);
    }
    Ok(output)
}
