//! Immutable numeric colour treatments; provenance is separate from execution.
use crate::{Error, photographic::stages::look::decode};
use glam::DVec3;
use std::sync::Arc;
mod chain;
pub use chain::LutChain;
#[cfg(feature = "project")]
pub use chain::Treatments;

#[cfg(feature = "project")]
pub mod authoring;
#[cfg(feature = "project")]
pub mod colour_film;
#[cfg(feature = "project")]
pub mod frontier;
#[cfg(feature = "project")]
mod lookup;
#[cfg(feature = "project")]
pub mod monochrome;
#[cfg(feature = "project")]
mod records;
#[cfg(feature = "project")]
pub mod reproduction;
#[cfg(feature = "project")]
mod sampling;
#[cfg(feature = "project")]
mod smooth;

#[cfg(feature = "project")]
const SPEKTRAFILM_REVISION: &str = "3bb2c2d2801ff68b92019cf1dbcbb133d60832bc";

#[cfg(all(test, feature = "project", feature = "gpu"))]
pub(crate) mod reference;

#[cfg(feature = "project")]
pub mod cache;

#[cfg(feature = "project")]
pub mod storage;
#[cfg(feature = "project")]
pub(crate) use storage::{MAX_EMBEDDED_TEXT_BYTES, decode_lut, encode_samples};

pub const CONTRACT: &str = "acescct-ap1-d60-tetrahedral-v1";
pub const MAX_GRID_SIZE: u32 = 129;
pub const MAX_IMPORT_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_NODE_BYTES: usize =
    MAX_GRID_SIZE as usize * MAX_GRID_SIZE as usize * MAX_GRID_SIZE as usize * 12;

pub fn failure(message: impl std::fmt::Display) -> Error {
    Error::Rendering(format!("Colour treatment: {message}"))
}

pub(crate) fn require(condition: bool, message: &str) -> Result<(), Error> {
    if condition {
        Ok(())
    } else {
        Err(failure(message))
    }
}

/// Identity includes every value affecting interpolation, not labels or source names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LutId(pub(crate) [u8; 32]);

impl LutId {
    pub fn bytes(self) -> [u8; 32] {
        self.0
    }
}

impl std::fmt::Display for LutId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

/// Numeric sampling contract, independent of the author and the chain slot.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Coordinates {
    Uniform {
        min: [f32; 3],
        max: [f32; 3],
    },
    #[cfg(feature = "project")]
    SmoothRgb,
}

impl Coordinates {
    fn contract(self) -> &'static str {
        match self {
            Self::Uniform { .. } => CONTRACT,
            #[cfg(feature = "project")]
            Self::SmoothRgb => smooth::CONTRACT,
        }
    }

    fn domain(self) -> ([f32; 3], [f32; 3]) {
        match self {
            Self::Uniform { min, max } => (min, max),
            #[cfg(feature = "project")]
            Self::SmoothRgb => (
                [authoring::DOMAIN_MIN as f32; 3],
                [authoring::domain_max() as f32; 3],
            ),
        }
    }

    pub(crate) fn position(self, input: DVec3) -> DVec3 {
        match self {
            Self::Uniform { min, max } => {
                let lo = DVec3::from_array(min.map(f64::from));
                let hi = DVec3::from_array(max.map(f64::from));
                (input.clamp(lo, hi) - lo) / (hi - lo)
            }
            #[cfg(feature = "project")]
            Self::SmoothRgb => smooth::position(input),
        }
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn tone(self) -> [f32; 4] {
        match self {
            Self::Uniform { .. } => [0.; 4],
            #[cfg(feature = "project")]
            Self::SmoothRgb => smooth::tone_parameters(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Lut3D {
    size: u32,
    coordinates: Coordinates,
    nodes: Arc<[[f32; 3]]>,
    id: LutId,
}

impl PartialEq for Lut3D {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Lut3D {
    /// Uniform ACEScct input axes, as for imported .cube files.
    pub fn new(
        size: u32,
        min: [f32; 3],
        max: [f32; 3],
        nodes: Vec<[f32; 3]>,
    ) -> Result<Self, Error> {
        Self::with_coordinates(size, Coordinates::Uniform { min, max }, nodes)
    }

    fn with_coordinates(
        size: u32,
        coordinates: Coordinates,
        nodes: Vec<[f32; 3]>,
    ) -> Result<Self, Error> {
        let (min, max) = coordinates.domain();
        require(
            (2..=MAX_GRID_SIZE).contains(&size),
            "unsupported 3D LUT size (expected 2–129)",
        )?;
        require(
            nodes.len() == (size as usize).pow(3),
            "3D LUT node count differs from its dimensions",
        )?;
        for c in 0..3 {
            let span = max[c] - min[c];
            require(
                min[c].is_finite()
                    && max[c].is_finite()
                    && span.is_finite()
                    && span > 0.
                    && (1. / span).is_finite(),
                "invalid or unsupported LUT input domain",
            )?;
        }
        require(
            nodes
                .iter()
                .flatten()
                .all(|v| v.is_finite() && (decode(f64::from(*v)) as f32).is_finite()),
            "LUT output cannot be decoded to finite scene-linear float32",
        )?;
        let mut hash = blake3::Hasher::new();
        hash.update(coordinates.contract().as_bytes());
        hash.update(&size.to_le_bytes());
        for v in min.iter().chain(max.iter()).chain(nodes.iter().flatten()) {
            hash.update(&v.to_le_bytes());
        }
        let id = LutId(*hash.finalize().as_bytes());
        Ok(Self {
            size,
            coordinates,
            nodes: nodes.into(),
            id,
        })
    }

    pub fn id(&self) -> LutId {
        self.id
    }

    pub fn size(&self) -> u32 {
        self.size
    }

    pub fn domain(&self) -> ([f32; 3], [f32; 3]) {
        self.coordinates.domain()
    }

    pub(crate) fn coordinates(&self) -> Coordinates {
        self.coordinates
    }

    pub fn nodes(&self) -> &[[f32; 3]] {
        &self.nodes
    }
}

#[cfg(feature = "project")]
fn valid_material_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub(crate) fn display_name_or<'a>(name: &'a str, fallback: &'a str) -> &'a str {
    if name.len() > 512 || name.trim().is_empty() || name.chars().any(char::is_control) {
        fallback
    } else {
        name
    }
}

/// A display name and the numeric LUT used by rendering.
#[derive(Debug, Clone, PartialEq)]
pub struct LutAsset {
    name: String,
    lut: Arc<Lut3D>,
}

impl LutAsset {
    pub fn new(name: String, lut: Arc<Lut3D>) -> Self {
        Self { name, lut }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn display_name(&self) -> &str {
        display_name_or(&self.name, "Unnamed LUT")
    }

    pub fn lut(&self) -> &Arc<Lut3D> {
        &self.lut
    }
    pub fn id(&self) -> LutId {
        self.lut.id()
    }
    /// `.cube` carries no reliable colour-space declaration. Import explicitly means CONTRACT.
    /// 1D shapers, display/colour conversions and unknown directives are not inferred or repaired.
    pub fn import_cube(text: &str, fallback_name: &str) -> Result<Self, Error> {
        require(
            text.len() <= MAX_IMPORT_BYTES,
            "LUT file exceeds the import budget",
        )?;
        let mut size = None;
        let mut min = None;
        let mut max = None;
        let mut title = None;
        let mut nodes = Vec::new();
        for (index, raw) in text.lines().enumerate() {
            let line = raw.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fail = |message: &str| failure(format!("line {}: {message}", index + 1));
            if let Some(value) = line
                .strip_prefix("TITLE ")
                .or_else(|| line.strip_prefix("TITLE\t"))
            {
                require(
                    title.is_none() && nodes.is_empty(),
                    "duplicate or misplaced TITLE",
                )?;
                title = Some(parse_title(value).map_err(|e| fail(&e.to_string()))?);
                continue;
            }
            let content = line.split('#').next().unwrap().trim();
            let fields = content.split_whitespace().take(5).collect::<Vec<_>>();
            require(fields.len() <= 4, "too many fields in LUT line")?;
            if fields.is_empty() {
                continue;
            }
            match fields[0] {
                "LUT_3D_SIZE" => {
                    require(
                        size.is_none() && nodes.is_empty() && fields.len() == 2,
                        "duplicate or malformed LUT_3D_SIZE",
                    )?;
                    let n = fields[1]
                        .parse::<u32>()
                        .map_err(|_| fail("invalid grid size"))?;
                    require(
                        (2..=MAX_GRID_SIZE).contains(&n),
                        "unsupported 3D LUT size (expected 2–129)",
                    )?;
                    size = Some(n);
                }
                "DOMAIN_MIN" | "DOMAIN_MAX" => {
                    require(nodes.is_empty(), "domain must precede LUT data")?;
                    let entry = if fields[0] == "DOMAIN_MIN" {
                        &mut min
                    } else {
                        &mut max
                    };
                    require(
                        entry.is_none() && fields.len() == 4,
                        "duplicate or malformed input domain",
                    )?;
                    *entry = Some(
                        parse_triplet(&fields[1..]).map_err(|_| fail("invalid domain values"))?,
                    );
                }
                _ => {
                    let n = size.ok_or_else(|| fail("expected LUT_3D_SIZE before data"))?;
                    require(nodes.len() < (n as usize).pow(3), "too many LUT nodes")?;
                    nodes.push(parse_triplet(&fields).map_err(|_| {
                        fail("expected three finite values; unsupported directives/shapers reject")
                    })?);
                }
            }
        }
        let size = size.ok_or_else(|| failure("missing LUT_3D_SIZE"))?;
        let lut = Lut3D::new(size, min.unwrap_or([0.; 3]), max.unwrap_or([1.; 3]), nodes)?;
        Ok(Self::new(
            title.unwrap_or_else(|| fallback_name.to_owned()),
            Arc::new(lut),
        ))
    }
}
fn parse_title(value: &str) -> Result<String, Error> {
    let value = value.trim();
    let content = value
        .strip_prefix('"')
        .ok_or_else(|| failure("TITLE must be quoted"))?;
    let mut title = String::new();
    let mut escaped = false;
    for (i, c) in content.char_indices() {
        if escaped {
            title.push(c);
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == '"' {
            let suffix = content[i + 1..].trim();
            require(
                suffix.is_empty() || suffix.starts_with('#'),
                "invalid TITLE suffix",
            )?;
            return Ok(title);
        } else {
            title.push(c);
        }
        require(title.len() <= 256, "TITLE exceeds the look-name budget")?;
    }
    Err(failure("unterminated TITLE"))
}
fn parse_triplet(fields: &[&str]) -> Result<[f32; 3], Error> {
    require(fields.len() == 3, "expected three LUT values")?;
    let mut result = [0.; 3];
    for (out, field) in result.iter_mut().zip(fields) {
        *out = field
            .parse::<f32>()
            .map_err(|_| failure("invalid LUT number"))?;
        require(out.is_finite(), "nonfinite LUT number")?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn identity(n: u32) -> Lut3D {
        let mut nodes = Vec::new();
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    nodes.push([r, g, b].map(|v| -0.5 + v as f32 / (n - 1) as f32 * 1.5));
                }
            }
        }
        Lut3D::new(n, [-0.5; 3], [1.; 3], nodes).unwrap()
    }

    #[test]
    fn tetrahedral_identity_covers_signed_values_all_tetrahedra_and_endpoints() {
        let lut = identity(3);
        for r in -2..=4 {
            for g in -2..=4 {
                for b in -2..=4 {
                    let input = DVec3::new(r as f64, g as f64, b as f64) * 0.25;
                    assert!(
                        (lut.sample_encoded(input).unwrap() - input)
                            .abs()
                            .max_element()
                            < 1e-14
                    );
                }
            }
        }
        let scene = DVec3::new(-0.01, 0.18, 20.);
        assert!((lut.apply(scene).unwrap() - scene).abs().max_element() < 1e-12);
    }
    #[test]
    fn tetrahedral_corner_products_form_hinges_in_all_six_orders_and_on_ties() {
        let mut nodes = Vec::new();
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    nodes.push([(r * g) as f32, (g * b) as f32, (b * r) as f32]);
                }
            }
        }
        let lut = Lut3D::new(2, [0.; 3], [1.; 3], nodes).unwrap();
        // On each tetrahedron the corner products extend as min of each axis pair;
        // trilinear interpolation would give products such as 0.2*0.5 instead.
        for point in [
            [0.2, 0.5, 0.8],
            [0.2, 0.8, 0.5],
            [0.5, 0.2, 0.8],
            [0.5, 0.8, 0.2],
            [0.8, 0.2, 0.5],
            [0.8, 0.5, 0.2],
            [0.2, 0.2, 0.8],
            [0.2, 0.8, 0.2],
            [0.8, 0.2, 0.2],
            [0.5; 3],
            [0.; 3],
            [1.; 3],
            [0., 0.5, 1.],
        ] {
            let [r, g, b]: [f64; 3] = point;
            let expected = DVec3::new(r.min(g), g.min(b), b.min(r));
            assert!(
                (lut.sample_encoded(DVec3::from_array(point)).unwrap() - expected)
                    .abs()
                    .max_element()
                    < 1e-14
            );
        }
    }

    #[test]
    fn finite_inputs_clip_to_boundary_without_regrading_in_range_channels() {
        let lut = identity(3);
        let encoded = DVec3::new(-0.6, 0.3, 1.5);
        let expected = DVec3::new(-0.5, encoded.y, 1.);
        assert!(
            (lut.sample_encoded(encoded).unwrap() - expected)
                .abs()
                .max_element()
                < 1e-14
        );
        let extreme = lut.apply(DVec3::new(-f64::MAX, f64::MAX, 0.18)).unwrap();
        let expected = DVec3::new(decode(-0.5), decode(1.), 0.18);
        assert!((extreme - expected).abs().max_element() < 1e-12);
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(lut.sample_encoded(DVec3::splat(value)).is_err());
            assert!(lut.apply(DVec3::splat(value)).is_err());
        }
    }

    #[test]
    fn oversized_lines_and_titles_reject_before_unbounded_token_or_name_collection() {
        let line = "0 ".repeat(1 << 19);
        let error = LutAsset::import_cube(&format!("LUT_3D_SIZE 2\n{line}"), "test").unwrap_err();
        assert!(error.to_string().contains("too many fields"));
        let error = LutAsset::import_cube(&format!("TITLE \"{}\"\n", "x".repeat(1024)), "test")
            .unwrap_err();
        assert!(error.to_string().contains("name budget"));
    }

    #[test]
    fn malformed_assets_reject_before_use() {
        assert!(Lut3D::new(1, [0.; 3], [1.; 3], vec![]).is_err());
        assert!(Lut3D::new(130, [0.; 3], [1.; 3], vec![]).is_err());
        assert!(Lut3D::new(2, [0.; 3], [0.; 3], vec![[0.; 3]; 8]).is_err());
        assert!(Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.; 3]; 7]).is_err());
        assert!(Lut3D::new(2, [0.; 3], [1.; 3], vec![[f32::NAN; 3]; 8]).is_err());
        assert!(Lut3D::new(2, [0.; 3], [1.; 3], vec![[100.; 3]; 8]).is_err());
    }

    #[test]
    fn imports_preserve_order_domain_dimension_and_negative_outputs() {
        let text = "TITLE \"My # Look\" # comment\nLUT_3D_SIZE 2\nDOMAIN_MIN -0.5 -0.5 -0.5\nDOMAIN_MAX 1 1 1\n-0.5 -0.5 -0.5\n1 -0.5 -0.5\n-0.5 1 -0.5\n1 1 -0.5\n-0.5 -0.5 1\n1 -0.5 1\n-0.5 1 1\n1 1 1\n";
        let asset = LutAsset::import_cube(text, "fallback").unwrap();
        assert_eq!(asset.name(), "My # Look");
        let blank_title = text.replace("My # Look", "");
        let untitled = LutAsset::import_cube(&blank_title, "fallback").unwrap();
        assert_eq!(untitled.name(), "");
        assert_eq!(untitled.id(), asset.id());
        assert_eq!(
            parse_title("\"A # B\" # comment \"quoted\"").unwrap(),
            "A # B"
        );
        assert_eq!(parse_title("\"A \\\"B\\\"\"").unwrap(), "A \"B\"");
        assert!(parse_title("\"unterminated").is_err());
        assert_eq!(*asset.lut(), Arc::new(identity(2)));
        for bad in [
            text.replace("LUT_3D_SIZE 2", "LUT_1D_SIZE 2"),
            text.replace("DOMAIN_MAX 1 1 1", "DOMAIN_MAX 0 0 0\nDOMAIN_MAX 1 1 1"),
            text.replace("-0.5 -0.5 -0.5\n1", "NaN -0.5 -0.5\n1"),
            format!("{text}0 0 0\n"),
            text.replace("1 1 1\n", ""),
        ] {
            assert!(LutAsset::import_cube(&bad, "fallback").is_err());
        }
    }

    #[test]
    fn numeric_identity_excludes_name_origin_but_includes_all_execution_values() {
        let a = identity(2);
        let mut data = a.nodes().to_vec();
        data[0][0] += 0.001;
        let (min, max) = a.domain();
        let b = Lut3D::new(2, min, max, data).unwrap();
        assert_ne!(a.id(), b.id());
        assert_ne!(a.id(), identity(3).id());
        let asset = LutAsset::new("one".into(), Arc::new(a.clone()));
        let other = LutAsset::new("two".into(), Arc::new(a));
        assert_eq!(asset.id(), other.id());
        assert_ne!(asset, other);
    }
}
