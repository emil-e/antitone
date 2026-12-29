//! Render an explicitly requested calculation over resident camera samples into reusable target storage.

use super::DisplayTexture;
use crate::Error;
use crate::colour_treatments::LutChain;
use crate::evaluation::{self, Value};
use crate::gpu::allocation::DeviceAllocationExt;
use crate::photographic::camera::{ProcessingSource, SourceGeometry};
use crate::photographic::graph::resident;
use crate::photographic::parameters::ProcessingParameters;
use crate::photographic::stages::{
    display_rendering as drt,
    grading::Grading,
    interpretation::{InputTransform, InspectionView},
    look::Looks,
};
#[cfg(test)]
use crate::photographic::test_inputs::AuthoredPhotograph;
use crate::{photographic::raster::Raster, rendering::OutputTarget};
use glam::DMat3;
use std::sync::Arc;

enum Input {
    Samples(Arc<ProcessingSource>),
    #[cfg(all(feature = "raw", feature = "project"))]
    Proxy(Arc<super::GpuSourceProxy>),
}

impl std::ops::Deref for Input {
    type Target = ProcessingSource;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Samples(source) => source,
            #[cfg(all(feature = "raw", feature = "project"))]
            Self::Proxy(proxy) => &proxy.source,
        }
    }
}

pub struct CameraCalculation {
    texture: Arc<DisplayTexture>,
    evaluation: evaluation::Context,
    looks: Arc<Looks>,
    transform: drt::Target,
    source: Input,
    #[cfg(all(feature = "raw", feature = "project"))]
    corrections: Arc<crate::photographic::stages::flat_field::resources::Cache>,
    working: wgpu::Buffer,
    camera: std::sync::Mutex<Option<crate::evaluation::Value>>,
    last_calculation: std::sync::Mutex<Option<crate::evaluation::Value>>,
}

/// A resident calculation whose programs and bindings are ready for a paint encoder.
/// Preparing it never writes the shared card texture; only an accepted draw does.
pub struct PreparedCamera {
    image: Arc<CameraCalculation>,
    root: Value,
    processing: evaluation::Recorded,
    display: evaluation::Recorded,
}

impl PreparedCamera {
    pub fn texture(&self) -> &Arc<DisplayTexture> {
        self.image.texture()
    }

    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
    ) -> Result<(), Error> {
        self.image.prepare_if_changed(&self.root, || {
            self.processing
                .encode_result(device, encoder, &self.image.working)?;
            self.display
                .encode_work(device, encoder, &[&self.image.working])?;
            Ok(())
        })?;
        Ok(())
    }
}

impl CameraCalculation {
    pub fn texture(&self) -> &Arc<DisplayTexture> {
        &self.texture
    }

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
        .await
    }
    /// Create a resident camera image using shared resources from the same GPU device.
    pub async fn new_shared(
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
        Self::from_camera(
            evaluation,
            looks,
            transform,
            Input::Samples(Arc::new(source)),
            size,
        )
        .await
    }

    /// Upload signed camera light in units of nominal sensor white.
    pub async fn new_continuous_shared(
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
        Self::from_camera(
            evaluation,
            looks,
            transform,
            Input::Samples(Arc::new(source)),
            size,
        )
        .await
    }

    async fn from_camera(
        evaluation: evaluation::Context,
        looks: Arc<Looks>,
        transform: &drt::Target,
        source: Input,
        size: [u32; 2],
    ) -> Result<Self, Error> {
        let device = evaluation.device();
        let [width, height] = size;
        let texture =
            Arc::new(DisplayTexture::new(device, width, height, transform.output_target()).await?);
        let working = device.try_create_buffer(&wgpu::BufferDescriptor {
            label: Some("processed AP1 preview"),
            size: u64::from(width) * u64::from(height) * 16,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })?;
        Ok(Self {
            texture,
            #[cfg(all(feature = "raw", feature = "project"))]
            corrections: Arc::new(
                crate::photographic::stages::flat_field::resources::Cache::new(device),
            ),
            evaluation,
            looks,
            transform: transform.clone(),
            source,
            working,
            camera: std::sync::Mutex::new(None),
            last_calculation: std::sync::Mutex::new(None),
        })
    }

    /// Resident camera and working raster payloads, excluding the display texture.
    pub fn processing_byte_len(&self) -> (u64, u64) {
        (self.source.byte_len(), self.working.size())
    }

    #[cfg(test)]
    pub(crate) fn require_processing(&self, input: &AuthoredPhotograph) -> Result<(), Error> {
        for asset in input.luts().assets() {
            crate::photographic::stages::look::Lut::require_limits(
                &self.texture.device_limits,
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

    /// Prepare an immutable adjustment-layer input; invalid inputs leave the prior preparation intact.
    #[cfg(test)]
    pub(crate) fn prepare_processing(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        input: &AuthoredPhotograph,
    ) -> Result<bool, Error> {
        let root = self.legacy_calculation(input)?;
        self.prepare_calculation(device, encoder, &root)
    }

    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        parameters: ProcessingParameters,
    ) {
        let root = self
            .inspection(parameters, None)
            .and_then(|prefix| self.output(prefix, &Default::default()))
            .expect("processable source inspection");
        self.encode_calculation(device, encoder, &root)
            .expect("processable image");
    }

    #[cfg(test)]
    pub(crate) fn encode_processing(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        input: &AuthoredPhotograph,
    ) -> Result<(), Error> {
        let root = self.legacy_calculation(input)?;
        self.encode_calculation(device, encoder, &root)
    }

    fn camera(&self, raster: Raster) -> Result<Value, Error> {
        let mut camera = self.camera.lock().unwrap();
        let domain = crate::evaluation::Domain {
            bounds: Some(crate::evaluation::CellRegion::new([0, 0], raster.size())),
            grid: crate::evaluation::Grid::from(raster),
        };
        if let Some(camera) = camera.as_ref().filter(|camera| camera.domain() == domain) {
            return Ok(camera.clone());
        }
        let captured = resident::camera_light(&self.source, raster)?;
        *camera = Some(captured.clone());
        Ok(captured)
    }
    /// Select target-linear output for an explicitly requested photographic prefix.
    pub fn output(&self, prefix: Value, luts: &LutChain) -> Result<Value, Error> {
        crate::photographic::graph::display_output(prefix, luts, &self.looks, &self.transform)
    }

    /// Author a calculation over this image's declared camera cells.
    pub fn photograph(
        &self,
        program: InputTransform,
        grading: Grading,
        field: Option<Arc<crate::photographic::stages::flat_field::GpuFlatField>>,
    ) -> Result<Value, Error> {
        let raster = resident::raster(&self.source, self.texture.size());
        resident::photograph(
            self.camera(raster)?,
            &self.source,
            field,
            program,
            grading,
            &[],
        )
    }

    pub fn inspection(
        &self,
        parameters: ProcessingParameters,
        field: Option<Arc<crate::photographic::stages::flat_field::GpuFlatField>>,
    ) -> Result<Value, Error> {
        let view = InspectionView::from_parameters(parameters)?;
        let raster = resident::raster(&self.source, self.texture.size());
        resident::inspection(self.camera(raster)?, &self.source, field, view)
    }

    #[cfg(all(feature = "raw", feature = "project"))]
    pub(super) async fn from_proxy(
        evaluation: evaluation::Context,
        looks: Arc<Looks>,
        transform: &drt::Target,
        corrections: Arc<crate::photographic::stages::flat_field::resources::Cache>,
        proxy: Arc<super::GpuSourceProxy>,
    ) -> Result<Self, Error> {
        let size = proxy.size();
        let mut image =
            Self::from_camera(evaluation, looks, transform, Input::Proxy(proxy), size).await?;
        image.corrections = corrections;
        Ok(image)
    }

    #[cfg(all(feature = "raw", feature = "project"))]
    pub fn source_proxy(&self) -> Option<&Arc<super::GpuSourceProxy>> {
        match &self.source {
            Input::Proxy(proxy) => Some(proxy),
            Input::Samples(_) => None,
        }
    }

    #[cfg(all(feature = "raw", feature = "project"))]
    pub async fn capture_calculation(
        &self,
        capture: &crate::photographic::graph::request::PhotographRequest,
    ) -> Result<Value, Error> {
        crate::photographic::graph::composition::preview::Preview {
            limits: &self.texture.device_limits,
            corrections: &self.corrections,
            looks: &self.looks,
            target: &self.transform,
        }
        .resident(
            capture,
            &self.source,
            self.texture.size(),
            self.source_proxy().map(|proxy| &proxy.identity),
        )
        .await
    }

    #[cfg(test)]
    pub(crate) fn legacy_calculation(&self, input: &AuthoredPhotograph) -> Result<Value, Error> {
        self.require_processing(input)?;
        let image = if let Some(program) = input.source_transform() {
            let stages = input.definition();
            let raster = resident::raster(&self.source, self.texture.size());
            stages.compose(resident::photograph(
                self.camera(raster)?,
                &self.source,
                input.field.clone(),
                program.clone(),
                input.grade().expect("admitted photograph").clone(),
                &input.repairs,
            )?)?
        } else {
            self.inspection(input.packed_parameters()?, input.field.clone())?
        };
        crate::photographic::graph::display_output(
            image,
            input.luts(),
            &self.looks,
            &self.transform,
        )
    }

    pub(crate) fn prepared_definition(&self) -> Option<Value> {
        self.last_calculation.lock().unwrap().clone()
    }

    pub fn require_calculation(&self, root: &Value) -> Result<(), Error> {
        if root.domain().finite()?
            != crate::evaluation::CellRegion::new([0, 0], self.texture.size())
        {
            return Err(Error::InvalidParameter(
                "calculation differs from working image storage",
            ));
        }

        Ok(())
    }

    /// An upload alone has no display pixels to show during replacement.
    pub fn painted_texture(&self) -> Option<&Arc<DisplayTexture>> {
        self.last_calculation
            .lock()
            .unwrap()
            .is_some()
            .then_some(&self.texture)
    }

    pub fn prepared(&self, root: &Value) -> bool {
        self.last_calculation
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|old| old.same_definition(root))
    }

    /// Request the processing and display recordings together, without changing
    /// which calculation occupies the texture while either is pending.
    pub async fn request_calculation(
        self: &Arc<Self>,
        root: Value,
    ) -> Result<Arc<PreparedCamera>, Error> {
        self.require_calculation(&root)?;
        let bounds = root.domain().finite()?;
        let grid = root.domain().grid;
        let request = self.evaluation.request(
            root.clone(),
            evaluation::Region { bounds, grid },
            evaluation::Tiling {
                tile: [bounds.width, bounds.height],
            },
        )?;
        let processing = self
            .evaluation
            .request_recording(request.clone(), Vec::new(), None)
            .await?;
        let source =
            evaluation::SuppliedImage::resident_buffer(root.clone(), bounds, self.working.clone())?;
        let display = self
            .evaluation
            .request_recording(
                request,
                vec![source],
                Some((
                    &self.texture.linear,
                    crate::rendering::attachment::pixels(grid),
                )),
            )
            .await?;
        Ok(Arc::new(PreparedCamera {
            image: self.clone(),
            root,
            processing,
            display,
        }))
    }

    /// Record the calculation only if it differs from the last prepared definition.
    pub fn prepare_calculation(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        root: &Value,
    ) -> Result<bool, Error> {
        self.require_calculation(root)?;
        self.prepare_if_changed(root, || {
            self.record_calculation(device, encoder, root.clone())
        })
    }

    fn prepare_if_changed(
        &self,
        root: &Value,
        encode: impl FnOnce() -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let mut previous = self.last_calculation.lock().unwrap();
        let same_pixels = previous
            .as_ref()
            .is_some_and(|old| old.same_definition(root));
        if same_pixels {
            return Ok(false);
        }
        encode()?;
        *previous = Some(root.clone());
        Ok(true)
    }

    pub fn encode_calculation(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        root: &Value,
    ) -> Result<(), Error> {
        self.require_calculation(root)?;
        let mut previous = self.last_calculation.lock().unwrap();
        self.record_calculation(device, encoder, root.clone())?;
        *previous = None;
        Ok(())
    }

    fn record_calculation(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        root: Value,
    ) -> Result<(), Error> {
        let raster = Raster::from_grid(root.domain().grid, root.domain().finite()?);
        let prepared = crate::rendering::recorded_image::Prepared::from_composition(
            device,
            raster,
            root.clone(),
            self.evaluation.clone(),
        )?;
        prepared.encode_result(device, encoder, &self.working)?;
        let prepared_binding = crate::rendering::recorded_image::Texture::new(
            &self.evaluation,
            device,
            crate::evaluation::SuppliedImage::resident_buffer(
                root.clone(),
                root.domain().finite()?,
                self.working.clone(),
            )?,
            root,
            &self.texture.linear,
        )?;
        prepared_binding.encode(device, encoder)
    }
}
