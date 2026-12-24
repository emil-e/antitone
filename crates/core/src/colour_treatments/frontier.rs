//! Frontier source model and provenance, resolved to the common LUT during preparation.
use super::{LutAsset, authoring as baking, failure, require, spektrafilm, storage::Provenance};
use crate::Error;
use glam::DVec3;
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};

mod density;
mod negative;
mod positive;
mod readout;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Variant {
    Standard,
    Soft,
}
impl Variant {
    pub fn all() -> impl Iterator<Item = Self> {
        [Self::Standard, Self::Soft].into_iter()
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Soft => "Soft",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::all().find(|variant| variant.id() == id)
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Standard => "frontier_standard",
            Self::Soft => "frontier_soft",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Selection {
    pub negative: Option<spektrafilm::Negative>,
    pub variant: Variant,
}
impl Selection {
    pub fn name(self) -> String {
        self.negative.map_or_else(
            || format!("Frontier {}", self.variant.name()),
            |stock| format!("{} · Frontier {}", stock.name(), self.variant.name()),
        )
    }
    pub(super) fn revision(self) -> &'static str {
        density::revision(self.variant)
    }

    pub(super) fn fingerprint(self) -> String {
        static COMMON: OnceLock<String> = OnceLock::new();
        let common = COMMON.get_or_init(|| {
            let mut hash = blake3::Hasher::new();
            for source in [
                include_bytes!("frontier.rs").as_slice(),
                include_bytes!("frontier/readout.rs").as_slice(),
                readout::DEFINITION,
                include_bytes!("frontier/density.rs").as_slice(),
                include_bytes!("authoring.rs").as_slice(),
                include_bytes!("sampling.rs").as_slice(),
            ] {
                hash.update(source);
            }
            hash.finalize().to_hex().to_string()
        });
        let mut hash = blake3::Hasher::new();
        hash.update(common.as_bytes());
        match self.negative {
            Some(stock) => {
                for source in [
                    include_bytes!("frontier/negative.rs").as_slice(),
                    negative::DEFINITION,
                    spektrafilm::negative_fingerprint(stock).as_bytes(),
                ] {
                    hash.update(source);
                }
            }
            None => {
                for source in [
                    include_bytes!("frontier/positive.rs").as_slice(),
                    positive::DEFINITION,
                    include_bytes!("records.rs").as_slice(),
                    include_bytes!("../processing/film_basis.rs").as_slice(),
                    include_bytes!("../processing/characteristic.rs").as_slice(),
                ] {
                    hash.update(source);
                }
            }
        }
        hash.finalize().to_hex().to_string()
    }

    pub fn provenance(self) -> Provenance {
        let input = if self.negative.is_some() {
            "Nominal colour-negative formation, corrected spectral OD and midtone span balance"
        } else {
            "Positive AP1 and matched reference negative with a calibrated density matrix"
        };
        let mut attribution = format!(
            "AP1 response reconstructed from Fujifilm Frontier350/370 printer data and Frontier Print PD measurements. {input}; estimated Frontier bands, software density correction and shared native grey coordinates. Artistic rendering calibration, not a measured scanner or physical-print profile. {}",
            spektrafilm::ATTRIBUTION
        );
        if self.negative.is_some() {
            attribution.push_str(spektrafilm::FORMATION_ATTRIBUTION);
        }
        if let Some(source) = self.negative.and_then(spektrafilm::Negative::source) {
            attribution.push_str(" Antitone reconstruction from ");
            attribution.push_str(source);
            attribution.push('.');
        }
        Provenance::Renderer {
            renderer: self.variant.id().into(),
            negative: self.negative.map(|stock| stock.id().into()),
            revision: self.revision().into(),
            generator: self.fingerprint(),
            attribution,
        }
    }

    pub(super) fn from_ids(negative: Option<&str>, variant: &str) -> Result<Self, Error> {
        use super::reproduction::unavailable;

        Ok(Self {
            negative: negative
                .map(|id| {
                    spektrafilm::Negative::from_id(id)
                        .ok_or_else(|| unavailable("colour negative", id))
                })
                .transpose()?,
            variant: Variant::from_id(variant)
                .ok_or_else(|| unavailable("Frontier variant", variant))?,
        })
    }
    pub fn prepare(self, cancel: &AtomicBool) -> Result<LutAsset, Error> {
        Model::new(self, cancel)?.bake(baking::DEFAULT_GRID, cancel)
    }
}

enum Input {
    Positive(positive::Entry),
    Negative(negative::Entry),
}

/// Authoring source only: projects and pixel consumers use its resolved LUT samples.
pub struct Model {
    selection: Selection,
    input: Input,
    response: Arc<density::Response>,
}
impl Model {
    pub fn new(selection: Selection, cancel: &AtomicBool) -> Result<Self, Error> {
        if cancel.load(Ordering::Relaxed) {
            return Err(failure("look preparation cancelled"));
        }
        let input = match selection.negative {
            None => Input::Positive(positive::Entry::new(selection.variant)?),
            Some(stock) => Input::Negative(negative::Entry::new(stock, selection.variant, cancel)?),
        };
        Ok(Self {
            selection,
            input,
            response: density::load(selection.variant)?,
        })
    }
    pub fn ap1(&self, rgb: DVec3) -> Result<DVec3, Error> {
        require(rgb.is_finite(), "nonfinite Frontier input")?;
        let codes = match &self.input {
            Input::Positive(entry) => entry.coordinates(rgb)?,
            Input::Negative(entry) => entry.coordinates(rgb)?,
        };
        let output = self.response.sample(codes);
        require(output.is_finite(), "nonfinite Frontier AP1 output")?;
        Ok(output)
    }
    pub fn bake(&self, size: u32, cancel: &AtomicBool) -> Result<LutAsset, Error> {
        baking::bake(self.selection.name(), size, cancel, &|rgb| {
            Ok(self
                .ap1(rgb)?
                .map(crate::photographic::stages::look::encode))
        })
    }
}
