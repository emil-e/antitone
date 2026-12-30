use std::{rc::Rc, sync::Arc};

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplication, NSApplicationPresentationOptions, NSView, NSWindow};
use objc2_core_graphics::{CGColorSpace, kCGColorSpaceExtendedSRGB};
use objc2_foundation::NSString;
use winit::dpi::{LogicalPosition, LogicalSize};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;

use crate::{Error, application::UiContext, color::OutputTarget};

use super::presentation::{COMPOSITE_FORMAT, Output};
pub(crate) use super::termination::{
    Guard as QuitGuard, cancel_on_unwind as quit_cancel_on_unwind,
};

/// The tagged extended sRGB layer consumes the encoded composite directly.
const SDR_OUTPUT: Output = Output {
    color_space: wgpu::SurfaceColorSpace::Auto,
    formats: &[COMPOSITE_FORMAT],
    additional_targets: &[OutputTarget::DisplayP3],
    linear_srgb_to_composite: glam::DMat3::IDENTITY,
    conversion: None,
};

pub(super) struct NativePresentation;

impl NativePresentation {
    pub(crate) fn new() -> Self {
        Self
    }

    pub(super) fn initial_output(&self) -> Output {
        SDR_OUTPUT
    }

    pub(super) fn invalidate(&mut self) {}

    pub(super) fn output<A>(
        &mut self,
        window: &Arc<Window>,
        _surface: &Rc<wgpu::Surface<'static>>,
        _adapter: &wgpu::Adapter,
        requested: OutputTarget,
        _tasks: &UiContext<'_, A>,
    ) -> Output {
        // Current headroom can be 1 until an EDR layer is enabled.
        let above_white = requested.peak_nits() > 100
            && ns_window(window)
                .and_then(|window| window.screen())
                .is_some_and(|screen| {
                    screen.maximumPotentialExtendedDynamicRangeColorComponentValue() > 1.
                });
        if above_white {
            Output {
                additional_targets: &OutputTarget::ALL,
                ..SDR_OUTPUT
            }
        } else {
            SDR_OUTPUT
        }
    }

    pub(super) fn configure(
        &self,
        surface: &wgpu::Surface<'_>,
        previous: Option<Output>,
        output: Output,
    ) -> Result<(), Error> {
        let edr = uses_edr(output);
        if previous.is_some_and(|previous| uses_edr(previous) == edr) {
            return Ok(());
        }
        configure_extended_layer(surface, edr)
    }
}

fn uses_edr(output: Output) -> bool {
    output
        .additional_targets
        .iter()
        .any(|target| target.peak_nits() > 100)
}

pub(super) fn prepare_process() {}

pub fn install_icon() -> Result<(), Box<dyn std::error::Error>> {
    set_application_icon()
}

/// Menus are application-drawn on macOS, so the window frame follows the editor's appearance.
pub(crate) const MENU_STRIP_IS_LIGHT: bool = false;

/// The application icon is set through AppKit; the window carries no icon of its own.
pub fn configure_window(_window: &winit::window::Window) -> Result<(), Box<dyn std::error::Error>> {
    Ok(())
}

pub(crate) struct WindowPlacement(Retained<NSString>);

impl Default for WindowPlacement {
    fn default() -> Self {
        Self(NSString::from_str("AntitoneMainWindow"))
    }
}

impl WindowPlacement {
    pub(crate) fn restore(&mut self, window: &Window) {
        if let Some(native) = ns_window(window) {
            native.setFrameUsingName(&self.0);
        }
    }

    pub(crate) fn reveal(&self, window: &Window) {
        window.set_visible(true);
        self.capture(window);
    }

    pub(crate) fn capture(&self, window: &Window) {
        // Save explicitly: photo fullscreen changes the same window frame as a user resize.
        if let Some(native) = ns_window(window) {
            native.saveFrameUsingName(&self.0);
        }
    }

    pub(crate) fn finish(&self, window: &Window, windowed: bool) {
        if windowed {
            self.capture(window);
        }
    }
}

fn ns_window(window: &Window) -> Option<Retained<NSWindow>> {
    let _main = MainThreadMarker::new()?;
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
        return None;
    };
    // Winit's borrowed handle keeps the AppKit view alive; its window is accessed on the main thread.
    let view = unsafe { appkit.ns_view.cast::<NSView>().as_ref() };
    view.window()
}

fn set_application_icon() -> Result<(), Box<dyn std::error::Error>> {
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;

    let main = MainThreadMarker::new().ok_or("application icon requires the main thread")?;
    let data = NSData::with_bytes(include_bytes!("../../../../assets/branding/icon.icns"));
    let image = NSImage::initWithData(NSImage::alloc(), &data)
        .ok_or("cannot decode the embedded application icon")?;
    // The host initializes the editor on AppKit's main thread; AppKit retains the image.
    unsafe { NSApplication::sharedApplication(main).setApplicationIconImage(Some(&image)) };
    Ok(())
}

/// An EDR change alone can update the layer in place. Reapply after swapchain configuration,
/// because wgpu resets the layer.
fn configure_extended_layer(surface: &wgpu::Surface<'_>, edr: bool) -> Result<(), Error> {
    // The HAL guard and layer lock prevent concurrent surface access while setting native properties.
    let native = unsafe { surface.as_hal::<wgpu::hal::api::Metal>() }
        .ok_or_else(|| Error::Gpu("managed presentation requires the Metal backend".into()))?;
    let layer = native.render_layer().lock();
    // The named CoreGraphics constant is available on the deployment baseline, macOS 14+.
    let name = unsafe { kCGColorSpaceExtendedSRGB };
    let space = CGColorSpace::with_name(Some(name))
        .ok_or_else(|| Error::Gpu("extended sRGB color space unavailable".into()))?;
    layer.setColorspace(Some(&space));
    layer.setWantsExtendedDynamicRangeContent(edr);
    let actual = layer
        .colorspace()
        .and_then(|space| CGColorSpace::name(Some(&space)))
        .ok_or_else(|| Error::Gpu("Metal layer is untagged".into()))?;
    if actual.to_string() != name.to_string() || layer.wantsExtendedDynamicRangeContent() != edr {
        return Err(Error::Gpu(
            "Metal layer presentation configuration did not persist".into(),
        ));
    }
    log::debug!(
        color_space = actual.to_string().as_str(),
        pixel_format:? = layer.pixelFormat(),
        edr,
        drawable_size:? = layer.drawableSize();
        "presentation_layer"
    );
    Ok(())
}

pub(crate) struct FullscreenPresentation {
    app: Retained<NSApplication>,
    previous: NSApplicationPresentationOptions,
    position: LogicalPosition<f64>,
    size: LogicalSize<f64>,
    decorated: bool,
}

impl FullscreenPresentation {
    pub(crate) fn enter(window: &Window) -> super::host::Result<Self> {
        let main = MainThreadMarker::new().ok_or("fullscreen viewing requires the main thread")?;
        let app = NSApplication::sharedApplication(main);
        let previous = app.presentationOptions();
        let scale = window.scale_factor();
        let presentation = Self {
            app,
            previous,
            position: window.outer_position()?.to_logical(scale),
            size: window.inner_size().to_logical(scale),
            decorated: window.is_decorated(),
        };
        let native = ns_window(window).ok_or("fullscreen viewing requires an AppKit window")?;
        let screen = native
            .screen()
            .ok_or("fullscreen viewing requires a display")?;

        // Exclude the camera housing without reserving space for the auto-hidden Dock or menu bar.
        let insets = screen.safeAreaInsets();
        let mut frame = screen.frame();
        frame.origin.x += insets.left;
        frame.origin.y += insets.bottom;
        frame.size.width -= insets.left + insets.right;
        frame.size.height -= insets.top + insets.bottom;

        presentation.focus_changed(window.has_focus());
        window.set_decorations(false);
        native.setFrame_display(frame, true);
        presentation.focus_changed(window.has_focus());
        Ok(presentation)
    }

    pub(crate) fn leave(self, window: &Window) -> super::host::Result<()> {
        self.focus_changed(false);
        // Restore chrome before content size so the original outer position stays meaningful.
        window.set_decorations(self.decorated);
        let _ = window.request_inner_size(self.size);
        window.set_outer_position(self.position);
        Ok(())
    }

    pub(crate) fn focus_changed(&self, focused: bool) {
        use NSApplicationPresentationOptions as Options;
        // These paired auto-hide options preserve system access and do not create a fullscreen Space.
        let desired = if focused {
            Options::AutoHideDock | Options::AutoHideMenuBar
        } else {
            self.previous
        };
        if self.app.presentationOptions() != desired {
            self.app.setPresentationOptions(desired);
        }
    }
}

impl Drop for FullscreenPresentation {
    fn drop(&mut self) {
        self.app.setPresentationOptions(self.previous);
    }
}
