//! Scalar B&W film formation and variable-contrast printing, through ordinary LUT assets.
//!
//! Manufacturer characteristic curves supply total density; silver transmission
//! and paper reflection are neutral approximations. Shared Hanatos reconstruction
//! and nonspatial readout use pinned Spektrafilm code/data, not colour-stock
//! sensitivities, dyes or DIR. See assets/papers/README.md for provenance.
use super::{LutAsset, require, storage::Provenance};
use crate::{
    Error, color,
    processing::characteristic::{Curve, MIDDLE_GREY, Reference},
};
use glam::{DMat3, DVec3};
use std::sync::{OnceLock, atomic::AtomicBool};
mod data;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Negative(usize);
impl Negative {
    pub fn all() -> impl ExactSizeIterator<Item = Self> {
        (0..data::labels().negative.len()).map(Self)
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::all().find(|v| v.id() == id)
    }
    pub fn id(self) -> &'static str {
        &data::labels().negative[self.0].id
    }
    pub fn name(self) -> &'static str {
        &data::labels().negative[self.0].name
    }
}
/// One response at a specific filtration. Its opaque ID is the saved paper choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paper(usize);
impl Paper {
    pub fn all() -> impl ExactSizeIterator<Item = Self> {
        (0..data::labels().paper.len()).map(Self)
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::all().find(|v| v.id() == id)
    }
    pub fn id(self) -> &'static str {
        &data::labels().paper[self.0].label.id
    }
    pub fn name(self) -> &'static str {
        &data::labels().paper[self.0].label.name
    }

    fn medium(self) -> &'static data::Medium {
        &data::labels().paper[self.0].medium
    }

    pub fn medium_name(self) -> &'static str {
        &self.medium().name
    }

    pub fn filter(self) -> &'static str {
        &self.medium().filter
    }

    /// Published responses for this medium, softest first.
    pub fn responses(self) -> impl Iterator<Item = Self> {
        Self::all().filter(move |p| p.medium().id == self.medium().id)
    }

    pub fn with_filter(self, filter: &str) -> Option<Self> {
        self.responses().find(|p| p.filter() == filter)
    }

    pub fn default_response(self) -> Self {
        self.with_filter("2").expect("every paper has filter 2")
    }

    /// One entry per medium, represented by its default response.
    pub fn media() -> impl Iterator<Item = Self> {
        Self::all().filter(|p| p.filter() == "2")
    }
}

impl Default for Paper {
    fn default() -> Self {
        Self::from_id("ilford_multigrade_rc_deluxe_filter_2").expect("default B&W paper")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub negative: Option<Negative>,
    pub paper: Paper,
}
impl From<Paper> for Selection {
    fn from(paper: Paper) -> Self {
        Self {
            negative: None,
            paper,
        }
    }
}
impl Selection {
    pub fn name(self) -> String {
        self.negative.map_or_else(
            || self.paper.name().to_owned(),
            |negative| format!("{} · {}", negative.name(), self.paper.name()),
        )
    }
    pub(super) fn revision(self) -> &'static str {
        #[derive(serde::Deserialize)]
        struct Source {
            upstream_revision: String,
        }
        static SOURCE: OnceLock<Source> = OnceLock::new();
        &SOURCE
            .get_or_init(|| {
                serde_json::from_slice(data::PROVENANCE).expect("embedded B&W provenance")
            })
            .upstream_revision
    }

    pub(super) fn fingerprint(self) -> &'static str {
        fingerprint()
    }

    pub fn provenance(self) -> Provenance {
        let mut citation = data::labels().paper[self.paper.0].label.citation.clone();
        if let Some(negative) = self.negative {
            citation.push_str("; ");
            citation.push_str(&data::labels().negative[negative.0].citation);
            citation.push_str(". Estimated scene spectra use the shared Hanatos family distributed by Spektrafilm (CC BY-SA 4.0; assets/spektrafilm/LICENSE-data.txt)");
        }
        Provenance::Photochemical {
            negative: self.negative.map(|v| v.id().into()),
            paper: self.paper.id().into(),
            revision: self.revision().into(),
            generator: self.fingerprint().into(),
            attribution: format!(
                "Antitone reconstruction from {citation}. Neutral-silver model, not manufacturer-authored profiles. Nonspatial algorithms use spektrafilm by Andrea Volpato, https://github.com/andreavolpato/spektrafilm (GPLv3; assets/spektrafilm/LICENSE-code.txt). Own characteristic/sensitivity data; no colour-stock profile."
            ),
        }
    }

    pub(super) fn from_ids(negative: Option<&str>, paper: &str) -> Result<Self, Error> {
        use super::reproduction::unavailable;

        Ok(Self {
            negative: negative
                .map(|id| {
                    Negative::from_id(id).ok_or_else(|| unavailable("black & white negative", id))
                })
                .transpose()?,
            paper: Paper::from_id(paper)
                .ok_or_else(|| unavailable("black & white paper", paper))?,
        })
    }
}
fn fingerprint() -> &'static str {
    static VALUE: OnceLock<String> = OnceLock::new();
    VALUE.get_or_init(|| {
        let mut hash = blake3::Hasher::new();
        for bytes in [
            include_bytes!("monochrome.rs").as_slice(),
            include_bytes!("../processing/characteristic.rs").as_slice(),
            include_bytes!("monochrome/data.rs").as_slice(),
            include_bytes!("lookup.rs").as_slice(),
            include_bytes!("sampling.rs").as_slice(),
            include_bytes!("authoring.rs").as_slice(),
            data::COMPONENTS,
            data::SPECTRAL,
            data::INDEX,
            data::PROVENANCE,
        ] {
            hash.update(bytes);
        }
        format!("monochrome-v2:{}", hash.finalize().to_hex())
    })
}

struct Filming {
    profile: &'static data::Film,
    raw: &'static [f64],
}
impl Filming {
    fn new(negative: Negative) -> Self {
        let catalog = data::catalog();
        let profile = &catalog.negative[negative.0];
        let raw = &catalog.raw[profile.raw_offset..profile.raw_offset + profile.raw_size.pow(2)];
        Self { profile, raw }
    }
    fn raw(&self, rgb: DVec3) -> f64 {
        let xyz = DMat3::from_cols_array_2d(&self.profile.matrix).transpose() * rgb;
        let brightness = xyz.element_sum();
        let x = xyz.x / brightness.max(1e-10);
        let y = xyz.y / brightness.max(1e-10);
        let tc = [
            ((1. - x) * (1. - x)).clamp(0., 1.),
            (y / (1. - x).max(1e-10)).clamp(0., 1.),
        ];
        super::lookup::cubic_2d(self.raw, self.profile.raw_size, tc) * brightness
    }
    fn exposure(&self, rgb: DVec3) -> f64 {
        self.profile.gray_log_h + (self.raw(rgb).max(0.) + 1e-10).log10()
    }
}

enum Film {
    Reference(Curve),
    Stock(Filming),
}

impl Film {
    fn density(&self, rgb: DVec3) -> f64 {
        match self {
            Self::Reference(curve) => curve.density(color::AP1_TO_XYZ.row(1).dot(rgb)),
            Self::Stock(film) => film.profile.exposure.sample(film.exposure(rgb)),
        }
    }
}

pub struct Model {
    selection: Selection,
    paper: &'static data::Paper,
    film: Film,
    gray_density: f64,
}
impl Model {
    pub fn new(selection: impl Into<Selection>) -> Self {
        let selection = selection.into();
        let film = match selection.negative {
            Some(stock) => Film::Stock(Filming::new(stock)),
            None => Film::Reference(Reference::BLACK_AND_WHITE.curve()),
        };
        Self {
            selection,
            paper: &data::catalog().paper[selection.paper.0],
            gray_density: film.density(DVec3::splat(MIDDLE_GREY)),
            film,
        }
    }

    fn exposure(&self, rgb: DVec3) -> f64 {
        // Neutral silver attenuates every wavelength equally. Only printing
        // time changes to place gray; the filter and paper response stay fixed.
        self.paper.positive.gray_log_h + self.gray_density - self.film.density(rgb)
    }
    fn density(&self, log_h: f64) -> f64 {
        self.paper.exposure.sample(log_h)
    }
    pub fn encoded(&self, rgb: DVec3) -> Result<DVec3, Error> {
        require(rgb.is_finite(), "nonfinite B&W input")?;
        let density = self.density(self.exposure(rgb));
        let r = &data::catalog().readout;
        let encoded = data::interpolate(density, r.min, r.max, &r.encoded);
        require(encoded.is_finite(), "nonfinite B&W output")?;
        Ok(DVec3::splat(encoded))
    }
    pub fn bake(&self, size: u32, cancel: &AtomicBool) -> Result<LutAsset, Error> {
        super::authoring::bake(self.selection.name(), size, cancel, &|rgb| {
            self.encoded(rgb)
        })
    }
}
#[cfg(test)]
mod tests;
