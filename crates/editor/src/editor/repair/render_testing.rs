//! Observe accepted repair instructions and read their original-grid GPU output.
use super::*;
use crate::{
    evaluation::{CellRegion, Region, Tiling},
    grade::GradingSnapshot,
    image_recipe::ImageRecipe,
    photographic::{
        graph::original_image,
        stages::{flat_field::GpuFlatField, grading::Grading, interpretation::InputTransform},
    },
    source_recipe::{LoadedSource, SourcePixels, SourceRecipe},
};

pub(super) fn repaired_pixels(
    source: &impl SourcePixels,
    recipe: &ImageRecipe,
    repair: &Repair,
    correction: Option<Arc<GpuFlatField>>,
    gpu: &GpuHandles,
) -> Vec<([u32; 2], [f32; 3])> {
    let probe = crate::repair::image_source::Source::from_recipe(
        correction.clone(),
        &gpu.evaluation,
        &gpu.queue,
        source,
        recipe,
    )
    .unwrap();
    assert_eq!(
        probe.repair_succeeded(repair, &|| false).unwrap(),
        Some(true)
    );

    // Identity Roll and no layers leave the composed repair in ungraded AP1.
    let limits = gpu.evaluation.device().limits();
    let (input, matrix) = recipe.neutral.processing_transform().unwrap();
    let image = original_image(
        SourceRecipe::from_pixels(source, None)
            .original(source, None)
            .unwrap(),
        correction,
        InputTransform::new(input, matrix).unwrap(),
        Grading::new(
            &limits,
            Default::default(),
            GradingSnapshot::new(Vec::new()).unwrap(),
            source.source_key().info().area.into(),
        )
        .unwrap(),
        std::slice::from_ref(repair),
    )
    .unwrap();

    let [x, y] = repair.mask.origin();
    let [width, height] = repair.mask.size();
    let bounds = CellRegion::try_from([x, y, width, height]).unwrap();
    let query = gpu
        .evaluation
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
    gpu.evaluation
        .read(
            &gpu.queue,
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
        .mask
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
    source: Arc<LoadedSource>,
    correction: Option<Arc<GpuFlatField>>,
    gpu: GpuHandles,
}

impl std::ops::Deref for Image {
    type Target = Repair;

    fn deref(&self) -> &Repair {
        &self.repair
    }
}

impl Image {
    pub fn same_definition(&self, other: &Self) -> bool {
        self.source.key() == other.source.key()
            && self
                .source
                .inputs()
                .leaves()
                .zip(other.source.inputs().leaves())
                .all(|(a, b)| Arc::ptr_eq(a, b))
            && self.recipe.neutral == other.recipe.neutral
            && self.repair == other.repair
    }

    pub fn mask(&self) -> &RepairMask {
        &self.repair.mask
    }

    // Readback waits for the GPU; call outside an Editor/Harness borrow.
    pub fn pixels(&self) -> Vec<([u32; 2], [f32; 3])> {
        repaired_pixels(
            &self.source,
            &self.recipe,
            &self.repair,
            self.correction.clone(),
            &self.gpu,
        )
    }
}

impl Editor {
    pub(in crate::editor) fn repair_images(&self) -> Vec<Arc<Image>> {
        let capture = self.document.repair_preview().unwrap();
        let preview = self.document.view().preview();
        let Some(completed) = preview
            .working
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
            completed
                .with_acquired_reference(&context.capture, context.reference.as_ref())
                .unwrap(),
        );
        prepared
            .repairs
            .iter()
            .map(|repair| {
                Arc::new(Image {
                    recipe: prepared.clone(),
                    repair: repair.clone(),
                    source: context.capture.clone(),
                    correction: context.correction.gpu().unwrap(),
                    gpu: self.gpu.clone().expect("image-query GPU"),
                })
            })
            .collect()
    }
}
