//! Connects Antitone's output targets to the independent OCIO reference in test code.
use antitone::{Error, color::OutputTarget};
use antitone_ocio_reference as reference;
use glam::{DVec3, Vec3};

pub struct CpuRenderer(reference::CpuRenderer);

impl CpuRenderer {
    pub fn new(target: OutputTarget) -> Result<Self, Error> {
        reference::CpuRenderer::new(target as u32)
            .map(Self)
            .map_err(error)
    }

    pub fn render(&self, working_ap1: &[DVec3]) -> Result<Vec<Vec3>, Error> {
        self.0.render(working_ap1).map_err(error)
    }
}

fn error(error: reference::Error) -> Error {
    match error {
        reference::Error::NonFinitePixel { channel } => Error::NonFinitePixel { channel },
        reference::Error::NumericalOverflow => Error::NumericalOverflow,
        reference::Error::OutputRange => Error::InvalidParameter(
            "rendered/encoded output channel is non-finite or outside the target range",
        ),
        error => Error::Rendering(error.to_string()),
    }
}
