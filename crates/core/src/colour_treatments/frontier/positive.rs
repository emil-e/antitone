//! Observe the reference colour negative in grey-relative density coordinates.
use super::{
    Variant, failure,
    readout::{self, Banks, Readout},
    require,
};
use crate::{Error, colour_treatments::records::Build};
use glam::DVec3;
use serde::Deserialize;
use std::sync::OnceLock;

pub(super) const DEFINITION: &[u8] = include_bytes!("../../../../../assets/frontier/positive.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    #[serde(rename = "codes_per_OD")]
    codes_per_od: f64,
    neutral_rows: Banks<DVec3>,
    // Estimated SP-2000 observation and software correction in balanced density.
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
                require(
                    Variant::all().all(|v| {
                        let rows = d.neutral_rows.get(v);
                        rows.is_finite() && rows.min_element() > 0.
                    }),
                    "invalid positive Frontier neutral slopes",
                )?;
                Ok(d)
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

pub(super) struct Entry {
    density_rows: [DVec3; 3],
    grey_codes: DVec3,
    scale: DVec3,
    build: Build,
}

impl Entry {
    pub(super) fn new(variant: Variant) -> Result<Self, Error> {
        let readout = Readout::get(variant)?;
        let definition = Definition::get()?;
        Ok(Self {
            density_rows: definition.density_rows,
            grey_codes: readout.grey_codes,
            scale: definition.codes_per_od * readout.gains * *definition.neutral_rows.get(variant),
            build: Build::scanner(readout.scene_grey),
        })
    }

    pub(super) fn coordinates(&self, rgb: DVec3) -> Result<DVec3, Error> {
        let density = self.build.density_offset(rgb);
        let observed = DVec3::from_array(self.density_rows.map(|row| row.dot(density)));
        readout::coordinates(self.grey_codes + self.scale * observed)
    }
}

#[cfg(test)]
mod tests;
