//! Immutable physical-view acquisition and rendering. Originals remain reference/export authority.

use crate::Error;
use crate::evaluation::{Completion, GpuImage, Value};
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use crate::grade::GradingSnapshot;
#[cfg(test)]
use crate::photographic::camera::ProcessingSource;
use crate::photographic::graph::request::PhotographRequest;
#[cfg(test)]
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
use crate::scan::CapturedSource;
use crate::{
    frame_raster::FrameRaster,
    geometry::TextureMapping,
    rendering::OutputTarget,
    rendering::preview::{DisplayTexture, Draw, Presentation},
};
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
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
#[cfg(test)]
mod raster;
pub(super) mod rendering;
mod storage;

use crate::photographic::graph::view_source::SourceRequest;
use storage::uniform;

pub use composite::ViewCompositor;

#[cfg(test)]
fn underlay_frame(detail: FrameRaster) -> Result<FrameRaster, Error> {
    let mut frame = FrameRaster::full(detail.composition)?;
    // Navigation needs broad coverage, not the detail frame's pixel density.
    let scale = (f64::from(frame.output[0].max(frame.output[1])) / 1024.).max(1.);
    frame.output = frame.output.map(|n| (f64::from(n) / scale).ceil() as u32);
    Ok(frame)
}

#[cfg(test)]
pub(crate) use raster::PreparedRaster;

/// Target-linear output for one captured request.
pub struct DisplayFrame {
    pub(crate) image: Arc<DisplayTexture>,
    pub(crate) spec: SourceRequest,
    pub(crate) capture: PhotographRequest,
    pub(crate) target: OutputTarget,
    origin: Origin,
    #[cfg(test)]
    product: Option<Arc<PreparedRaster>>,
}

enum Origin {
    Photograph {
        definition: Value,
        pixels: GpuImage,
    },
    Reference,
    Navigation(composite::Composite),
    #[cfg(test)]
    Fixture {
        recording: crate::rendering::recorded_image::Texture,
        submitted: OnceLock<Completion>,
    },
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

    /// Compose navigation coverage before paint. The wake callback may run under the queue lock;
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

    pub fn matches_camera(&self, source: &crate::scan::CapturedSource) -> bool {
        self.spec.identity
            == crate::photographic::camera::identity::Identity::camera(source.identity())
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
        self.definition().is_some_and(|definition| {
            crate::photographic::graph::authoring::has_correction(definition, field)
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
    pub fn look_id(&self) -> Option<crate::colour_treatments::LutId> {
        crate::colour_treatments::LutChain::ordered_id(
            self.look_resources().iter().map(|lut| lut.id()),
        )
    }

    pub fn texture(&self) -> &Arc<DisplayTexture> {
        &self.image
    }

    fn definition(&self) -> Option<&Value> {
        match &self.origin {
            Origin::Photograph { definition, .. } => Some(definition),
            #[cfg(test)]
            Origin::Fixture { recording, .. } => Some(recording.endpoint()),
            _ => None,
        }
    }

    pub fn look_resources(&self) -> Vec<Arc<crate::photographic::stages::look::Lut>> {
        self.definition()
            .map(crate::photographic::stages::look::applied_luts)
            .unwrap_or_default()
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
        let scene = looks.apply(product.definition.clone(), input.luts())?;
        let endpoint = targets.get(target).apply(scene)?;
        Self::from_value(device, product, capture, target, endpoint)
    }

    pub(super) fn evaluated(
        device: &wgpu::Device,
        spec: SourceRequest,
        capture: PhotographRequest,
        target: OutputTarget,
        definition: Value,
        pixels: GpuImage,
    ) -> Arc<Self> {
        let texture = pixels
            .texture()
            .expect("display request includes a texture");
        Arc::new(Self {
            image: Arc::new(DisplayTexture::from_texture(
                device,
                texture.clone(),
                target,
            )),
            spec,
            capture,
            target,
            origin: Origin::Photograph { definition, pixels },
            #[cfg(test)]
            product: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn from_image(
        device: &wgpu::Device,
        product: Arc<PreparedRaster>,
        capture: PhotographRequest,
        target: OutputTarget,
    ) -> Result<Arc<Self>, Error> {
        let endpoint = product.definition.clone();
        Self::from_value(device, product, capture, target, endpoint)
    }

    #[cfg(test)]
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
        let recording = crate::rendering::recorded_image::Texture::new(
            product.context(),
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
            origin: Origin::Fixture {
                recording,
                submitted: OnceLock::new(),
            },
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
            origin: Origin::Reference,
            #[cfg(test)]
            product: None,
        })
    }

    #[cfg(test)]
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

    #[cfg(test)]
    pub(in crate::rendering::preview) fn evaluated_image(&self) -> (&Value, &GpuImage) {
        let Origin::Photograph { definition, pixels } = &self.origin else {
            panic!("expected an evaluated photograph");
        };
        (definition, pixels)
    }

    /// Only outstanding submission work, independent of the frame's lifetime.
    pub fn completion(&self) -> Completion {
        match &self.origin {
            Origin::Photograph { pixels, .. } => Some(pixels.completion()),
            Origin::Reference => None,
            Origin::Navigation(composite) => composite.submitted.get(),
            #[cfg(test)]
            Origin::Fixture { submitted, .. } => submitted.get(),
        }
        .cloned()
        .unwrap_or_default()
    }

    pub fn in_flight(&self) -> bool {
        self.completion().in_flight()
    }

    /// Working images are already submitted. Only navigation composes at draw time.
    pub(crate) fn ensure_submitted(
        &self,
        device: &wgpu::Device,
        queue: &crate::gpu::submission::Queue,
        wake: &(impl Fn() + Clone + Send + 'static),
    ) {
        match &self.origin {
            Origin::Navigation(composite) => composite.prepare(device, queue, &self.image, wake),
            #[cfg(test)]
            Origin::Fixture {
                recording,
                submitted,
            } => {
                submitted.get_or_init(|| {
                    let (completion, finish) = Completion::pending();
                    let wake = wake.clone();
                    self.product
                        .as_ref()
                        .unwrap()
                        .image
                        .submit(
                            queue,
                            |encoder| recording.encode(device, encoder).map_err(Into::into),
                            || {
                                move || {
                                    finish();
                                    wake();
                                }
                            },
                        )
                        .unwrap();
                    completion
                });
            }
            _ => {}
        }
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
