//! Evidence about the origin of colour data, not a choice of photographic setup.

use glam::DMat3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Acquisition {
    pub matrix: MatrixEvidence,
    pub icc: Option<AcquisitionIcc>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MatrixEvidence {
    #[default]
    Unknown,
    /// A shared colour-space template, not evidence of a particular device.
    Generic,
    /// The writer's device transform, not necessarily a measured characterization.
    Informative,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AcquisitionIcc {
    /// Local device log-response slopes against D50-relative XYZ, each row summing to one.
    pub slopes: DMat3,
    pub source: IccSource,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IccSource {
    SilverFastPreview,
}
