//! Observe the reference colour negative in grey-relative density coordinates.
use super::{
    Variant, failure,
    readout::{self, Readout},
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
    chromatic_terms: [DVec3; 7],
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
                        && d.chromatic_terms.iter().all(|term| term.is_finite()),
                    "invalid positive Frontier encoding",
                )?;
                Ok(d)
            })
            .as_ref()
            .map_err(Clone::clone)
    }

    fn observe(&self, density: DVec3) -> DVec3 {
        // Every correction contains a channel difference, so the bank owns
        // the entire neutral curve, not just its slope at grey.
        let u = density.x - density.y;
        let v = density.z - density.y;
        let [du, dv, uu, uv, vv, ug, vg] = self.chromatic_terms;
        density + u * (du + u * uu + v * uv + density.y * ug) + v * (dv + v * vv + density.y * vg)
    }
}

pub(super) struct Entry {
    definition: &'static Definition,
    readout: &'static Readout,
    build: Build,
}

impl Entry {
    pub(super) fn new(variant: Variant) -> Result<Self, Error> {
        let readout = Readout::get(variant)?;
        Ok(Self {
            definition: Definition::get()?,
            readout,
            build: Build::scanner(readout.scene_grey),
        })
    }

    pub(super) fn coordinates(&self, rgb: DVec3) -> Result<DVec3, Error> {
        let density = self.build.density_offset(rgb);
        let observed = self.definition.observe(density);
        let codes = self
            .readout
            .raw_codes(observed, self.definition.codes_per_od);
        readout::coordinates(codes)
    }
}

#[cfg(test)]
mod tests;
