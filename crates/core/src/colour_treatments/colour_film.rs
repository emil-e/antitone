//! Antitone colour-negative formation and colour printing. Frontier shares the negative model.
//!
//! Algorithm ports from spektrafilm by Andrea Volpato, GPLv3:
//! https://github.com/andreavolpato/spektrafilm, see assets/formation/provenance.json.
//! See assets/spektrafilm/LICENSE-code.txt. Evaluated profiles/tables are
//! CC BY-SA 4.0; see LICENSE-data.txt and CHANGELOG.txt in that directory.
//! Antitone supplies spectral exposure, S4 development and the reference negative.
use super::{LutAsset, failure, require, storage::Provenance};
use crate::Error;
use glam::{DMat3, DVec3};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, Ordering},
};
mod data;
mod direct_paper;
mod grid;
mod negative;
use grid::CubicGrid;
pub(super) use negative::{Formation, fingerprint as negative_fingerprint};

pub(super) const ATTRIBUTION: &str = concat!(
    "Antitone adapts algorithms and data from spektrafilm, Copyright (c) 2026 Andrea Volpato, ",
    "https://github.com/andreavolpato/spektrafilm. Profile/LUT derivatives: CC BY-SA 4.0, ",
    "https://creativecommons.org/licenses/by-sa/4.0/. ",
    "Antitone modifications include nonspatial factorization, neutral calibration and inverse authoring DRT."
);
const FORMATION_ATTRIBUTION: &str = concat!(
    " Antitone uses S4 development and projects reconstructed material and light spectra onto film sensitivities. ",
    "Reflectance data adapted from Athanor 2027, © 2024–2026 Paulo Cunha Martins - Alchemy Color, ",
    "https://github.com/alchemy-color/athanor (CC BY-SA 4.0, https://creativecommons.org/licenses/by-sa/4.0/)."
);
const EPSILON: f64 = 1e-10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Negative(usize);
impl Negative {
    pub fn all() -> impl ExactSizeIterator<Item = Self> {
        (0..data::labels().negative.len()).map(Self)
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::all().find(|n| n.id() == id)
    }
    pub fn id(self) -> &'static str {
        &data::labels().negative[self.0].id
    }
    pub fn name(self) -> &'static str {
        &data::labels().negative[self.0].name
    }
    pub(super) fn attribution(self) -> String {
        let profile = data::labels().negative[self.0].credit();
        format!(" {profile}{FORMATION_ATTRIBUTION}")
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Paper(usize);
impl Paper {
    pub fn all() -> impl ExactSizeIterator<Item = Self> {
        (0..data::labels().paper.len()).map(Self)
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::all().find(|p| p.id() == id)
    }
    pub fn id(self) -> &'static str {
        &data::labels().paper[self.0].id
    }
    pub fn name(self) -> &'static str {
        &data::labels().paper[self.0].name
    }
}
impl Default for Paper {
    fn default() -> Self {
        Self::from_id("kodak_portra_endura").expect("default colour paper")
    }
}

/// An enabled treatment always has a paper. A missing negative means paper-only;
/// the enclosing optional LutAsset supplies the complete bypass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    pub negative: Option<Negative>,
    pub paper: Paper,
}
impl Selection {
    pub fn name(self) -> String {
        self.negative.map_or_else(
            || self.paper.name().to_owned(),
            |n| format!("{} · {}", n.name(), self.paper.name()),
        )
    }
    pub(super) fn revision(self) -> &'static str {
        &data::labels().revision
    }

    pub(super) fn fingerprint(self) -> &'static str {
        fingerprint(self.negative.is_none())
    }

    pub fn provenance(self) -> Provenance {
        let paper = data::labels().paper[self.paper.0].credit();
        let mut attribution = format!("{ATTRIBUTION} {paper}");
        if let Some(stock) = self.negative {
            attribution.push_str(&stock.attribution());
        } else {
            attribution.push_str(direct_paper::ATTRIBUTION);
        }
        Provenance::Photochemical {
            negative: self.negative.map(|v| v.id().into()),
            paper: self.paper.id().into(),
            revision: self.revision().into(),
            generator: self.fingerprint().into(),
            attribution,
        }
    }

    pub(super) fn from_ids(negative: Option<&str>, paper: &str) -> Result<Self, Error> {
        use super::reproduction::unavailable;

        Ok(Self {
            negative: negative
                .map(|id| Negative::from_id(id).ok_or_else(|| unavailable("colour negative", id)))
                .transpose()?,
            paper: Paper::from_id(paper).ok_or_else(|| unavailable("colour paper", paper))?,
        })
    }
}

fn fingerprint(direct: bool) -> &'static str {
    static FILM: OnceLock<String> = OnceLock::new();
    static DIRECT: OnceLock<String> = OnceLock::new();
    let value = if direct { &DIRECT } else { &FILM };
    value.get_or_init(|| {
        let mut hash = blake3::Hasher::new();
        for bytes in [
            include_bytes!("colour_film.rs").as_slice(),
            include_bytes!("authoring.rs").as_slice(),
            include_bytes!("sampling.rs").as_slice(),
            include_bytes!("colour_film/data.rs").as_slice(),
            include_bytes!("colour_film/grid.rs").as_slice(),
            include_bytes!("lookup.rs").as_slice(),
        ] {
            hash.update(bytes);
        }
        for (name, bytes) in data::FILES {
            hash.update(name.as_bytes());
            hash.update(bytes);
        }
        let model = if direct {
            hash.update(include_bytes!("colour_film/direct_paper.rs"));
            hash.update(direct_paper::COEFFICIENTS);
            "antitone-reference-print-apd-v1"
        } else {
            hash.update(include_bytes!("colour_film/negative.rs"));
            "antitone-colour-print-s4-v1"
        };
        format!("{model}:{}", hash.finalize().to_hex())
    })
}

fn matrix(rows: [[f64; 3]; 3]) -> DMat3 {
    DMat3::from_cols_array_2d(&rows).transpose()
}

/// Source: model/density_curves.py. Endpoints extend constantly, as upstream.
fn density_at(x: f64, axis: &[f64], curves: &[DVec3]) -> DVec3 {
    let k = axis.partition_point(|&v| v <= x);
    if k == 0 {
        curves[0]
    } else if k == axis.len() {
        curves[k - 1]
    } else {
        let f = (x - axis[k - 1]) / (axis[k] - axis[k - 1]);
        curves[k - 1] + (curves[k] - curves[k - 1]) * f
    }
}

fn interpolate_exposure_to_density(h: DVec3, axis: &[f64], curves: &[DVec3]) -> DVec3 {
    DVec3::from_array(std::array::from_fn(|c| density_at(h[c], axis, curves)[c]))
}

fn develop_print_morph(paper: &data::Paper, h: DVec3) -> DVec3 {
    // Curve morphing is evaluated upstream at build time; its effective graph is retained.
    interpolate_exposure_to_density(h, &paper.log_exposure, &paper.density_curves)
}

struct Filming {
    formation: Formation,
    printing: CubicGrid,
}
impl Filming {
    fn new(negative: Negative, pair: &data::Pair, cancel: &AtomicBool) -> Result<Self, Error> {
        let formation = Formation::new(negative, cancel)?;
        let film = formation.profile;
        let maximum = film
            .density_curves
            .iter()
            .copied()
            .fold(DVec3::ZERO, DVec3::max);
        // Pair-specific spectra are projected on demand, never installed as a catalogue of cubes.
        let size = 33;
        let mut values = Vec::with_capacity(size * size * size);
        for r in 0..size {
            if cancel.load(Ordering::Relaxed) {
                return Err(failure("look preparation cancelled"));
            }
            for g in 0..size {
                for b in 0..size {
                    let d = DVec3::new(r as f64, g as f64, b as f64) / (size - 1) as f64 * maximum;
                    values.push(film_cmy_to_print_log_raw(film, pair, d));
                }
            }
        }
        Ok(Self {
            formation,
            printing: CubicGrid {
                size,
                min: DVec3::ZERO,
                max: maximum,
                values,
            },
        })
    }
}

/// Source: PrintingStage._film_cmy_to_print_log_raw and expose, spatial terms disabled.
fn film_cmy_to_print_log_raw(film: &data::Film, pair: &data::Pair, d: DVec3) -> DVec3 {
    project_print(pair, film.spectrum(), d)
}

fn project_print(
    pair: &data::Pair,
    bands: impl Iterator<Item = (usize, DVec3, f64)>,
    coefficients: DVec3,
) -> DVec3 {
    let mut raw = DVec3::ZERO;
    for (i, direction, base) in bands {
        let density = direction.dot(coefficients) + base;
        raw += pair.weights[i] * 10_f64.powf(-density);
    }
    print_log_exposure(raw, pair)
}

fn print_log_exposure(raw: DVec3, pair: &data::Pair) -> DVec3 {
    // Preserve upstream's two epsilon additions, including at the print-exposure boundary.
    ((raw.max(DVec3::ZERO) + DVec3::splat(EPSILON)) * pair.print_exposure + DVec3::splat(EPSILON))
        .map(f64::log10)
}

enum Input {
    Negative(Filming),
    Direct(direct_paper::Driver),
}

pub struct Model {
    selection: Selection,
    input: Input,
    paper: &'static data::Paper,
    scanner: Arc<CubicGrid>,
}
impl Model {
    pub fn new(selection: Selection, cancel: &AtomicBool) -> Result<Self, Error> {
        if cancel.load(Ordering::Relaxed) {
            return Err(failure("look preparation cancelled"));
        }
        let catalog = data::catalog();
        let paper = &catalog.paper[selection.paper.0];
        let pair = catalog
            .pairs
            .iter()
            .find(|p| {
                p.negative.as_deref() == selection.negative.map(Negative::id) && p.paper == paper.id
            })
            .ok_or_else(|| failure("missing printing calibration"))?;
        let input = match selection.negative {
            Some(negative) => Input::Negative(Filming::new(negative, pair, cancel)?),
            None => Input::Direct(direct_paper::Driver::new(pair)?),
        };
        Ok(Self {
            selection,
            input,
            paper,
            scanner: data::scanner(paper)?,
        })
    }

    fn paper_exposure(&self, rgb: DVec3) -> DVec3 {
        match &self.input {
            Input::Negative(film) => film.printing.sample(film.formation.density(rgb)),
            Input::Direct(driver) => driver.expose(rgb),
        }
    }

    /// Evaluate before final LUT sampling. For positive input, off-grid colours
    /// interpolate the fitted negative coefficients before spectral printing.
    pub fn encoded(&self, rgb: DVec3) -> Result<DVec3, Error> {
        require(rgb.is_finite(), "nonfinite colour print input")?;
        self.finish(self.paper_exposure(rgb))
    }

    fn finish(&self, exposure: DVec3) -> Result<DVec3, Error> {
        let calibration = &self.paper.calibration;
        let h = exposure + calibration.log_h_offset;
        let density = develop_print_morph(self.paper, h) * calibration.dye_scale;
        let value = self.scanner.sample(density);
        require(value.is_finite(), "nonfinite colour print output")?;
        Ok(value)
    }

    pub fn bake(&self, size: u32, cancel: &AtomicBool) -> Result<LutAsset, Error> {
        if let Input::Direct(driver) = &self.input {
            let lut = super::sampling::bake_nodes(size, cancel, &|i| {
                self.finish(driver.expose_node(size, i))
            })?;
            return Ok(LutAsset::new(self.selection.name(), lut));
        }
        super::authoring::bake(self.selection.name(), size, cancel, &|rgb| {
            self.encoded(rgb)
        })
    }
}

#[cfg(test)]
mod tests;
