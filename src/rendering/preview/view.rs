//! Immutable physical-view acquisition and rendering. Originals remain reference/export authority.

use crate::Error;
use crate::acquisition::camera::ProcessingSource;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use crate::adjustment_layers::AdjustmentLayerSnapshot;
use crate::photographic::graph::request::PhotographRequest;
use crate::photographic::stages::flat_field::GpuFlatField;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use crate::photographic::stages::grain::GrainSettings;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use crate::photographic::test_inputs::AuthoredPhotograph;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use crate::scan::DevelopedSource;
use crate::{
    frame_raster::FrameRaster,
    geometry::TextureMapping,
    rendering::OutputTarget,
    rendering::preview::{DisplayTexture, Draw, Presentation},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use wgpu::util::DeviceExt;

mod composite;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod fixtures;
mod raster;
pub(crate) mod rendering;
mod storage;
mod work;
pub use work::{NativePreview, PreparedView, ViewImages, ViewProduction, ViewWork};

use crate::photographic::graph::view_source::SourceRequest;
use storage::uniform;

pub struct ViewKernels {
    compose: wgpu::RenderPipeline,
}

impl ViewKernels {
    pub async fn new(device: &wgpu::Device) -> Result<Arc<Self>, Error> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let compose = composite::pipeline(
            device,
            "coherent navigation coverage",
            include_str!("view/composite.wgsl"),
        );
        if let Some(error) = scope.pop().await {
            return Err(Error::Gpu(error.to_string()));
        }
        Ok(Arc::new(Self { compose }))
    }
}

fn underlay_frame(detail: FrameRaster) -> Result<FrameRaster, Error> {
    let mut frame = FrameRaster::full(detail.composition)?;
    // Navigation needs broad coverage, not the detail frame's pixel density.
    let scale = (f64::from(frame.output[0].max(frame.output[1])) / 1024.).max(1.);
    frame.output = frame.output.map(|n| (f64::from(n) / scale).ceil() as u32);
    Ok(frame)
}

pub(crate) use raster::PreparedRaster;

/// Target-linear output for one captured request; writes may still need submitting.
pub struct DisplayFrame {
    pub(crate) image: Arc<DisplayTexture>,
    pub(crate) spec: SourceRequest,
    pub(crate) capture: PhotographRequest,
    pub(crate) target: OutputTarget,
    product: Option<Arc<PreparedRaster>>,
    recording: Option<crate::evaluation::recorded_image::Texture>,
    composite: Option<composite::Composite>,
    submitted: Mutex<bool>,
    complete: Arc<AtomicBool>,
}

/// A frame bound to the exact texture mapping selected by its caller.
pub struct FrameDraw {
    view: Arc<DisplayFrame>,
    draw: Draw,
}

/// The binding and physical size handed to a paint pass, not the latest render demand.
#[derive(Clone)]
pub struct PaintedFrame {
    pub(crate) view: Arc<DisplayFrame>,
    pub(crate) mapping: TextureMapping,
    pub(crate) size: [u32; 2],
}

impl FrameDraw {
    pub fn snapshot(&self, size: [u32; 2]) -> PaintedFrame {
        PaintedFrame {
            view: self.view.clone(),
            mapping: self.draw.mapping(),
            size,
        }
    }

    /// Submit pending work before paint. The wake callback may run under the queue lock;
    /// signal only, without submitting, configuring a surface, or polling the device.
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        wake: &(impl Fn() + Clone + Send + 'static),
    ) {
        self.view.ensure_submitted(device, queue, wake);
    }

    pub fn paint(&self, pass: &mut wgpu::RenderPass<'static>) {
        self.draw.paint(pass);
    }

    pub fn mapping(&self) -> TextureMapping {
        self.draw.mapping()
    }
}

impl PaintedFrame {
    /// The frame sampled by this binding, even after the visible demand changes.
    pub fn view(&self) -> &Arc<DisplayFrame> {
        &self.view
    }

    pub fn mapping(&self) -> TextureMapping {
        self.mapping
    }

    /// Physical size of the paint, which may differ from the backing raster.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }
}

impl DisplayFrame {
    pub fn frame(&self) -> FrameRaster {
        self.spec.frame()
    }

    pub fn target(&self) -> OutputTarget {
        self.target
    }

    /// Photographic intent that produced these pixels, not the current caller demand.
    pub fn capture(&self) -> &PhotographRequest {
        &self.capture
    }

    pub fn size(&self) -> [u32; 2] {
        self.image.size()
    }

    pub fn matches_photograph(&self, capture: &PhotographRequest) -> bool {
        self.capture() == capture
    }

    pub fn matches_camera(&self, source: &crate::scan::DevelopedSource) -> bool {
        self.spec.identity
            == crate::acquisition::camera::identity::Identity::camera(source.identity())
    }

    pub fn is_inspection(&self) -> bool {
        self.capture.is_inspection()
    }

    pub fn bind(
        self: &Arc<Self>,
        presentation: &Presentation,
        mapping: TextureMapping,
    ) -> Result<FrameDraw, Error> {
        Ok(FrameDraw {
            view: self.clone(),
            draw: self.image.draw(presentation, mapping)?,
        })
    }

    pub fn retained_mapping(&self) -> TextureMapping {
        self.image.retained_mapping()
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub fn has_correction(&self, field: Option<&Arc<GpuFlatField>>) -> bool {
        self.product.as_ref().is_some_and(|graded| {
            crate::photographic::graph::authoring::has_correction(&graded.definition, field)
        })
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub fn processing(&self) -> AuthoredPhotograph {
        self.capture
            .processing(self.image.device_limits())
            .expect("rendered capture was admitted")
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render",
        feature = "ocio-reference"
    ))]
    pub fn look_id(&self) -> Option<crate::looks::LookId> {
        self.capture.look_id()
    }

    pub fn texture(&self) -> &Arc<DisplayTexture> {
        &self.image
    }

    pub fn allocation_overhead() -> usize {
        std::mem::size_of::<PreparedRaster>()
            + std::mem::size_of::<Self>()
            + 2 * std::mem::size_of::<PhotographRequest>()
    }

    pub fn look_resources(&self) -> Vec<Arc<crate::photographic::stages::look::Lut>> {
        self.recording.as_ref().map_or_else(Vec::new, |binding| {
            crate::photographic::stages::look::applied_luts(binding.endpoint())
        })
    }

    /// Thumbnail payload beyond the target texture, including its shareable LUTs.
    pub fn photographic_bytes(&self) -> u64 {
        self.recording
            .as_ref()
            .map_or(0, |binding| binding.byte_len())
            + self
                .look_resources()
                .iter()
                .map(|lut| lut.byte_len())
                .sum::<u64>()
            + self.product.as_ref().map_or(0, |image| {
                image.byte_len()
                    + crate::photographic::stages::grading::Grading::captured_bytes(
                        &image.definition,
                    )
            })
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(crate) fn new(
        device: &wgpu::Device,
        source: Arc<PreparedRaster>,
        input: &AuthoredPhotograph,
        target: OutputTarget,
        previous: Option<&Arc<Self>>,
    ) -> Result<Arc<Self>, Error> {
        if source.spec.is_inspection() {
            return Err(Error::Gpu("physical-view source is stale".into()));
        }
        Self::prepare(
            device,
            source,
            input,
            target,
            previous,
            PhotographRequest::Fixture(input.clone()),
        )
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(crate) fn inspection(
        device: &wgpu::Device,
        source: Arc<PreparedRaster>,
        input: &AuthoredPhotograph,
        target: OutputTarget,
        previous: Option<&Arc<Self>>,
    ) -> Result<Arc<Self>, Error> {
        if !source.spec.is_inspection() {
            return Err(Error::Gpu(
                "physical-view source inspection identity differs".into(),
            ));
        }
        Self::prepare(
            device,
            source,
            input,
            target,
            previous,
            PhotographRequest::Fixture(input.clone()),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_from_retained(
        queue: &crate::gpu::submission::Queue,
        source: Arc<PreparedRaster>,
        capture: PhotographRequest,
        field: Option<Arc<GpuFlatField>>,
        looks: &crate::photographic::stages::look::Looks,
        transform: &crate::photographic::stages::display_rendering::Target,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<Self>, Error> {
        let device = source.context.device();
        let (definition, spec) = capture.retained_output(
            &device.limits(),
            &source.definition,
            field,
            &source.spec,
            looks,
            transform,
        )?;
        let image = PreparedRaster::on_worker(
            source.context.clone(),
            source.kernels().clone(),
            spec,
            definition,
            queue,
            cancelled,
        )?;
        Self::from_image(device, image, capture, transform.output_target())
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    fn prepare(
        device: &wgpu::Device,
        source: Arc<PreparedRaster>,
        input: &AuthoredPhotograph,
        target: OutputTarget,
        previous: Option<&Arc<Self>>,
        capture: PhotographRequest,
    ) -> Result<Arc<Self>, Error> {
        let product = PreparedRaster::filter_fixture(
            &source,
            input,
            previous.and_then(|view| view.product.as_ref()),
        )?;
        let (looks, targets) = source
            .fixture_display
            .as_ref()
            .expect("authored view fixture");
        let endpoint = capture.display(product.definition.clone(), looks, targets.get(target))?;
        Self::from_value(device, product, capture, target, endpoint)
    }

    pub(crate) fn from_image(
        device: &wgpu::Device,
        product: Arc<PreparedRaster>,
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> Result<Arc<Self>, Error> {
        let endpoint = product.definition.clone();
        Self::from_value(device, product, capture, target, endpoint)
    }

    fn from_value(
        device: &wgpu::Device,
        product: Arc<PreparedRaster>,
        capture: PhotographRequest,
        target: OutputTarget,
        endpoint: crate::evaluation::Value,
    ) -> Result<Arc<Self>, Error> {
        let [width, height] = product.spec.frame().output;
        let image = Arc::new(pollster::block_on(DisplayTexture::new(
            device, width, height, target,
        ))?);
        let recording = crate::evaluation::recorded_image::Texture::new(
            &product.context,
            device,
            product.supplied()?,
            endpoint,
            &image.linear,
        )?;
        Ok(Arc::new(Self {
            image,
            spec: product.spec.clone(),
            capture,
            target,
            product: Some(product),
            recording: Some(recording),
            composite: None,
            submitted: Mutex::new(false),
            complete: Arc::new(AtomicBool::new(false)),
        }))
    }

    pub(crate) fn reference(
        image: Arc<DisplayTexture>,
        spec: SourceRequest,
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> Arc<Self> {
        Arc::new(Self {
            image,
            spec,
            capture,
            target,
            product: None,
            recording: None,
            composite: None,
            submitted: Mutex::new(true),
            complete: Arc::new(AtomicBool::new(true)),
        })
    }

    pub(crate) fn matches_capture(
        &self,
        spec: &SourceRequest,
        capture: &PhotographRequest,
        target: OutputTarget,
    ) -> bool {
        self.spec == *spec && self.target == target && self.capture == *capture
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ))]
    pub(crate) fn matches(
        &self,
        spec: &SourceRequest,
        processing: &AuthoredPhotograph,
        target: OutputTarget,
    ) -> bool {
        self.matches_capture(
            spec,
            &PhotographRequest::Fixture(processing.clone()),
            target,
        )
    }

    pub(crate) fn product(&self) -> Option<&Arc<PreparedRaster>> {
        self.product.as_ref()
    }

    pub(crate) fn uses_image(&self, value: &Arc<PreparedRaster>) -> bool {
        self.product
            .as_ref()
            .is_some_and(|image| Arc::ptr_eq(image, value))
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render",
        feature = "ocio-reference"
    ))]
    pub fn same_source_as(&self, other: &Self) -> bool {
        use crate::evaluation::{BufferImage, ImageLayout, ImageValue};
        if !self.same_source_definition_as(other) {
            return false;
        }
        let Some((a, b)) = self.product.as_ref().zip(other.product.as_ref()) else {
            return false;
        };
        if a.pixels == b.pixels
            || crate::photographic::graph::authoring::shares_resident_camera(
                &a.definition,
                &b.definition,
            )
        {
            return true;
        }
        let inputs = |view: &PreparedRaster| -> Vec<Arc<ImageValue>> {
            let BufferImage::Produced(pixels) = &view.pixels else {
                return Vec::new();
            };
            let scope = view.context.materializations();
            let observed = pixels.image.used_inputs();
            view.definition
                .ancestors()
                .filter(|node| {
                    // A common generated field alone cannot establish source reuse.
                    node.ancestors().any(|input| input.source().is_some())
                })
                .filter_map(|node| {
                    node.output(node.domain().bounds.unwrap_or(pixels.descriptor.region))
                        .ok()
                })
                .filter_map(|output| output.identity().cloned())
                .flat_map(|key| scope.ready::<ImageLayout>(&key))
                .filter(|stored| {
                    let candidate = Arc::downgrade(&stored.image);
                    observed.iter().any(|input| input.ptr_eq(&candidate))
                })
                .map(|stored| stored.image)
                .collect()
        };
        let a = inputs(a);
        let b = inputs(b);
        a.iter()
            .any(|left| b.iter().any(|right| Arc::ptr_eq(left, right)))
    }

    #[cfg(all(
        test,
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render",
        feature = "ocio-reference"
    ))]
    pub fn same_source_definition_as(&self, other: &Self) -> bool {
        self.product
            .as_ref()
            .zip(other.product.as_ref())
            .is_some_and(|(a, b)| {
                if !a.spec.same_acquisition(&b.spec)
                    || self.capture.is_inspection() != other.capture.is_inspection()
                {
                    return false;
                }
                a.definition.ancestors().any(|left| {
                    let operation = left.operation().as_ref() as &dyn std::any::Any;
                    (left.source().is_some()
                        || operation.is::<crate::photographic::graph::operations::ResidentCamera>())
                        && b.definition
                            .ancestors()
                            .any(|right| left.same_definition(right))
                })
            })
    }

    pub fn in_flight(&self) -> bool {
        *self.submitted.lock().unwrap() && !self.complete.load(Ordering::Acquire)
    }

    /// Submit the view and any unsubmitted inputs before their first draw.
    /// Each new submission marks its view complete before invoking `wake`.
    /// The callback may run under the queue lock: signal only, without holding GPU leases
    /// or re-entering submission, surface configuration, or device polling.
    pub(crate) fn ensure_submitted(
        self: &Arc<Self>,
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        wake: &(impl Fn() + Clone + Send + 'static),
    ) {
        let mut submitted = self.submitted.lock().unwrap();
        if *submitted {
            return;
        }

        let mut pending = self.product.as_ref().map(|image| image.recording());
        let mut encoder = device.create_command_encoder(&Default::default());
        if let Some(composite) = &self.composite {
            composite.ensure_parents(device, queue, wake);
            composite.encode(&mut encoder, &self.image);
        } else {
            let graded = self.product.as_ref().expect("unsubmitted working view");
            if let Some(commands) = pending.as_ref().and_then(|recording| recording.as_ref()) {
                commands
                    .encode_result(device, &mut encoder, &graded.pixels)
                    .expect("validated image recording");
            }
            let binding = self.recording.as_ref().unwrap();
            binding
                .encode(device, &mut encoder)
                .expect("validated physical-view reference composition");
        }

        // Submitted bindings own their native versions until completion.
        let complete = self.complete.clone();
        let started = std::time::Instant::now();
        let repairs = self
            .capture
            .recipe()
            .map_or(0, |recipe| recipe.repairs.len());
        if repairs > 0 {
            log::info!(repairs = repairs; "working_colour_submitted");
        }
        let wake = wake.clone();
        queue.submit_with_completion([encoder.finish()], move || {
            complete.store(true, Ordering::Release);
            if repairs > 0 {
                log::info!(
                    repairs = repairs,
                    seconds = started.elapsed().as_secs_f64();
                    "working_colour_complete"
                );
            }
            wake();
        });

        // Submission, not encoder creation, initializes the cache.
        if let Some(graded) = &self.product {
            if let Some(commands) = pending.as_mut().and_then(|recording| recording.take()) {
                commands.submitted();
            }
            graded.pixels.submitted(&graded.context.materializations());
        }
        *submitted = true;
    }

    /// Map a new visible frame into the retained result while original support is being replaced.
    pub fn mapping(&self, frame: FrameRaster) -> TextureMapping {
        composite::mapping(self.spec.frame(), frame)
    }
}

#[cfg(test)]
mod headless_tests;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod tests;
