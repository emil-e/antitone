mod fullscreen;
pub mod host;
mod latency;
pub mod menu;
mod presentation;

#[cfg(target_os = "macos")]
mod termination;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "macos")]
use self::macos as native;
#[cfg(target_os = "windows")]
use self::windows as native;
#[cfg(not(any(target_os = "macos", windows)))]
compile_error!(
    "desktop platform support is implemented for macOS and Windows; add a Linux capability module with the same exports"
);

pub use native::configure_window;
#[cfg(feature = "editor")]
pub use native::install_icon;
pub(crate) use native::{
    FullscreenPresentation, MENU_STRIP_IS_LIGHT, QuitGuard, WindowPlacement, quit_cancel_on_unwind,
};

/// Prepare the editor process before argument parsing, which can itself write output.
#[cfg(feature = "editor")]
pub fn prepare_process() {
    native::prepare_process();
}

pub fn device_limits(supported: wgpu::Limits) -> wgpu::Limits {
    wgpu::Limits {
        max_storage_buffers_per_shader_stage: supported
            .max_storage_buffers_per_shader_stage
            .min(10),
        max_storage_buffer_binding_size: supported.max_storage_buffer_binding_size,
        max_buffer_size: supported.max_buffer_size,
        max_texture_dimension_2d: supported.max_texture_dimension_2d,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::presentation::Output;
    use crate::color::OutputTarget;

    #[test]
    fn preview_fallback_depends_on_the_paths_gamut_and_luminance() {
        let requested = [
            OutputTarget::Srgb,
            OutputTarget::DisplayP3,
            OutputTarget::Rec2020_2000,
        ];
        for (additional_targets, expected) in [
            (&[][..], [OutputTarget::Srgb; 3]),
            (
                &[OutputTarget::DisplayP3][..],
                [
                    OutputTarget::Srgb,
                    OutputTarget::DisplayP3,
                    OutputTarget::DisplayP3,
                ],
            ),
            (&OutputTarget::ALL[..], requested),
        ] {
            let path = Output {
                additional_targets,
                formats: &[],
                color_space: wgpu::SurfaceColorSpace::Auto,
                linear_srgb_to_composite: glam::DMat3::IDENTITY,
                conversion: None,
            };
            assert_eq!(
                requested.map(|target| path.select_target(target)),
                expected,
                "{path:?}"
            );
        }
    }

    #[test]
    fn bayer_binding_capacity_never_exceeds_supported_limits() {
        for supported in [8, 9, 10, 31] {
            let limits = wgpu::Limits {
                max_storage_buffers_per_shader_stage: supported,
                ..Default::default()
            };
            assert_eq!(
                super::device_limits(limits).max_storage_buffers_per_shader_stage,
                supported.min(10)
            );
        }
    }

    #[test]
    fn device_limits_raise_supported_view_and_bayer_capacities() {
        for (binding, buffer) in [
            (128 << 20, 256 << 20),
            (1 << 30, 1 << 30),
            ((1 << 32) - 4, (1 << 32) - 1),
        ] {
            let supported = wgpu::Limits {
                max_storage_buffer_binding_size: binding,
                max_buffer_size: buffer,
                max_texture_dimension_2d: 32768,
                ..Default::default()
            };
            let expected = wgpu::Limits {
                max_storage_buffers_per_shader_stage: supported
                    .max_storage_buffers_per_shader_stage
                    .min(10),
                max_storage_buffer_binding_size: binding,
                max_buffer_size: buffer,
                max_texture_dimension_2d: 32768,
                ..Default::default()
            };
            assert_eq!(super::device_limits(supported), expected);
        }
    }
}
