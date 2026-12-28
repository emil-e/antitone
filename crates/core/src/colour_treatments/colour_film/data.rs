//! Validated, source-evaluated data. No upstream interpreter is loaded by the app.
use super::grid::CubicGrid;
use crate::{
    Error,
    colour_treatments::{failure, require},
};
use flate2::read::ZlibDecoder;
use glam::DVec3;
use serde::Deserialize;
use std::{
    io::Read,
    sync::{Arc, OnceLock},
};

include!("../../../../../assets/formation/index.rs");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Entry {
    pub id: String,
    pub name: String,
    credit: String,
}

impl Entry {
    pub(super) fn credit(&self) -> String {
        format!("{}: {}", self.name, self.credit)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Labels {
    pub revision: String,
    pub negative: Vec<Entry>,
    pub paper: Vec<Entry>,
}

pub(super) fn labels() -> &'static Labels {
    static LABELS: OnceLock<Labels> = OnceLock::new();
    LABELS.get_or_init(|| {
        serde_json::from_str(include_str!(
            "../../../../../assets/formation/selection.json"
        ))
        .expect("embedded colour film labels")
    })
}

#[derive(serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Film {
    pub id: String,
    pub name: String,
    pub exposure_file: String,
    pub matrix: [[f64; 3]; 3],
    pub log_exposure: Vec<f64>,
    pub density_curves: Vec<DVec3>,
    pub dyes: Vec<DVec3>,
    pub base: Vec<f64>,
    pub support: Vec<bool>,
}

impl Film {
    pub(super) fn spectrum(&self) -> impl Iterator<Item = (usize, DVec3, f64)> + '_ {
        self.support
            .iter()
            .enumerate()
            .filter(|(_, supported)| **supported)
            .map(|(i, _)| (i, self.dyes[i], self.base[i]))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PrintCalibration {
    pub dye_scale: DVec3,
    pub log_h_offset: DVec3,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Paper {
    pub calibration: PrintCalibration,
    pub id: String,
    pub name: String,
    pub log_exposure: Vec<f64>,
    pub density_curves: Vec<DVec3>,
    pub scanner_min: DVec3,
    pub scanner_max: DVec3,
    pub scanner_file: String,
    #[serde(rename = "positive_gray_logH")]
    pub positive_gray_log_h: DVec3,
    #[serde(skip)]
    pub scanner: OnceLock<Result<Arc<CubicGrid>, Error>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pair {
    pub negative: Option<String>,
    pub paper: String,
    pub weights: Vec<DVec3>,
    pub print_exposure: f64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReferenceGrid {
    pub size: u32,
    pub coordinates: String,
    pub density_blake3: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reference {
    pub grid: ReferenceGrid,
    pub grey: Vec<f64>,
    pub directions: Vec<DVec3>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Catalog {
    pub schema: u32,
    pub reference: Reference,
    pub revision: String,
    pub spectra_size: usize,
    pub wavelengths: usize,
    pub scanner_size: usize,
    pub negative: Vec<Film>,
    pub paper: Vec<Paper>,
    pub pairs: Vec<Pair>,
    pub authoring_reference: [f64; 9],
}

pub(super) fn component(name: &str) -> Result<&'static [u8], Error> {
    FILES
        .iter()
        .find(|(file, _)| *file == name)
        .map(|(_, bytes)| *bytes)
        .ok_or_else(|| failure(format!("missing colour film data: {name}")))
}

pub(super) fn decompress(name: &str) -> Result<Vec<u8>, Error> {
    inflate(component(name)?)
}

fn inflate(bytes: &[u8]) -> Result<Vec<u8>, Error> {
    let mut result = Vec::new();
    ZlibDecoder::new(bytes)
        .take(32 * 1024 * 1024 + 1)
        .read_to_end(&mut result)
        .map_err(failure)?;
    require(
        result.len() <= 32 * 1024 * 1024,
        "colour film component exceeds data bound",
    )?;
    Ok(result)
}

fn validate_curve(axis: &[f64], curves: &[DVec3]) -> Result<(), Error> {
    require(
        axis.len() >= 2
            && axis.len() == curves.len()
            && axis.iter().all(|v| v.is_finite())
            && axis.windows(2).all(|v| v[1] > v[0])
            && curves.iter().all(|v| v.is_finite()),
        "invalid colour film characteristic curve",
    )
}

pub(super) fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| load_catalog().expect("validated embedded colour film catalogue"))
}

fn load_catalog() -> Result<Catalog, Error> {
    let value: Catalog = serde_json::from_slice(&decompress("catalog.json.z")?).map_err(failure)?;
    require(
        value.schema == 7
            && value.revision.len() == 40
            && value.revision.bytes().all(|b| b.is_ascii_hexdigit())
            && value.wavelengths == 81
            && (4..=513).contains(&value.spectra_size)
            && (4..=129).contains(&value.scanner_size)
            && value.authoring_reference == crate::colour_treatments::authoring::REFERENCE,
        "unsupported colour film catalogue/reference",
    )?;
    let labels = labels();
    require(
        labels.revision == value.revision
            && labels
                .negative
                .iter()
                .map(|v| (&v.id, &v.name))
                .eq(value.negative.iter().map(|v| (&v.id, &v.name)))
            && labels
                .paper
                .iter()
                .map(|v| (&v.id, &v.name))
                .eq(value.paper.iter().map(|v| (&v.id, &v.name))),
        "colour film label/data mismatch",
    )?;
    let reference = &value.reference;
    require(
        reference.grid.size == crate::colour_treatments::authoring::DEFAULT_GRID
            && reference.grid.coordinates == crate::colour_treatments::smooth::CONTRACT
            && reference.grid.density_blake3.len() == 64
            && reference.grey.len() == 61
            && reference.directions.len() == 61
            && reference.grey.iter().all(|d| d.is_finite() && *d >= 0.)
            && reference.directions.iter().all(|v| v.is_finite()),
        "invalid spectral reference negative",
    )?;
    let w = value.wavelengths;
    for f in &value.negative {
        validate_curve(&f.log_exposure, &f.density_curves)?;
        require(
            f.dyes.len() == w
                && f.base.len() == w
                && f.support.len() == w
                && f.dyes.iter().all(|v| v.is_finite())
                && f.base.iter().all(|v| v.is_finite())
                && f.matrix.iter().flatten().all(|v| v.is_finite())
                && f.density_curves.iter().all(|d| d.min_element() >= 0.),
            "invalid colour film negative data",
        )?;
    }
    for p in &value.paper {
        validate_curve(&p.log_exposure, &p.density_curves)?;
        require(
            p.calibration.dye_scale.is_finite()
                && p.calibration.dye_scale.min_element() > 0.
                && p.calibration.log_h_offset.is_finite()
                && p.scanner_min.is_finite()
                && p.scanner_max.is_finite()
                && (p.scanner_max - p.scanner_min).min_element() > 0.
                && p.positive_gray_log_h.is_finite(),
            "invalid colour film paper data",
        )?;
    }
    for pair in &value.pairs {
        require(
            pair.weights.len() == w
                && pair
                    .weights
                    .iter()
                    .all(|v| v.is_finite() && v.min_element() >= 0.)
                && pair.print_exposure.is_finite()
                && pair.print_exposure > 0.
                && pair
                    .negative
                    .as_ref()
                    .is_none_or(|id| value.negative.iter().any(|f| f.id == *id))
                && value.paper.iter().any(|p| p.id == pair.paper),
            "invalid colour film printing calibration",
        )?;
    }
    require(
        value.pairs.len() == (value.negative.len() + 1) * value.paper.len(),
        "incomplete colour film pair catalogue",
    )?;
    Ok(value)
}

pub(super) fn table(name: &str, count: usize) -> Result<Vec<DVec3>, Error> {
    triples(component(name)?, count, |v| {
        DVec3::from_array(v.map(f64::from))
    })
}

pub(super) fn triples<T>(
    packed: &[u8],
    count: usize,
    convert: impl Fn([f32; 3]) -> T,
) -> Result<Vec<T>, Error> {
    let bytes = inflate(packed)?;
    require(
        bytes.len() == count * 12,
        "invalid three-channel table length",
    )?;
    bytes
        .as_chunks::<12>()
        .0
        .iter()
        .map(|b| {
            let v = std::array::from_fn(|c| {
                f32::from_le_bytes(b[c * 4..c * 4 + 4].try_into().unwrap())
            });
            require(
                v.iter().all(|x| x.is_finite()),
                "nonfinite three-channel table",
            )?;
            Ok(convert(v))
        })
        .collect()
}

pub(super) fn scanner(paper: &Paper) -> Result<Arc<CubicGrid>, Error> {
    paper
        .scanner
        .get_or_init(|| {
            let size = catalog().scanner_size;
            let values = table(&paper.scanner_file, size.pow(3))?;
            Ok(Arc::new(CubicGrid {
                size,
                min: paper.scanner_min,
                max: paper.scanner_max,
                values,
            }))
        })
        .clone()
}
