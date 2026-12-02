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
pub use native::install_icon;
pub(crate) use native::{
    FullscreenPresentation, MENU_STRIP_IS_LIGHT, QuitGuard, WindowPlacement, quit_cancel_on_unwind,
};

/// Prepare the editor process before argument parsing, which can itself write output.
pub fn prepare_process() {
    native::prepare_process();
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
}
