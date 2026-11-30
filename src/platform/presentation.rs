use std::{
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use winit::{dpi::PhysicalSize, window::Window};

use super::{
    host::Result,
    latency::{Frame as Timing, Trace},
    native::NativePresentation,
};
use crate::{application::UiContext, color::OutputTarget, gpu::submission::Queue};

mod bridge;
use bridge::{Bridge, StagedBridge};

/// The attachment shared by application paint callbacks and egui.
pub(super) const COMPOSITE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// A platform's matched surface and pixel conversion. Supported targets describe
/// what this output can carry, not the panel's physical gamut or luminance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Output {
    pub(super) formats: &'static [wgpu::TextureFormat],
    pub(super) color_space: wgpu::SurfaceColorSpace,
    pub(super) additional_targets: &'static [OutputTarget],
    pub(super) linear_srgb_to_composite: glam::DMat3,
    pub(super) conversion: Option<Conversion>,
}

impl Output {
    pub(super) fn select_target(self, requested: OutputTarget) -> OutputTarget {
        if requested == OutputTarget::Srgb || self.additional_targets.contains(&requested) {
            requested
        } else if self.additional_targets.contains(&OutputTarget::DisplayP3) {
            OutputTarget::DisplayP3
        } else {
            OutputTarget::Srgb
        }
    }

    fn update(self, next: Self, surface_invalidated: bool) -> OutputUpdate {
        let bridge_changed = match (self.conversion, next.conversion) {
            (Some(a), Some(b)) => !a.same_shader(b),
            (None, None) => false,
            _ => true,
        };
        if surface_invalidated
            || self.formats != next.formats
            || self.color_space != next.color_space
            || bridge_changed
        {
            OutputUpdate::Swapchain
        } else if self != next {
            OutputUpdate::NativeOnly
        } else {
            OutputUpdate::None
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Preview {
    pub(super) target: OutputTarget,
    pub(super) linear_srgb_to_composite: glam::DMat3,
}

#[derive(Debug, PartialEq, Eq)]
enum OutputUpdate {
    None,
    NativeOnly,
    Swapchain,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Conversion {
    pub(super) shader: &'static str,
    pub(super) fragment: &'static str,
    pub(super) scale: f32,
}

impl Conversion {
    fn same_shader(self, other: Self) -> bool {
        self.shader == other.shader && self.fragment == other.fragment
    }
}

pub(super) struct Frame<'a> {
    acquired: wgpu::SurfaceTexture,
    view: wgpu::TextureView,
    presentation: &'a WindowPresentation,
    pub(super) size: [u32; 2],
}

impl Frame<'_> {
    pub(super) fn composition(&self) -> &wgpu::TextureView {
        self.presentation
            .bridge
            .as_ref()
            .map_or(&self.view, StagedBridge::composition)
    }

    pub(super) fn finish(&self, encoder: &mut wgpu::CommandEncoder) {
        if let Some(bridge) = &self.presentation.bridge {
            bridge.draw(encoder, &self.view);
        }
    }

    pub(super) fn present(self) {
        self.presentation.window.pre_present_notify();
        self.presentation.queue.present(self.acquired);
    }
}

pub(super) struct WindowPresentation {
    native: NativePresentation,
    surface: Rc<wgpu::Surface<'static>>,
    window: Arc<Window>,
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    device: wgpu::Device,
    queue: Queue,
    config: wgpu::SurfaceConfiguration,
    bridge: Option<StagedBridge>,
    output: Output,
    preview: Option<Preview>,
    needs_configure: bool,
}

impl WindowPresentation {
    pub(super) fn new(
        window: Arc<Window>,
        instance: wgpu::Instance,
        surface: wgpu::Surface<'static>,
        adapter: wgpu::Adapter,
        device: wgpu::Device,
        queue: Queue,
    ) -> Result<Self> {
        let size = window.inner_size();
        let config = surface
            .get_default_config(&adapter, size.width.max(1), size.height.max(1))
            .ok_or("surface configuration unavailable")?;
        let native = NativePresentation::new();
        let output = native.initial_output();
        let mut presentation = Self {
            native,
            surface: Rc::new(surface),
            window,
            instance,
            adapter,
            device,
            queue,
            config,
            bridge: None,
            output,
            preview: None,
            needs_configure: true,
        };
        presentation.configure(size, None)?;
        Ok(presentation)
    }

    pub(super) fn window_moved(&mut self) {
        self.native.invalidate();
    }

    pub(super) fn window_resized(&mut self) {
        self.native.invalidate();
        self.needs_configure = true;
    }

    pub(super) fn begin<A>(
        &mut self,
        requested: OutputTarget,
        tasks: &UiContext<'_, A>,
        context: &egui::Context,
        trace: Option<&Trace>,
        timing: Option<&mut Timing>,
    ) -> Result<(Option<Preview>, Option<Frame<'_>>)> {
        let output =
            self.native
                .output(&self.window, &self.surface, &self.adapter, requested, tasks);
        let previous = std::mem::replace(&mut self.output, output);

        let preview = Preview {
            target: output.select_target(requested),
            linear_srgb_to_composite: output.linear_srgb_to_composite,
        };
        let changed = (self.preview.replace(preview) != Some(preview)).then_some(preview);
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            self.needs_configure = true;
            return Ok((changed, None));
        }
        let surface_invalidated = self.needs_configure
            || (self.config.width, self.config.height) != (size.width, size.height);
        match previous.update(output, surface_invalidated) {
            OutputUpdate::Swapchain => self.configure(size, trace)?,
            OutputUpdate::NativeOnly => {
                self.native
                    .configure(&self.surface, Some(previous), output)?
            }
            OutputUpdate::None => {}
        }
        match output.conversion {
            Some(conversion) => self
                .bridge
                .as_mut()
                .expect("configured conversion")
                .set_scale(&self.queue, conversion.scale),
            None => debug_assert!(self.bridge.is_none()),
        }
        let frame = self.acquire(context, timing)?;
        Ok((changed, frame))
    }

    fn configure(&mut self, size: PhysicalSize<u32>, trace: Option<&Trace>) -> Result<()> {
        if size.width == 0 || size.height == 0 {
            return Ok(());
        }
        let start = trace.map(|_| Instant::now());
        let output = self.output;
        let capabilities = self.surface.get_capabilities(&self.adapter);
        let format = output
            .formats
            .iter()
            .copied()
            .find(|&format| {
                if let Some(space) = output.color_space.to_color_spaces() {
                    capabilities.color_spaces(format).contains(space)
                } else {
                    capabilities.formats.contains(&format)
                }
            })
            .ok_or_else(|| {
                format!(
                    "unsupported presentation output: {:?} in {:?}",
                    output.formats, output.color_space
                )
            })?;
        self.config.format = format;
        self.config.view_formats = vec![format];
        self.config.color_space = output.color_space;
        self.config.width = size.width;
        self.config.height = size.height;
        log::debug!(format:? = format, color_space:? = output.color_space; "window_configured");

        self.queue.configure(&self.surface, &self.config);
        self.native.configure(&self.surface, None, output)?;
        if let Some(conversion) = output.conversion {
            let bridge = match self.bridge.take() {
                Some(staged) if staged.bridge.matches(format, conversion) => staged.bridge,
                _ => Bridge::new(&self.device, format, conversion),
            };
            self.bridge = Some(bridge.for_size(&self.device, size));
        } else {
            debug_assert_eq!(format, COMPOSITE_FORMAT);
            self.bridge = None;
        }
        self.needs_configure = false;
        if let Some((trace, start)) = trace.zip(start) {
            trace.configured(start, size.width, size.height);
        }
        Ok(())
    }

    fn acquire(
        &mut self,
        context: &egui::Context,
        mut timing: Option<&mut Timing>,
    ) -> Result<Option<Frame<'_>>> {
        if let Some(timing) = &mut timing {
            timing.acquire_start = Some(Instant::now());
        }
        use wgpu::CurrentSurfaceTexture as Acquired;
        let acquired = self.surface.get_current_texture();
        if let Some(timing) = timing {
            timing.acquire_end = Some(Instant::now());
            timing.acquire_status = match &acquired {
                Acquired::Success(_) => "success",
                Acquired::Suboptimal(_) => "suboptimal",
                Acquired::Outdated => "outdated",
                Acquired::Lost => "lost",
                Acquired::Timeout => "timeout",
                Acquired::Occluded => "occluded",
                Acquired::Validation => "validation",
            };
        }
        let acquired = match acquired {
            Acquired::Success(frame) => frame,
            Acquired::Suboptimal(frame) => {
                self.window_resized();
                frame
            }
            Acquired::Outdated => {
                self.window_resized();
                self.window.request_redraw();
                return Ok(None);
            }
            Acquired::Lost => {
                self.surface = Rc::new(self.instance.create_surface(self.window.clone())?);
                self.window_resized();
                self.window.request_redraw();
                return Ok(None);
            }
            Acquired::Timeout => {
                context.request_repaint_after(Duration::from_millis(16));
                return Ok(None);
            }
            Acquired::Occluded => return Ok(None),
            Acquired::Validation => return Err("surface acquisition validation failed".into()),
        };
        let view = acquired.texture.create_view(&Default::default());
        Ok(Some(Frame {
            acquired,
            view,
            presentation: self,
            size: [self.config.width, self.config.height],
        }))
    }
}

#[cfg(test)]
#[test]
fn native_output_changes_do_not_rebuild_a_valid_swapchain() {
    let ordinary = Output {
        formats: &[COMPOSITE_FORMAT],
        color_space: wgpu::SurfaceColorSpace::Auto,
        additional_targets: &[OutputTarget::DisplayP3],
        linear_srgb_to_composite: glam::DMat3::IDENTITY,
        conversion: None,
    };
    let extended = Output {
        additional_targets: &OutputTarget::ALL,
        ..ordinary
    };
    assert_eq!(ordinary.update(ordinary, false), OutputUpdate::None);
    assert_eq!(ordinary.update(extended, false), OutputUpdate::NativeOnly);
    assert_eq!(extended.update(ordinary, false), OutputUpdate::NativeOnly);
    assert_eq!(extended.update(extended, true), OutputUpdate::Swapchain);
    let other_encoding = Output {
        color_space: wgpu::SurfaceColorSpace::ExtendedSrgbLinear,
        ..ordinary
    };
    assert_eq!(
        ordinary.update(other_encoding, false),
        OutputUpdate::Swapchain
    );
}

#[cfg(all(test, feature = "editor", windows))]
mod tests;
