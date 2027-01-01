#[cfg(test)]
use super::LoadedCapture;
use crate::source_recipe::{SourceKey, SourcePixels, SourceRecipe};
use crate::{
    Error,
    evaluation::{Context, Value},
    flat_field::FlatField,
    gpu::submission::Queue,
    photographic::camera,
    processing::{InputBasis, InputInterpretation, InputPipeline},
    raw::Rect,
};
use glam::DVec3;
use std::{cell::RefCell, collections::VecDeque, sync::Arc};
type Result<T> = std::result::Result<T, Error>;

struct Tile {
    area: Rect,
    pixels: Vec<[f32; 4]>,
}

/// Original camera light for scalar fixture checks. A bounded tile LRU
/// supports scanline and rotated access without reading the full sensor.
pub struct CameraReference<'a> {
    area: Rect,
    light: Value,
    context: &'a Context,
    queue: &'a Queue,
    tiles: RefCell<VecDeque<Tile>>,
}

impl<'a> CameraReference<'a> {
    pub fn new(source: &impl SourcePixels, context: &'a Context, queue: &'a Queue) -> Result<Self> {
        Ok(Self {
            area: source.source_key().info().area.into(),
            light: SourceRecipe::from_pixels(source, None).original(source, None)?,
            context,
            queue,
            tiles: RefCell::default(),
        })
    }

    pub fn sample(&self, [x, y]: [u32; 2]) -> Result<DVec3> {
        let point = Rect::from([x, y, 1, 1]);
        if !self.area.contains_region(point) {
            return Err(Error::InvalidParameter("point outside camera frame"));
        }
        let mut tiles = self.tiles.borrow_mut();
        if let Some(i) = tiles.iter().position(|t| t.area.contains_region(point)) {
            if i != 0 {
                let hit = tiles.remove(i).unwrap();
                tiles.push_front(hit);
            }
        } else {
            // 32 MiB holds a strip up to 16384 pixels in either direction.
            const EDGE: u32 = 128;
            if tiles.len() == 128 {
                tiles.pop_back();
            }
            let tx = self.area.x + (x - self.area.x) / EDGE * EDGE;
            let ty = self.area.y + (y - self.area.y) / EDGE * EDGE;
            let width = EDGE.min(self.area.x + self.area.width - tx);
            let height = EDGE.min(self.area.y + self.area.height - ty);
            let area = Rect::from([tx, ty, width, height]);
            let pixels = camera::read(
                self.context,
                self.queue,
                self.light.clone(),
                area,
                [width, height],
                || false,
            )?;
            tiles.push_front(Tile { area, pixels });
        }
        let tile = &tiles[0];
        let index = (y - tile.area.y) * tile.area.width + x - tile.area.x;
        let [r, g, b, _] = tile.pixels[index as usize].map(f64::from);
        Ok(DVec3::new(r, g, b))
    }

    pub fn corrected(&self, field: Option<&FlatField>, point: [u32; 2]) -> Result<DVec3> {
        let light = self.sample(point)?;
        match field {
            Some(field) => Ok(light * field.gain(point.map(|v| f64::from(v) + 0.5))?),
            None => Ok(light),
        }
    }
}

/// Resolved working-positive sampling in original source coordinates.
pub struct ImageSource<'a> {
    source: CameraReference<'a>,
    pipeline: InputPipeline,
    identity: ImageIdentity,
}

/// Output identity retains source provenance without retaining native pixel ownership.
#[derive(Clone)]
pub struct ImageIdentity {
    camera: SourceKey,
    input: InputInterpretation,
    basis: InputBasis,
    correction: Option<Arc<FlatField>>,
}

impl PartialEq for ImageIdentity {
    fn eq(&self, other: &Self) -> bool {
        self.camera == other.camera
            && self.input == other.input
            && self.basis == other.basis
            && self.correction == other.correction
    }
}

impl<'a> ImageSource<'a> {
    pub fn new(
        source: &impl SourcePixels,
        input: impl Into<InputInterpretation>,
        reference_ev: Option<f64>,
        correction: Option<Arc<FlatField>>,
        context: &'a Context,
        queue: &'a Queue,
    ) -> Result<Self> {
        let input = input.into();
        let basis = SourceRecipe::from_pixels(source, None).input_basis(input, reference_ev)?;
        Self::with_transform(source, input, basis, correction, context, queue)
    }

    #[cfg(feature = "project")]
    pub fn from_recipe(
        source: &impl SourcePixels,
        recipe: &crate::image_recipe::NeutralRecipe,
        context: &'a Context,
        queue: &'a Queue,
    ) -> Result<Self> {
        recipe.source.require_source(source)?;
        let (input, basis) = recipe.processing_transform()?;
        Self::with_transform(
            source,
            input,
            basis,
            recipe.source.correction().cloned(),
            context,
            queue,
        )
    }

    fn with_transform(
        source: &impl SourcePixels,
        input: InputInterpretation,
        basis: InputBasis,
        correction: Option<Arc<FlatField>>,
        context: &'a Context,
        queue: &'a Queue,
    ) -> Result<Self> {
        let pipeline = InputPipeline::new(input, basis)?;
        let identity = ImageIdentity {
            camera: source.source_key(),
            input,
            basis,
            correction,
        };
        Ok(ImageSource {
            source: CameraReference::new(source, context, queue)?,
            pipeline,
            identity,
        })
    }

    pub fn area(&self) -> Rect {
        self.source.area
    }

    pub fn identity(&self) -> &ImageIdentity {
        &self.identity
    }

    pub fn sample(&self, pixel: [u32; 2]) -> Result<DVec3> {
        let camera = self
            .source
            .corrected(self.identity.correction.as_deref(), pixel)?;
        Ok(self.pipeline.apply(camera)?.rgb)
    }

    pub fn gpu_program(
        &self,
    ) -> Result<crate::photographic::stages::interpretation::InputTransform> {
        crate::photographic::stages::interpretation::InputTransform::new(
            self.identity.input,
            self.identity.basis,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resolved_images_keep_their_normalization_and_identity_after_native_rebinding() {
        let (device, queue) = crate::gpu::test_device();
        let context = Context::new(&device, Default::default());
        let file = crate::raw::fixture::bayer_dng();
        let native = LoadedCapture::open(file.path()).unwrap();
        let first = ImageSource::new(
            &native,
            InputInterpretation::Digital,
            Some(1.),
            None,
            &context,
            &queue,
        )
        .unwrap();
        let before = first.sample([32, 32]).unwrap();
        let identity = first.identity().clone();
        let second = ImageSource::new(
            &native,
            InputInterpretation::Digital,
            Some(2.),
            None,
            &context,
            &queue,
        )
        .unwrap();
        let after = second.sample([32, 32]).unwrap();
        assert!((after - before * 2.).abs().max_element() < 1e-12);
        assert!(first.identity() != second.identity());
        assert!(first.identity() == &identity);
        assert_eq!(first.sample([32, 32]).unwrap(), before);
        let reloaded = LoadedCapture::open(file.path()).unwrap();
        let image = ImageSource::new(
            &reloaded,
            InputInterpretation::Digital,
            Some(1.),
            None,
            &context,
            &queue,
        )
        .unwrap();
        assert!(
            image.identity() == first.identity(),
            "reload of matching captured pixels must preserve content identity"
        );
    }

    #[test]
    fn matching_native_reload_preserves_identity_without_persistence() {
        let (device, queue) = crate::gpu::test_device();
        let context = Context::new(&device, Default::default());
        let file = crate::raw::fixture::bayer_dng();
        let first = LoadedCapture::open(file.path()).unwrap();
        let second = LoadedCapture::open(file.path()).unwrap();
        let image = ImageSource::new(
            &first,
            InputInterpretation::Digital,
            None,
            None,
            &context,
            &queue,
        )
        .unwrap();
        let reloaded = ImageSource::new(
            &second,
            InputInterpretation::Digital,
            None,
            None,
            &context,
            &queue,
        )
        .unwrap();
        assert!(image.identity() == reloaded.identity());
        assert_eq!(
            image.sample([32, 32]).unwrap(),
            reloaded.sample([32, 32]).unwrap()
        );
    }

    #[test]
    fn retaining_an_image_identity_does_not_retain_native_pixels() {
        let (device, queue) = crate::gpu::test_device();
        let context = Context::new(&device, Default::default());
        let file = crate::raw::fixture::bayer_dng();
        let (identity, native) = {
            let scan = LoadedCapture::open(file.path()).unwrap();
            let image = ImageSource::new(
                &scan,
                InputInterpretation::Digital,
                None,
                None,
                &context,
                &queue,
            )
            .unwrap();
            (image.identity().clone(), Arc::downgrade(&scan))
        };
        assert!(native.upgrade().is_none());
        drop(identity);
    }
}
