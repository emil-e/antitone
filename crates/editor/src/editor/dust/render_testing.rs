//! Observe accepted repair instructions and read their original-grid GPU output.
use super::*;
use crate::{
    adjustment_layers::AdjustmentLayerSnapshot,
    evaluation::{CellRegion, Region, Tiling},
    image_recipe::ImageRecipe,
    photographic::{
        graph::original_image,
        stages::{flat_field::GpuFlatField, grading::Grading, interpretation::InputTransform},
    },
    scan::DevelopedSource,
};

pub(super) fn repaired_pixels(
    source: &Arc<DevelopedSource>,
    recipe: &ImageRecipe,
    repair: &Repair,
    correction: Option<Arc<GpuFlatField>>,
    services: &source::Services,
) -> Vec<([u32; 2], [f32; 3])> {
    let context = &services.evaluation;
    let queue = &services.queue;
    let probe = crate::dust_repair::image_source::Source::from_recipe(
        correction.clone(),
        context,
        queue,
        source,
        recipe,
    )
    .unwrap();
    assert_eq!(
        probe.repair_succeeded(repair, &|| false).unwrap(),
        Some(true)
    );

    // Identity Roll and no layers leave the composed repair in ungraded AP1.
    let limits = context.device().limits();
    let (input, matrix) = recipe.neutral.processing_transform().unwrap();
    let image = original_image(
        &limits,
        crate::acquisition::camera::camera_source(source).unwrap(),
        correction,
        InputTransform::new(input, matrix).unwrap(),
        Grading::new(
            &limits,
            Default::default(),
            AdjustmentLayerSnapshot::new(Vec::new()).unwrap(),
            source.area(),
        )
        .unwrap(),
        std::slice::from_ref(repair),
    )
    .unwrap();

    let [x, y] = repair.support.origin();
    let [width, height] = repair.support.size();
    let bounds = CellRegion::try_from([x, y, width, height]).unwrap();
    let query = context
        .request(
            image.clone(),
            Region {
                bounds,
                grid: image.domain().grid,
            },
            Tiling { tile: [512, 128] },
        )
        .unwrap();
    let mut values = vec![[f32::NAN; 3]; width as usize * height as usize];
    context
        .read(
            queue,
            &query,
            || false,
            |block, pixels| {
                for (row, pixels) in pixels.chunks_exact(block.width as usize).enumerate() {
                    let start = bounds.index([block.x, block.y + row as i32]);
                    for (value, pixel) in values[start..start + pixels.len()].iter_mut().zip(pixels)
                    {
                        *value = [pixel[0], pixel[1], pixel[2]];
                    }
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();

    repair
        .support
        .selected_points()
        .map(|point| {
            let value = values[bounds.index(point.map(|v| v as i32))];
            assert!(
                value.iter().all(|v| v.is_finite()),
                "repair {} at {point:?}: {value:?}",
                repair.id.0
            );
            (point, value)
        })
        .collect()
}

pub(in crate::editor) struct Image {
    recipe: Arc<ImageRecipe>,
    repair: Repair,
    source: Arc<DevelopedSource>,
    correction: Option<Arc<GpuFlatField>>,
    services: source::Services,
}

impl std::ops::Deref for Image {
    type Target = Repair;

    fn deref(&self) -> &Repair {
        &self.repair
    }
}

impl Image {
    pub fn same_definition(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.source, &other.source)
            && self.recipe.neutral == other.recipe.neutral
            && self.repair == other.repair
    }

    pub fn support(&self) -> &SupportMask {
        &self.repair.support
    }

    // Readback waits for the GPU; call outside an Editor/Harness borrow.
    pub fn pixels(&self) -> Vec<([u32; 2], [f32; 3])> {
        repaired_pixels(
            &self.source,
            &self.recipe,
            &self.repair,
            self.correction.clone(),
            &self.services,
        )
    }
}

impl Editor {
    pub(in crate::editor) fn dust_images(&self) -> Vec<Arc<Image>> {
        let capture = self
            .positive_recipe(
                self.input(),
                self.document.project_snapshot().roll,
                self.photo_settings(),
            )
            .unwrap();
        let Some(completed) = self
            .document
            .visit
            .working_view
            .completed_capture()
            .and_then(|capture| capture.recipe())
            .filter(|completed| {
                completed.neutral == capture.neutral && completed.repairs == capture.repairs
            })
        else {
            return Vec::new();
        };
        let Some(context) = self.source_context() else {
            return Vec::new();
        };
        let prepared = Arc::new(
            crate::photo_preparation::native_recipe(
                &context.source,
                context.reference.as_ref(),
                completed,
            )
            .unwrap(),
        );
        prepared
            .repairs
            .iter()
            .filter(|repair| repair.enabled)
            .map(|repair| {
                Arc::new(Image {
                    recipe: prepared.clone(),
                    repair: repair.clone(),
                    source: context.source.clone(),
                    correction: context.correction.gpu().unwrap(),
                    services: self.source_services.clone().expect("image-query services"),
                })
            })
            .collect()
    }
}
