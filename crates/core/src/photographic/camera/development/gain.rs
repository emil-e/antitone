//! DNG gain grids use the coordinate system of the list they belong to.

use crate::evaluation::{Binding, Error, Fragment, Storage};
use antitone_raw::capture::Correction;
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct Maps(Arc<[u8]>);

impl Maps {
    pub(super) fn new(maps: &[Correction], [width, height]: [u32; 2]) -> Result<Self, Error> {
        let mut words = vec![width, height, maps.len() as u32, 0];
        for op in maps {
            append(&mut words, op)?;
        }
        Ok(Self(bytemuck::cast_slice(&words).into()))
    }

    pub(super) fn binding(&self, fragment: &mut Fragment) -> Binding {
        Binding::Read(fragment.resource(Storage::Data(self.0.clone())))
    }
}

fn append(words: &mut Vec<u32>, op: &Correction) -> Result<(), Error> {
    #[cfg(feature = "dng-sdk")]
    if let Correction::GainMap(map) = op {
        let origin = map.origin.map(|x| x as f32);
        let spacing = map.spacing.map(|x| x as f32);
        if !origin.iter().all(|v| v.is_finite())
            || !spacing.iter().all(|&v| v > 0. && v.is_finite())
        {
            return Err(Error::InvalidParameter(
                "gain grid exceeds shader coordinates",
            ));
        }
        words.extend(map.area);
        words.extend(map.pitch);
        words.extend(map.size);
        words.extend([map.plane, map.planes, map.map_planes, 0]);
        words.extend(origin.map(f32::to_bits));
        words.extend(spacing.map(f32::to_bits));
        words.extend(map.values.iter().map(|v| v.to_bits()));
        return Ok(());
    }
    #[cfg(not(feature = "dng-sdk"))]
    let _ = (words, op);
    Err(Error::InvalidParameter("expected a radiometric gain map"))
}
