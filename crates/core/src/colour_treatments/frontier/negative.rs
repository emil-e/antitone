//! Nominal colour-negative formation and midtone-balanced spectral scanner readout.
use super::{
    Variant, failure,
    readout::{self, Readout},
    require,
};
use crate::{Error, colour_treatments::colour_film};
use glam::DVec3;
use serde::Deserialize;
use std::sync::{OnceLock, atomic::AtomicBool};

pub(super) const DEFINITION: &[u8] = include_bytes!("../../../../../assets/frontier/negative.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    #[serde(rename = "codes_per_OD")]
    codes_per_od: f64,
    correction_rows: [DVec3; 3],
    #[serde(rename = "wavelength_RGB")]
    bands: Vec<[f64; 4]>,
}
impl Definition {
    fn get() -> Result<&'static Self, Error> {
        static VALUE: OnceLock<Result<Definition, Error>> = OnceLock::new();
        VALUE
            .get_or_init(|| {
                let d: Self = serde_json::from_slice(DEFINITION).map_err(failure)?;
                require(
                    d.codes_per_od.is_finite() && d.codes_per_od > 0.,
                    "invalid stock Frontier density scale",
                )?;
                require(
                    d.correction_rows
                        .iter()
                        .all(|row| row.is_finite() && (row.element_sum() - 1.).abs() < 1e-12),
                    "invalid Frontier density correction",
                )?;
                require(
                    d.bands.len() == 81
                        && d.bands.iter().enumerate().all(|(i, row)| {
                            row[0] == 380. + 5. * i as f64
                                && row[1..].iter().all(|v| v.is_finite() && *v >= 0.)
                        }),
                    "invalid Frontier scanner spectrum",
                )?;
                Ok(d)
            })
            .as_ref()
            .map_err(Clone::clone)
    }
}

struct BandSample {
    dyes: DVec3,
    weight: DVec3,
}

struct Scanner {
    formation: colour_film::Formation,
    definition: &'static Definition,
    base: DVec3,
    bands: Vec<BandSample>,
}

pub(super) struct Entry {
    scanner: Scanner,
    readout: &'static Readout,
    grey: DVec3,
    balance: DVec3,
}

fn span_balance(span: DVec3) -> Result<DVec3, Error> {
    require(
        span.is_finite() && span.min_element() > 0.,
        "invalid Frontier midtone density span",
    )?;
    Ok(DVec3::splat(span.element_sum() / 3.) / span)
}

impl Entry {
    pub(super) fn new(
        stock: colour_film::Negative,
        variant: Variant,
        cancel: &AtomicBool,
    ) -> Result<Self, Error> {
        let readout = Readout::get(variant)?;
        let scanner = Scanner::new(stock, cancel)?;
        let neutral = |level| scanner.corrected_density(DVec3::splat(level));
        let grey = neutral(readout.scene_grey);
        require(grey.is_finite(), "invalid negative scanner grey reference")?;

        // Match channel contrast over four stops without equalizing stock contrast.
        let span = neutral(readout.scene_grey * 4.) - neutral(readout.scene_grey / 4.);
        Ok(Self {
            scanner,
            readout,
            grey,
            balance: span_balance(span)?,
        })
    }

    fn raw_codes(&self, corrected_density: DVec3) -> DVec3 {
        let delta = (corrected_density - self.grey) * self.balance;
        self.readout
            .raw_codes(delta, self.scanner.definition.codes_per_od)
    }

    pub(super) fn coordinates(&self, rgb: DVec3) -> Result<DVec3, Error> {
        readout::coordinates(self.raw_codes(self.scanner.corrected_density(rgb)))
    }
}

impl Scanner {
    fn new(stock: colour_film::Negative, cancel: &AtomicBool) -> Result<Self, Error> {
        let formation = colour_film::Formation::new(stock, cancel)?;
        let base = formation.density(DVec3::ZERO);
        let definition = Definition::get()?;
        let mut bands = Vec::new();
        let mut norm = DVec3::ZERO;
        for (index, dyes, base_spectrum) in formation.spectrum() {
            let [_, r, g, b] = definition.bands[index];
            let weight = DVec3::new(r, g, b) * 10_f64.powf(-dyes.dot(base) - base_spectrum);
            norm += weight;
            bands.push(BandSample { dyes, weight });
        }
        require(
            norm.is_finite() && norm.min_element() > 0.,
            "unsupported negative/scanner bands",
        )?;
        for sample in &mut bands {
            sample.weight /= norm;
        }
        Ok(Self {
            formation,
            definition,
            base,
            bands,
        })
    }

    fn attenuation(&self, density: DVec3) -> DVec3 {
        let delta = density - self.base;
        if delta.abs().max_element() < 0.001 {
            let change = self.bands.iter().fold(DVec3::ZERO, |sum, sample| {
                sum + sample.weight * (-std::f64::consts::LN_10 * sample.dyes.dot(delta)).exp_m1()
            });
            -change.map(f64::ln_1p)
        } else {
            -self
                .bands
                .iter()
                .fold(DVec3::ZERO, |sum, sample| {
                    sum + sample.weight * 10_f64.powf(-sample.dyes.dot(delta))
                })
                .map(f64::ln)
        }
    }

    fn corrected_density(&self, rgb: DVec3) -> DVec3 {
        let od = self.attenuation(self.formation.density(rgb)) / std::f64::consts::LN_10;
        DVec3::from_array(self.definition.correction_rows.map(|row| row.dot(od)))
    }
}

#[cfg(test)]
mod tests;
