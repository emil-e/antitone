use crate::Error;

use crate::evaluation::Value;
use crate::frame_raster::FrameRaster;
use crate::geometry::TextureMapping;
#[cfg(all(feature = "raw", feature = "project"))]
use crate::gpu::submission::Queue;
use crate::photographic::parameters::ProcessingParameters;
use crate::rendering::preview::{CameraCalculation, DisplayTexture};
#[cfg(all(feature = "raw", feature = "project"))]
use crate::rendering::preview::{DisplayFrame, PaintedFrame};
use crate::scopes::BINS;
use crate::scopes::Basis;
use crate::scopes::PLANE_LEN;
use crate::scopes::Plot;
use crate::scopes::Settings;
use std::sync::{Arc, Mutex, Weak};
use wgpu::util::DeviceExt;

mod vector;
pub use vector::display_vectorscope;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Parameters {
    size: [u32; 4],
    luma_gain: [f32; 4],
    direction_extent: [f32; 4],
    uv_x: [f32; 4],
    uv_y: [f32; 4],
}

impl Parameters {
    fn new(size: [u32; 2], mapping: TextureMapping, settings: Settings) -> Self {
        let basis = Basis::new(settings.target);
        Self {
            size: [
                size[0],
                size[1],
                match settings.plot {
                    Plot::Rgb => 0,
                    Plot::Luma => 1,
                    Plot::Vector => 2,
                },
                settings.target.peak_nits(),
            ],
            luma_gain: [
                basis.luma.x as f32,
                basis.luma.y as f32,
                basis.luma.z as f32,
                settings.amplification as f32,
            ],
            direction_extent: [
                basis.blue_direction.x as f32,
                basis.blue_direction.y as f32,
                (basis.extent / settings.amplification as f64) as f32,
                0.,
            ],
            uv_x: [
                mapping.origin[0],
                mapping.origin[1],
                mapping.x_axis[0],
                mapping.x_axis[1],
            ],
            uv_y: [mapping.y_axis[0], mapping.y_axis[1], 0., 0.],
        }
    }
}

#[derive(Clone)]
struct Key {
    #[cfg(all(feature = "raw", feature = "project"))]
    rendered_source: Option<(crate::photographic::graph::view_source::SourceRequest, bool)>,
    image: Weak<DisplayTexture>,
    calculation: Option<crate::evaluation::value::WeakValue>,

    settings: Settings,
    frame: FrameRaster,
    mapping: TextureMapping,
}

fn accumulation_settings(mut settings: Settings) -> Settings {
    if settings.plot == Plot::Luma {
        settings.plot = Plot::Rgb;
    }
    settings
}

impl Key {
    fn new(
        image: &Arc<CameraCalculation>,
        root: &Value,
        frame: FrameRaster,
        settings: Settings,
    ) -> Self {
        let canonical = image
            .prepared_definition()
            .filter(|old| old.same_definition(root))
            .unwrap_or_else(|| root.clone());
        Self {
            #[cfg(all(feature = "raw", feature = "project"))]
            rendered_source: None,
            image: Arc::downgrade(image.texture()),
            calculation: Some(canonical.downgrade()),

            settings: accumulation_settings(settings),
            frame,
            mapping: frame.composition.texture_mapping(
                frame.min,
                frame.max,
                frame.composition.area(),
            ),
        }
    }

    #[cfg(all(feature = "raw", feature = "project"))]
    fn rendered(
        view: &DisplayFrame,
        frame: FrameRaster,
        mapping: TextureMapping,
        settings: Settings,
    ) -> Self {
        Self {
            rendered_source: Some((view.spec.clone(), view.capture.is_inspection())),
            image: Arc::downgrade(&view.image),
            calculation: None,

            settings: accumulation_settings(settings),
            frame,
            mapping,
        }
    }

    fn matches(&self, request: &Self) -> bool {
        self.can_hold(request)
            && self.image.ptr_eq(&request.image)
            && self.frame == request.frame
            && self.mapping == request.mapping
            && match (&self.calculation, &request.calculation) {
                (None, None) => true,
                (Some(a), Some(b)) => a
                    .upgrade()
                    .zip(b.upgrade())
                    .is_some_and(|(a, b)| a.same_definition(&b)),
                _ => false,
            }
    }

    fn can_hold(&self, request: &Self) -> bool {
        let same_source = self.image.ptr_eq(&request.image);
        #[cfg(all(feature = "raw", feature = "project"))]
        let same_source = match (&self.rendered_source, &request.rendered_source) {
            (Some((a, a_inspection)), Some((b, b_inspection))) => {
                a_inspection == b_inspection && a.same_source(b)
            }
            (None, None) => same_source,
            _ => false,
        };
        same_source
            && self.settings == request.settings
            && self.frame.composition == request.frame.composition
    }
}

struct Prepared {
    key: Key,
    plot: Plot,
    group: Option<wgpu::BindGroup>,
    result: Option<Result<(), String>>,
}

#[derive(Default)]
struct ReductionState {
    prepared: Option<Prepared>,
    // The command's completion callback owns the flight, even when the plot is hidden.
    pending: Weak<()>,
}

impl ReductionState {
    fn finish(&mut self, flight: &Arc<()>, result: Result<(), String>) {
        if !self.pending.ptr_eq(&Arc::downgrade(flight)) {
            return;
        }
        self.pending = Weak::new();
        if let Some(prepared) = &mut self.prepared {
            if result.is_err() {
                prepared.group = None;
            }
            prepared.result = Some(result);
        }
    }
}

pub struct GpuScopes {
    reduce: wgpu::ComputePipeline,
    display: wgpu::RenderPipeline,
    pub bins: wgpu::Buffer,
    pub totals: wgpu::Buffer,
    state: Arc<Mutex<ReductionState>>,
    reductions: std::sync::atomic::AtomicU64,
}

impl GpuScopes {
    pub async fn new(device: &wgpu::Device) -> Result<Self, Error> {
        let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let bins = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scope density bins"),
            size: (PLANE_LEN * 4 * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let totals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scope sample totals"),
            size: u64::from(BINS + 1) * 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let buffer = |binding, visibility, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            count: None,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        };
        let reduce_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scope reduction layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    count: None,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                },
                buffer(
                    1,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Uniform,
                ),
                buffer(
                    2,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Storage { read_only: false },
                ),
                buffer(
                    3,
                    wgpu::ShaderStages::COMPUTE,
                    wgpu::BufferBindingType::Storage { read_only: false },
                ),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("visible-frame scope reduction"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("gpu_scopes/texture.wgsl"),
                    include_str!("gpu_scopes/reduce.wgsl")
                )
                .into(),
            ),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&reduce_layout)],
            immediate_size: 0,
        });
        let reduce = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("visible-frame scope reduction"),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("reduce"),
            compilation_options: Default::default(),
            cache: None,
        });
        let draw_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scope display layout"),
            entries: &[
                buffer(
                    0,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BufferBindingType::Storage { read_only: true },
                ),
                buffer(
                    1,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BufferBindingType::Storage { read_only: true },
                ),
                buffer(
                    2,
                    wgpu::ShaderStages::FRAGMENT,
                    wgpu::BufferBindingType::Uniform,
                ),
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scope density display"),
            source: wgpu::ShaderSource::Wgsl(
                concat!(
                    include_str!("gpu_scopes/density.wgsl"),
                    include_str!("gpu_scopes/display.wgsl")
                )
                .into(),
            ),
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&draw_layout)],
            immediate_size: 0,
        });
        let display = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scope density display"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fragment"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba16Float,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: Default::default(),
            depth_stencil: None,
            multisample: Default::default(),
            multiview_mask: None,
            cache: None,
        });
        if let Some(error) = scope.pop().await {
            return Err(Error::Gpu(error.to_string()));
        }
        Ok(Self {
            reduce,
            display,
            bins,
            totals,
            state: Arc::default(),
            reductions: Default::default(),
        })
    }

    /// Input is the complete final-frame linear-target raster, never a regional settled image.
    pub fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::Texture,
        settings: Settings,
    ) -> Result<wgpu::BindGroup, Error> {
        self.encode_mapped(
            device,
            encoder,
            frame,
            [frame.width(), frame.height()],
            TextureMapping::IDENTITY,
            settings,
        )
    }

    /// Samples the requested composed frame from the rendered whole-active-area proxy.
    pub fn encode_frame(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        frame: FrameRaster,
        settings: Settings,
    ) -> Result<wgpu::BindGroup, Error> {
        let mapping =
            frame
                .composition
                .texture_mapping(frame.min, frame.max, frame.composition.area());
        self.encode_mapped(device, encoder, source, frame.output, mapping, settings)
    }

    fn encode_mapped(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        source: &wgpu::Texture,
        size: [u32; 2],
        mapping: TextureMapping,
        settings: Settings,
    ) -> Result<wgpu::BindGroup, Error> {
        settings.validate(size)?;
        if source.format() != wgpu::TextureFormat::Rgba32Float {
            return Err(Error::InvalidParameter(
                "scopes require a linear-target float raster",
            ));
        }
        let uniform = Self::uniform(device, size, mapping, settings);
        let view = source.create_view(&Default::default());
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scope reduction resources"),
            layout: &self.reduce.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: uniform.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: self.bins.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.totals.as_entire_binding(),
                },
            ],
        });
        encoder.clear_buffer(&self.bins, 0, None);
        encoder.clear_buffer(&self.totals, 0, None);
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.reduce);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(size[0].div_ceil(16), size[1].div_ceil(16), 1);
        }
        self.reductions
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Ok(self.draw_group(device, &uniform))
    }

    fn uniform(
        device: &wgpu::Device,
        size: [u32; 2],
        mapping: TextureMapping,
        settings: Settings,
    ) -> wgpu::Buffer {
        let parameters = Parameters::new(size, mapping, settings);
        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("scope target and plot parameters"),
            contents: bytemuck::bytes_of(&parameters),
            usage: wgpu::BufferUsages::UNIFORM,
        })
    }

    fn draw_group(&self, device: &wgpu::Device, uniform: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scope display resources"),
            layout: &self.display.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.bins.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: self.totals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: uniform.as_entire_binding(),
                },
            ],
        })
    }

    pub fn reduction_count(&self) -> u64 {
        self.reductions.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub fn status(
        &self,
        image: &Arc<CameraCalculation>,
        parameters: ProcessingParameters,
        frame: FrameRaster,
        settings: Settings,
    ) -> Option<Result<(), String>> {
        let root = image
            .inspection(parameters, None)
            .and_then(|prefix| image.output(prefix, &Default::default()))
            .ok()?;
        self.status_calculation(image, &root, frame, settings)
    }

    pub fn status_calculation(
        &self,
        image: &Arc<CameraCalculation>,
        calculation: &Value,
        frame: FrameRaster,
        settings: Settings,
    ) -> Option<Result<(), String>> {
        self.status_for(&Key::new(image, calculation, frame, settings))
    }

    #[cfg(all(feature = "raw", feature = "project"))]
    pub(crate) fn status_mapped_rendered(
        &self,
        view: &DisplayFrame,
        frame: FrameRaster,
        mapping: TextureMapping,
        settings: Settings,
    ) -> Option<Result<(), String>> {
        self.status_for(&Key::rendered(view, frame, mapping, settings))
    }

    fn status_for(&self, key: &Key) -> Option<Result<(), String>> {
        self.state
            .lock()
            .unwrap()
            .prepared
            .as_ref()
            .filter(|prepared| prepared.key.matches(key))?
            .result
            .clone()
    }

    pub fn invalidate(&self) {
        self.state.lock().unwrap().prepared = None;
    }

    pub fn paint(&self, pass: &mut wgpu::RenderPass<'static>, group: &wgpu::BindGroup) {
        pass.set_pipeline(&self.display);
        pass.set_bind_group(0, group, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(all(test, feature = "raw", feature = "project"))]
pub(crate) mod testing;

enum ScopeSource {
    Camera {
        image: Arc<CameraCalculation>,
        root: Value,
    },
    #[cfg(all(feature = "raw", feature = "project"))]
    Frame {
        view: Arc<DisplayFrame>,
        mapping: TextureMapping,
        queue: Queue,
    },
}

/// One reduction and plot request, independent of the desktop callback that drives it.
pub struct ScopeRequest {
    source: ScopeSource,
    frame: FrameRaster,
    settings: Settings,
}

impl ScopeRequest {
    pub fn camera(
        image: Arc<CameraCalculation>,
        root: Value,
        frame: FrameRaster,
        settings: Settings,
    ) -> Result<Self, Error> {
        image.require_calculation(&root)?;
        Ok(Self {
            source: ScopeSource::Camera { image, root },
            frame,
            settings,
        })
    }

    #[cfg(all(feature = "raw", feature = "project"))]
    pub(crate) fn display_frame(
        view: Arc<DisplayFrame>,
        frame: FrameRaster,
        mapping: TextureMapping,
        settings: Settings,
        queue: Queue,
    ) -> Self {
        Self {
            source: ScopeSource::Frame {
                view,
                mapping,
                queue,
            },
            frame,
            settings,
        }
    }
}

fn sample_size(visible: [u32; 2]) -> [u32; 2] {
    let scale = (f64::from(visible[0].max(visible[1])) / 1024.).max(1.);
    visible.map(|v| (f64::from(v) / scale).ceil() as u32)
}

/// The bounded raster of the actual canvas binding, for both status and drawing.
#[cfg(all(feature = "raw", feature = "project"))]
pub struct ScopeImage {
    pub(crate) view: Arc<DisplayFrame>,
    pub(crate) frame: FrameRaster,
    pub(crate) mapping: TextureMapping,
}

#[cfg(all(feature = "raw", feature = "project"))]
impl ScopeImage {
    pub fn from_paint(painted: &PaintedFrame) -> Self {
        let mut frame = painted.view().frame();
        frame.output = sample_size(painted.size()).map(|v| v.max(1));
        Self {
            view: painted.view().clone(),
            frame,
            mapping: painted.mapping(),
        }
    }

    /// The original display binding; the scope raster can be smaller than its canvas.
    pub fn view(&self) -> &Arc<DisplayFrame> {
        &self.view
    }

    pub fn mapping(&self) -> TextureMapping {
        self.mapping
    }

    pub fn target(&self) -> crate::rendering::OutputTarget {
        self.view.target()
    }

    pub fn frame(&self) -> FrameRaster {
        self.frame
    }

    pub fn request(&self, mut settings: Settings, queue: Queue) -> ScopeRequest {
        settings.target = self.target();
        ScopeRequest::display_frame(self.view.clone(), self.frame, self.mapping, settings, queue)
    }

    pub fn status(&self, gpu: &GpuScopes, mut settings: Settings) -> Option<Result<(), String>> {
        settings.target = self.target();
        gpu.status_mapped_rendered(&self.view, self.frame, self.mapping, settings)
    }
}

/// The compatible trace (if any) and whether its execution still needs polling.
pub struct ScopeDraw {
    pub(crate) group: Option<wgpu::BindGroup>,
    pub(crate) poll_again: bool,
    pipeline: wgpu::RenderPipeline,
}

impl ScopeDraw {
    pub fn poll_again(&self) -> bool {
        self.poll_again
    }

    pub fn paint(&self, pass: &mut wgpu::RenderPass<'static>) {
        if let Some(group) = &self.group {
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        }
    }
}

impl GpuScopes {
    /// Record the current reduction if possible and select a compatible trace.
    /// The wake callback only signals its caller; GPU callbacks may invoke it under
    /// the queue lock. Callers with work still in flight arrange another poll.
    pub fn prepare(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        request: &ScopeRequest,
        wake: &(impl Fn() + Clone + Send + 'static),
    ) -> ScopeDraw {
        let (key, texture) = match &request.source {
            ScopeSource::Camera { image, root } => {
                image
                    .prepare_calculation(device, encoder, root)
                    .expect("validated rendering resources");
                (
                    Key::new(image, root, request.frame, request.settings),
                    image.texture(),
                )
            }
            #[cfg(all(feature = "raw", feature = "project"))]
            ScopeSource::Frame {
                view,
                mapping,
                queue,
            } => {
                view.ensure_submitted(device, queue, wake);
                (
                    Key::rendered(view, request.frame, *mapping, request.settings),
                    &view.image,
                )
            }
        };
        let mut state = self.state.lock().unwrap();
        let pending = state.pending.upgrade().is_some();
        if !pending && state.prepared.as_ref().is_some_and(|p| p.result.is_none()) {
            // An abandoned encoder cannot leave its bins available for reuse.
            state.prepared = None;
        }
        let matches = state
            .prepared
            .as_ref()
            .is_some_and(|prepared| prepared.key.matches(&key));
        // Let completion wake the caller to supply its latest demand.
        if !matches && !pending {
            let encoded = self.encode_mapped(
                device,
                encoder,
                &texture.linear,
                key.frame.output,
                key.mapping,
                request.settings,
            );
            let (group, result) = match encoded {
                Ok(group) => {
                    let flight = Arc::new(());
                    state.pending = Arc::downgrade(&flight);
                    let state = Arc::downgrade(&self.state);
                    let wake = wake.clone();
                    encoder.on_submitted_work_done(move || {
                        if let Some(state) = state.upgrade() {
                            state.lock().unwrap().finish(&flight, Ok(()));
                            wake();
                        }
                    });
                    (Some(group), None)
                }
                Err(error) => {
                    wake();
                    (None, Some(Err(error.to_string())))
                }
            };
            state.prepared = Some(Prepared {
                key: key.clone(),
                plot: request.settings.plot,
                group,
                result,
            });
        }
        let group = state.prepared.as_mut().and_then(|prepared| {
            // Keep the previous trace during compatible grade/navigation updates.
            // Its bins and normalization stay together.
            if !prepared.key.can_hold(&key) {
                return None;
            }
            if prepared.plot != request.settings.plot && prepared.group.is_some() {
                let uniform = Self::uniform(
                    device,
                    prepared.key.frame.output,
                    TextureMapping::IDENTITY,
                    request.settings,
                );
                prepared.group = Some(self.draw_group(device, &uniform));
                prepared.plot = request.settings.plot;
            }
            prepared.group.clone()
        });
        let flight = state.pending.upgrade();
        drop(state);
        let poll_again = flight.is_some_and(|flight| {
            if let Err(error) = device.poll(wgpu::PollType::Poll) {
                self.state
                    .lock()
                    .unwrap()
                    .finish(&flight, Err(format!("Scope GPU polling failed: {error}")));
                wake();
                false
            } else {
                true
            }
        });
        ScopeDraw {
            group,
            poll_again,
            pipeline: self.display.clone(),
        }
    }
}

#[cfg(all(test, feature = "raw", feature = "project"))]
mod tests {
    use super::*;
    use crate::geometry::Composition;
    use crate::photographic::graph::{request::PhotographRequest, view_source::SourceRequest};
    use crate::rendering::OutputTarget;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn mapped_scope_reductions_coalesce_without_a_painter() {
        let (device, queue) = crate::gpu::test_device();
        let target = OutputTarget::Srgb;
        let image =
            Arc::new(pollster::block_on(DisplayTexture::new(&device, 4, 2, target)).unwrap());
        let covered = [0.25_f32, 0.1, 0.5, 1.];
        let missing = [0.; 4];
        let pixels = [
            covered, covered, missing, missing, covered, covered, covered, covered,
        ];
        queue.write_texture(
            image.linear.as_image_copy(),
            bytemuck::cast_slice(&pixels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4 * 16),
                rows_per_image: Some(2),
            },
            image.linear.size(),
        );
        let composition =
            Composition::new([0, 0, 4, 2].into(), Default::default(), Default::default()).unwrap();
        let full = FrameRaster::full(composition).unwrap();
        let view = DisplayFrame::reference(
            image,
            SourceRequest::for_frame(full).unwrap(),
            PhotographRequest::inspection(ProcessingParameters::source()).unwrap(),
            target,
        );
        let visible = FrameRaster {
            output: [2, 2],
            ..full
        };
        let settings = Settings {
            plot: Plot::Rgb,
            target,
            ..Default::default()
        };
        let gpu = pollster::block_on(GpuScopes::new(&device)).unwrap();
        let left = TextureMapping::from([0., 0., 0.5, 1.]);
        let right = TextureMapping::from([0.5, 0., 0.5, 1.]);
        let request = |mapping| {
            ScopeRequest::display_frame(view.clone(), visible, mapping, settings, queue.clone())
        };
        let status = |mapping| gpu.status_mapped_rendered(&view, visible, mapping, settings);
        let (sent, received) = mpsc::channel();
        let wake = move || {
            let _ = sent.send(());
        };
        let submit = |encoder: wgpu::CommandEncoder| {
            let submission = queue.submit([encoder.finish()]);
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(Duration::from_secs(10)),
                })
                .unwrap();
            received
                .try_recv()
                .expect("completion must wake the consumer");
            assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
        };

        let mut encoder = device.create_command_encoder(&Default::default());
        let earlier = gpu.prepare(&device, &mut encoder, &request(left), &wake);
        assert!(earlier.poll_again && earlier.group.is_some());
        let latest = gpu.prepare(&device, &mut encoder, &request(right), &wake);
        assert!(latest.poll_again);
        assert_eq!(latest.group, earlier.group, "hold the compatible trace");
        assert_eq!(gpu.reduction_count(), 1, "don't queue a second reduction");
        assert_eq!(status(right), None);
        assert_eq!(received.try_recv(), Err(mpsc::TryRecvError::Empty));
        submit(encoder);
        assert_eq!(status(left), Some(Ok(())));
        assert_eq!(
            status(right),
            None,
            "the held trace is not the current result"
        );
        assert_eq!(
            testing::sample_count(&device, &queue, &gpu, settings.plot),
            4
        );

        let mut encoder = device.create_command_encoder(&Default::default());
        let next = gpu.prepare(&device, &mut encoder, &request(right), &wake);
        assert!(next.group.is_some());
        assert_eq!(gpu.reduction_count(), 2);
        submit(encoder);
        assert_eq!(status(right), Some(Ok(())));
        assert_eq!(
            testing::sample_count(&device, &queue, &gpu, settings.plot),
            2
        );

        let mut encoder = device.create_command_encoder(&Default::default());
        let cached = gpu.prepare(&device, &mut encoder, &request(right), &wake);
        assert_eq!(cached.group, next.group);
        assert!(
            !cached.poll_again,
            "an already completed trace needs no poll"
        );
        assert_eq!(gpu.reduction_count(), 2);
    }
}
