//! An uploaded camera raster and its most recently delivered, immutable card.

use super::{DisplayTexture, GpuSourceProxy, view::rendering::display_evaluation};
use crate::Error;
use crate::colour_treatments::LutChain;
use crate::evaluation::{self, Completion, Value};
use crate::gpu::submission::Queue;
use crate::photographic::camera::{ProcessingSource, SourceGeometry};
use crate::photographic::graph::resident;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::stages::flat_field::resources::Cache;
use crate::photographic::stages::{
    display_rendering as drt,
    grading::Grading,
    interpretation::{InputTransform, InspectionView},
    look::Looks,
};
#[cfg(test)]
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::rendering::OutputTarget;
use glam::DMat3;
use std::sync::{Arc, Mutex};

enum Input {
    Samples(ProcessingSource),
    Proxy(Arc<GpuSourceProxy>),
}

impl std::ops::Deref for Input {
    type Target = ProcessingSource;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Samples(source) => source,
            Self::Proxy(proxy) => &proxy.source,
        }
    }
}

pub struct CameraCalculation {
    evaluation: evaluation::Context,
    looks: Arc<Looks>,
    transform: drt::Target,
    corrections: Arc<Cache>,
    source: Input,
    size: [u32; 2],
    latest: Mutex<Option<Card>>,
}

struct Card {
    root: Value,
    texture: Arc<DisplayTexture>,
    completion: Completion,
}

impl CameraCalculation {
    pub async fn new(
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        size: [u32; 2],
        pixels: &[[u16; 4]],
        camera_to_ap1: DMat3,
        geometry: Option<SourceGeometry>,
        target: OutputTarget,
    ) -> Result<Self, Error> {
        let evaluation = evaluation::Context::new(device, Default::default());
        let looks = Arc::new(Looks::new(device));
        let targets = drt::Targets::new(device, queue).await?;
        Self::new_shared(
            evaluation,
            looks,
            targets.get(target),
            size,
            pixels,
            camera_to_ap1,
            geometry,
        )
    }

    /// Create a resident camera image using shared resources from the same GPU device.
    pub fn new_shared(
        evaluation: evaluation::Context,
        looks: Arc<Looks>,
        transform: &drt::Target,
        size: [u32; 2],
        pixels: &[[u16; 4]],
        camera_to_ap1: DMat3,
        geometry: Option<SourceGeometry>,
    ) -> Result<Self, Error> {
        if size[0].checked_mul(size[1]).map(u64::from) != Some(pixels.len() as u64) {
            return Err(Error::Gpu(
                "source dimensions do not match the GPU image".into(),
            ));
        }
        let source = ProcessingSource::new(evaluation.device(), pixels, camera_to_ap1, geometry)?;
        Ok(Self::from_samples(
            evaluation, looks, transform, source, size,
        ))
    }

    /// Upload signed camera light in units of nominal sensor white.
    pub fn new_continuous_shared(
        evaluation: evaluation::Context,
        looks: Arc<Looks>,
        transform: &drt::Target,
        size: [u32; 2],
        pixels: &[[f32; 4]],
        camera_to_ap1: DMat3,
        geometry: Option<SourceGeometry>,
    ) -> Result<Self, Error> {
        if size[0].checked_mul(size[1]).map(u64::from) != Some(pixels.len() as u64) {
            return Err(Error::Gpu(
                "source dimensions do not match the GPU image".into(),
            ));
        }
        let source =
            ProcessingSource::new_continuous(evaluation.device(), pixels, camera_to_ap1, geometry)?;
        Ok(Self::from_samples(
            evaluation, looks, transform, source, size,
        ))
    }

    fn from_samples(
        evaluation: evaluation::Context,
        looks: Arc<Looks>,
        transform: &drt::Target,
        source: ProcessingSource,
        size: [u32; 2],
    ) -> Self {
        Self {
            corrections: Arc::new(Cache::new(evaluation.device())),
            evaluation,
            looks,
            transform: transform.clone(),
            source: Input::Samples(source),
            size,
            latest: Mutex::default(),
        }
    }

    pub(super) fn from_proxy(
        evaluation: evaluation::Context,
        looks: Arc<Looks>,
        transform: &drt::Target,
        corrections: Arc<Cache>,
        proxy: Arc<GpuSourceProxy>,
    ) -> Self {
        Self {
            evaluation,
            looks,
            transform: transform.clone(),
            corrections,
            size: proxy.size(),
            source: Input::Proxy(proxy),
            latest: Mutex::default(),
        }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    pub fn source_byte_len(&self) -> u64 {
        self.source.byte_len()
    }

    #[cfg(test)]
    pub(crate) fn require_processing(&self, input: &AuthoredPhotograph) -> Result<(), Error> {
        for asset in input.luts().assets() {
            crate::photographic::stages::look::Lut::require_limits(
                &self.evaluation.device().limits(),
                asset.lut(),
            )?;
        }
        input.require_source(&self.source)?;
        if self.source.geometry().is_none() && !input.definition().is_empty() {
            return Err(Error::Gpu(
                "pixel processing requires declared raster geometry".into(),
            ));
        }
        Ok(())
    }

    fn camera(&self) -> Result<Value, Error> {
        resident::camera_light(&self.source, resident::raster(&self.source, self.size))
    }

    /// Select target-linear output for an explicitly requested photographic prefix.
    pub fn output(&self, prefix: Value, luts: &LutChain) -> Result<Value, Error> {
        self.transform.apply(self.looks.apply(prefix, luts)?)
    }

    /// Author a calculation over this image's declared camera cells.
    pub fn photograph(
        &self,
        program: InputTransform,
        grading: Grading,
        field: Option<Arc<crate::photographic::stages::flat_field::GpuFlatField>>,
    ) -> Result<Value, Error> {
        resident::photograph(self.camera()?, &self.source, field, program, grading, &[])
    }

    pub fn inspection(
        &self,
        parameters: ProcessingParameters,
        field: Option<Arc<crate::photographic::stages::flat_field::GpuFlatField>>,
    ) -> Result<Value, Error> {
        let view = InspectionView::from_parameters(parameters)?;
        resident::inspection(self.camera()?, &self.source, field, view)
    }

    pub fn source_proxy(&self) -> Option<&Arc<GpuSourceProxy>> {
        match &self.source {
            Input::Proxy(proxy) => Some(proxy),
            Input::Samples(_) => None,
        }
    }

    pub async fn capture_calculation(
        &self,
        capture: &crate::photographic::graph::request::PhotographRequest,
    ) -> Result<Value, Error> {
        crate::photographic::graph::composition::preview::Preview {
            limits: &self.evaluation.device().limits(),
            corrections: &self.corrections,
            looks: &self.looks,
            target: &self.transform,
        }
        .resident(
            capture,
            &self.source,
            self.size,
            self.source_proxy().map(|proxy| &proxy.identity),
        )
        .await
    }

    #[cfg(test)]
    pub(crate) fn legacy_calculation(&self, input: &AuthoredPhotograph) -> Result<Value, Error> {
        self.require_processing(input)?;
        let image = if let Some(program) = input.source_transform() {
            let stages = input.definition();
            stages.compose(resident::photograph(
                self.camera()?,
                &self.source,
                input.field.clone(),
                program.clone(),
                input.grade().expect("admitted photograph").clone(),
                &input.repairs,
            )?)?
        } else {
            self.inspection(input.packed_parameters()?, input.field.clone())?
        };
        self.output(image, input.luts())
    }

    pub fn require_calculation(&self, root: &Value) -> Result<(), Error> {
        if root.domain().finite()? != crate::evaluation::CellRegion::new([0, 0], self.size) {
            return Err(Error::InvalidParameter(
                "calculation differs from the camera raster",
            ));
        }

        Ok(())
    }

    pub fn texture_for(&self, root: &Value) -> Option<Arc<DisplayTexture>> {
        self.latest
            .lock()
            .unwrap()
            .as_ref()
            .filter(|card| card.root.same_definition(root))
            .map(|card| card.texture.clone())
    }

    pub fn latest_texture(&self) -> Option<Arc<DisplayTexture>> {
        self.latest
            .lock()
            .unwrap()
            .as_ref()
            .map(|card| card.texture.clone())
    }

    /// The last delivery is drawable immediately. Interactive replacements
    /// can wait for its work to retire while the host polls the device.
    pub fn completion(&self) -> Completion {
        self.latest
            .lock()
            .unwrap()
            .as_ref()
            .map(|card| card.completion.clone())
            .unwrap_or_default()
    }

    /// Keep a completed card reusable across paints. Each draw owns its texture,
    /// so delivering another calculation cannot change an earlier draw's pixels.
    pub async fn request_calculation(
        &self,
        queue: &Queue,
        root: Value,
    ) -> Result<Arc<DisplayTexture>, Error> {
        if let Some(texture) = self.texture_for(&root) {
            return Ok(texture);
        }
        let (texture, completion) = self.render_calculation(queue, root.clone()).await?;
        *self.latest.lock().unwrap() = Some(Card {
            root,
            texture: texture.clone(),
            completion,
        });
        Ok(texture)
    }

    pub(crate) async fn render_calculation(
        &self,
        queue: &Queue,
        root: Value,
    ) -> Result<(Arc<DisplayTexture>, Completion), Error> {
        self.require_calculation(&root)?;
        let request = display_evaluation(&self.evaluation, root)?.without_retention();
        let image = self
            .evaluation
            .request_images(queue, vec![request])
            .await?
            .pop()
            .expect("one camera calculation");
        Ok((
            DisplayTexture::from_delivery(&image, self.transform.output_target()),
            image.completion().clone(),
        ))
    }
}
