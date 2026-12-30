//! Positive-input printing through one APD-matched spectral reference negative.
use super::{data, project_print};
use crate::{
    Error,
    colour_treatments::{sampling, smooth},
    photographic::stages::look,
};
use glam::DVec3;
use std::sync::OnceLock;

pub(super) const ATTRIBUTION: &str = concat!(
    " Antitone reference negative: spectra pooled from six Kodak still-film charts ",
    "and Vision3 5203, 5207, 5213 and 5219 dye estimates. ",
    "S4 calibration includes Kodak E-7022, H-1-5203t and E-4050 reconstructions. ",
    "Grey exposures use reflectance data adapted from Athanor 2027, ",
    "© 2024–2026 Paulo Cunha Martins - Alchemy Color, ",
    "https://github.com/alchemy-color/athanor (CC BY-SA 4.0)."
);

pub(super) const COEFFICIENTS: &[u8] =
    include_bytes!("../../../../../assets/looks/reference-print/coefficients.f32.z");

pub(super) struct Driver {
    reference: &'static data::Reference,
    coefficients: &'static [[f32; 3]],
    pair: &'static data::Pair,
}

impl Driver {
    pub(super) fn new(pair: &'static data::Pair) -> Result<Self, Error> {
        static TABLE: OnceLock<Result<Vec<[f32; 3]>, Error>> = OnceLock::new();
        let reference = &data::catalog().reference;
        let count = (reference.grid.size as usize).pow(3);
        let coefficients = TABLE
            .get_or_init(|| data::triples(COEFFICIENTS, count, std::convert::identity))
            .as_ref()
            .map_err(Clone::clone)?;
        Ok(Self {
            reference,
            coefficients,
            pair,
        })
    }

    fn print(&self, coefficients: DVec3) -> DVec3 {
        // The fit covers 400–700 nm on the enlarger's 380:5:780 nm axis.
        let bands = self
            .reference
            .directions
            .iter()
            .zip(&self.reference.grey)
            .enumerate()
            .map(|(i, (&direction, &grey))| (i + 4, direction, grey));
        project_print(self.pair, bands, coefficients)
    }

    pub(super) fn expose_node(&self, size: u32, i: usize) -> DVec3 {
        let coefficients = if size == self.reference.grid.size {
            DVec3::from_array(self.coefficients[i].map(f64::from))
        } else {
            self.interpolate(sampling::position(size, i))
        };
        self.print(coefficients)
    }

    fn interpolate(&self, position: DVec3) -> DVec3 {
        look::tetrahedral(self.coefficients, self.reference.grid.size, position)
    }

    pub(super) fn expose(&self, rgb: DVec3) -> DVec3 {
        self.print(self.interpolate(smooth::position(rgb.map(look::encode))))
    }
}

#[cfg(test)]
mod tests;
