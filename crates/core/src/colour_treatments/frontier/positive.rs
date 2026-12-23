//! Observe the reference colour negative in grey-relative density coordinates.
use super::{
    Variant, failure,
    readout::{self, Readout},
    require,
};
use crate::{
    Error,
    colour_treatments::records,
    processing::characteristic::{Curve, Reference},
};
use glam::DVec3;
use serde::Deserialize;
use std::sync::OnceLock;

pub(super) const DEFINITION: &[u8] = include_bytes!("../../../../../assets/frontier/positive.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    #[serde(rename = "codes_per_OD")]
    codes_per_od: f64,
    // Each row combines the adjusted Academy density transform, inferred
    // scanner observation and the Frontier software's negative correction.
    density_rows: [DVec3; 3],
}
impl Definition {
    fn get() -> Result<&'static Self, Error> {
        static VALUE: OnceLock<Result<Definition, Error>> = OnceLock::new();
        VALUE
            .get_or_init(|| {
                let d: Self = serde_json::from_slice(DEFINITION).map_err(failure)?;
                require(
                    d.codes_per_od.is_finite()
                        && d.codes_per_od > 0.
                        && d.density_rows
                            .iter()
                            .all(|row| row.is_finite() && (row.element_sum() - 1.).abs() < 1e-12),
                    "invalid positive Frontier encoding",
                )?;
                Ok(d)
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

pub(super) struct Entry {
    density_rows: [DVec3; 3],
    readout: &'static Readout,
    codes_per_od: f64,
    curve: Curve,
    grey_density: f64,
}

impl Entry {
    pub(super) fn new(variant: Variant) -> Result<Self, Error> {
        let readout = Readout::get(variant)?;
        let definition = Definition::get()?;
        let curve = Reference::COLOUR.curve();
        Ok(Self {
            density_rows: definition.density_rows,
            readout,
            codes_per_od: definition.codes_per_od,
            curve,
            grey_density: curve.density(readout.scene_grey),
        })
    }

    pub(super) fn coordinates(&self, rgb: DVec3) -> Result<DVec3, Error> {
        let records = records::scanner(rgb);
        require(records.is_finite(), "nonfinite positive Frontier drive")?;
        let density = records.map(|v| self.curve.density(v) - self.grey_density);
        let observed = DVec3::from_array(self.density_rows.map(|row| row.dot(density)));
        readout::coordinates(self.readout.raw_codes(observed, self.codes_per_od))
    }
}

#[cfg(test)]
mod tests;
