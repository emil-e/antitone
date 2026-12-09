//! Application adapters for native source facts.
#[cfg(feature = "gpu")]
pub use antitone_raw::demosaic;
pub use antitone_source::raw::*;
#[cfg(feature = "project")]
pub use antitone_source::{SourcePreview, SourceWhiteBalance};

use crate::Error;
#[cfg(test)]
use glam::{DMat3, DVec3};

#[cfg(all(test, feature = "gpu", feature = "project", feature = "render"))]
mod highlights_observation;
#[cfg(test)]
pub(crate) use crate::raw_fixture as fixture;
#[cfg(all(test, feature = "project"))]
#[path = "../../../tests/support/sony_fixture.rs"]
pub(crate) mod sony_fixture;
#[cfg(test)]
mod tests;

/// Seed photographic orientation from the capture pose, independently of user edits.
pub fn photo_orientation(metadata: &Metadata) -> Result<crate::geometry::Orientation, Error> {
    photo_orientation_from_libraw_flip(metadata.capture_flip()?)
}

/// LibRaw stores TIFF orientation as dcraw's `"50132467"` flip table.
pub fn photo_orientation_from_libraw_flip(
    flip: i32,
) -> Result<crate::geometry::Orientation, Error> {
    use crate::geometry::{
        Orientation,
        QuarterTurns::{One, Three, Two, Zero},
    };
    let (turns, flip_horizontal, flip_vertical) = match flip {
        0 => (Zero, false, false),  // TIFF 1
        1 => (Zero, true, false),   // TIFF 2: mirror
        2 => (Zero, false, true),   // TIFF 4
        3 => (Two, false, false),   // TIFF 3: 180 degrees
        4 => (One, true, false),    // TIFF 5: transpose
        5 => (Three, false, false), // TIFF 8: 270 degrees
        6 => (One, false, false),   // TIFF 6: 90 degrees
        7 => (Three, true, false),  // TIFF 7: transverse
        _ => return Err(Error::Raw("unknown RAW orientation code".into())),
    };
    Ok(Orientation {
        turns,
        flip_horizontal,
        flip_vertical,
    })
}
