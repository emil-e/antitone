//! Fixed linear-Rec.709 input convention for already-positive AP1.
use super::{
    Variant, failure,
    readout::{self, Banks, Readout},
    require,
};
use crate::{Error, colour_treatments::characteristic};
use glam::{DMat3, DVec3};
use serde::Deserialize;
use std::sync::OnceLock;

pub(super) const DEFINITION: &[u8] = include_bytes!("../../../../../assets/frontier/positive.json");

// Standard primaries, Bradford D60->D65; unit-neutral rows remove derivation roundoff.
const AP1_TO_LINEAR_REC709: DMat3 = DMat3::from_cols(
    DVec3::new(
        1.7050509926579833,
        -0.1302564175070437,
        -0.02400335680461801,
    ),
    DVec3::new(
        -0.6217921206570046,
        1.1408047365754017,
        -0.12896897606497054,
    ),
    DVec3::new(
        -0.0832588720009786,
        -0.010548319068358037,
        1.1529723328695884,
    ),
);

#[derive(Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
struct Compression {
    knee: f64,
    limit: f64,
}
impl Compression {
    fn apply(self, value: DVec3) -> DVec3 {
        let anchor = value.max_element();
        // All-nonpositive drives share the characteristic's black endpoint.
        if anchor <= 0. {
            return value;
        }
        let distance = (anchor - value.min_element()) / anchor;
        if distance <= self.knee {
            return value;
        }
        let excess = distance - self.knee;
        let span = self.limit - self.knee;
        let mapped = self.knee + span * excess / span.hypot(excess);
        DVec3::splat(anchor) + (value - DVec3::splat(anchor)) * (mapped / distance)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    codes_per_log: f64,
    neutral_rows: Banks<DVec3>,
    native_black_codes: Banks<DVec3>,
    compression: Compression,
}
impl Definition {
    fn get() -> Result<&'static Self, Error> {
        static VALUE: OnceLock<Result<Definition, Error>> = OnceLock::new();
        VALUE
            .get_or_init(|| {
                let d: Self = serde_json::from_slice(DEFINITION).map_err(failure)?;
                require(
                    d.codes_per_log.is_finite()
                        && d.codes_per_log > 0.
                        && d.compression.knee.is_finite()
                        && d.compression.limit.is_finite()
                        && d.compression.knee > 0.
                        && d.compression.knee < d.compression.limit
                        && d.compression.limit < 1.,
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
    compression: Compression,
    black: DVec3,
    scale: DVec3,
    curves: [characteristic::Characteristic; 3],
}

impl Entry {
    pub(super) fn new(variant: Variant) -> Result<Self, Error> {
        let readout = Readout::get(variant)?;
        let definition = Definition::get()?;
        let black = *definition.native_black_codes.get(variant);
        let scale =
            definition.codes_per_log * readout.gains * *definition.neutral_rows.get(variant);
        require(
            black.min_element() >= 0. && black.cmplt(readout.grey_codes).all(),
            "invalid positive Frontier black anchor",
        )?;

        // Solve the soft-log knee per channel so changing the straight-line
        // slope leaves both native anchors fixed.
        let reference = characteristic::reference();
        let grey = (readout.grey_codes - black) / scale;
        let knees = grey.map(|delta| {
            readout.scene_grey / (reference.toe * delta).exp_m1().powf(1. / reference.toe)
        });
        require(
            knees.is_finite() && knees.min_element() > 0.,
            "invalid positive Frontier input knee",
        )?;
        let curves = knees
            .to_array()
            .map(|knee| characteristic::Characteristic { knee, ..*reference });
        Ok(Self {
            compression: definition.compression,
            black,
            scale,
            curves,
        })
    }

    pub(super) fn coordinates(&self, rgb: DVec3) -> Result<DVec3, Error> {
        let mixed = AP1_TO_LINEAR_REC709 * rgb;
        require(mixed.is_finite(), "nonfinite positive Frontier drive")?;
        let shaped = self.compression.apply(mixed);
        let delta = DVec3::from_array(std::array::from_fn(|c| {
            self.curves[c].coordinate(shaped[c])
        }));
        readout::coordinates(self.black + self.scale * delta)
    }
}

#[cfg(test)]
mod tests;
