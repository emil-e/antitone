//! Derived source geometry shared by consumers; sampling and composition remain accepted edits.
use crate::{
    Error,
    crop::Crop,
    geometry::SourceRegion,
    project::{Project, SourceId},
    scan_regions::{PictureGeometry, Quad},
    source::Development,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
};

mod geometry;
mod sampling;
mod store;
pub use sampling::SamplingAreas;
pub use store::{Request, Store};

#[cfg(test)]
mod tests;

pub const VERSION: u32 = 10;

fn invalid(message: &'static str) -> Error {
    Error::InvalidParameter(message)
}

/// Inward unit normal and source-pixel offset: `a*x + b*y >= c` is inside.
pub type Plane = [f64; 3];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Boundary {
    Measured {
        plane: Plane,
    },
    Inferred {
        plane: Plane,
    },
    /// The physical boundary is beyond available camera coverage; no position is fabricated.
    CameraClipped,
    Unknown,
}

impl Boundary {
    pub fn plane(&self) -> Option<Plane> {
        match self {
            Self::Measured { plane } | Self::Inferred { plane } => Some(*plane),
            Self::CameraClipped | Self::Unknown => None,
        }
    }

    pub fn is_measured(&self) -> bool {
        matches!(self, Self::Measured { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Region {
    /// Clockwise source-plane basis in radians, independent of user orientation.
    pub angle: f64,
    /// Source Y-axis deviation from the perpendicular to X, in radians. Unequal
    /// raster scales can skew those transformed axes even when their bounds are absent.
    pub skew: f64,
    /// Left, right, top, bottom. Camera limits are censoring, not measured picture edges.
    pub boundaries: [Boundary; 4],
}

impl Region {
    pub fn validate(&self) -> Result<(), Error> {
        if !self.angle.is_finite()
            || self.angle.abs() > std::f64::consts::PI
            || !self.skew.is_finite()
            || self.skew.abs() >= std::f64::consts::FRAC_PI_2
        {
            return Err(invalid("invalid spatial region angle"));
        }
        let (s, c) = self.angle.sin_cos();
        let normals = [[c, s], [-c, -s], [-s, c], [s, -c]];
        for (boundary, normal) in self.boundaries.iter().zip(normals) {
            if let Some([a, b, offset]) = boundary.plane()
                && (!a.is_finite()
                    || !b.is_finite()
                    || !offset.is_finite()
                    || (a.hypot(b) - 1.).abs() > 1e-8
                    || a * normal[0] + b * normal[1] <= 0.)
            {
                return Err(invalid("invalid spatial region boundary"));
            }
        }
        if self.boundaries.iter().all(|b| b.plane().is_some()) {
            let quad = self
                .physical_quad()
                .ok_or(invalid("spatial boundaries do not enclose a region"))?;
            if !crate::scan_regions::Areas::coverage(quad)?
                .area()
                .is_finite()
            {
                return Err(invalid("spatial region area overflow"));
            }
            if self
                .boundaries
                .iter()
                .filter_map(Boundary::plane)
                .any(|[a, b, c]| quad.iter().any(|p| a * p[0] + b * p[1] < c - 1e-7))
            {
                return Err(invalid("inconsistent spatial region boundaries"));
            }
        }
        Ok(())
    }

    pub fn physical_quad(&self) -> Option<Quad> {
        let planes: Vec<_> = self
            .boundaries
            .iter()
            .map(Boundary::plane)
            .collect::<Option<_>>()?;
        let intersect = |a: Plane, b: Plane| {
            let det = a[0] * b[1] - a[1] * b[0];
            (det.abs() > 1e-12).then(|| {
                [
                    (a[2] * b[1] - a[1] * b[2]) / det,
                    (a[0] * b[2] - a[2] * b[0]) / det,
                ]
            })
        };
        Some([
            intersect(planes[0], planes[2])?,
            intersect(planes[1], planes[2])?,
            intersect(planes[1], planes[3])?,
            intersect(planes[0], planes[3])?,
        ])
    }

    /// Convert the detector's raster basis without losing unequal source scales or source origin.
    pub fn from_picture(
        frame: &PictureGeometry,
        active: SourceRegion,
        measured: [bool; 4],
    ) -> Result<Self, Error> {
        active.validate()?;
        if frame.size.contains(&0) || !frame.angle.is_finite() || frame.angle.abs() > 6. {
            return Err(invalid("invalid picture geometry for spatial metadata"));
        }
        let scale = [
            f64::from(active.width) / f64::from(frame.size[0]),
            f64::from(active.height) / f64::from(frame.size[1]),
        ];
        let (s, c) = frame.angle.to_radians().sin_cos();
        let normals = [[c, s], [-c, -s], [-s, c], [s, -c]];
        let boundaries = std::array::from_fn(|side| {
            let Some(bound) = frame.sides[side] else {
                return Boundary::Unknown;
            };
            let normal = [normals[side][0] / scale[0], normals[side][1] / scale[1]];
            let length = normal[0].hypot(normal[1]);
            let offset = if side.is_multiple_of(2) {
                bound
            } else {
                -bound
            };
            let plane = [
                normal[0] / length,
                normal[1] / length,
                (offset + normal[0] * f64::from(active.x) + normal[1] * f64::from(active.y))
                    / length,
            ];
            if measured[side] {
                Boundary::Measured { plane }
            } else {
                Boundary::Inferred { plane }
            }
        });
        let angle = (scale[1] * s).atan2(scale[0] * c);
        let region = Self {
            angle,
            skew: (scale[1] * c).atan2(-scale[0] * s) - angle - std::f64::consts::FRAC_PI_2,
            boundaries,
        };
        region.validate()?;
        Ok(region)
    }

    /// Available, inscribed geometry, before any consumer margin. Unknown sides do not certify it.
    pub fn visible_crop(&self, active: SourceRegion, limits: &[Plane]) -> Result<Crop, Error> {
        self.validate()?;
        if self
            .boundaries
            .iter()
            .any(|b| matches!(b, Boundary::Unknown))
            || !self.boundaries.iter().any(Boundary::is_measured)
        {
            return Err(Error::UnusableSample("picture extent is unresolved"));
        }

        geometry::visible_crop(
            active,
            self.angle,
            self.boundaries
                .iter()
                .filter_map(Boundary::plane)
                .chain(limits.iter().copied()),
        )
    }

    pub(crate) fn measured_extent(&self, active: SourceRegion, axis: usize) -> Option<f64> {
        let angle = self.angle
            + if axis == 0 {
                0.
            } else {
                std::f64::consts::FRAC_PI_2 + self.skew
            };
        let (s, c) = angle.sin_cos();
        let nominal = [c, s];
        // Rounded/anisotropic rasters map orthogonal detector axes to source parallelograms.
        // Use the other observed axis when available, rather than treating the source pose
        // normal as its tangent and silently changing the learned Euclidean extent.
        let other = (1 - axis) * 2;
        let direction = self.boundaries[other]
            .plane()
            .or(self.boundaries[other + 1].plane())
            .map_or(nominal, |[a, b, _]| {
                let mut tangent = if axis == 0 { [b, -a] } else { [-b, a] };
                let sign = if tangent[0] * nominal[0] + tangent[1] * nominal[1] < 0. {
                    -1.
                } else {
                    1.
                };
                let length = tangent[0].hypot(tangent[1]);
                tangent.iter_mut().for_each(|v| *v *= sign / length);
                tangent
            });
        let center = Crop::from_region(active).center;
        let position = |side| {
            let Boundary::Measured { plane: [a, b, k] } = self.boundaries[side] else {
                return None;
            };
            let denominator = a * direction[0] + b * direction[1];
            (denominator.abs() > 1e-12).then_some((k - a * center[0] - b * center[1]) / denominator)
        };
        let size = position(axis * 2 + 1)? - position(axis * 2)?;
        (size.is_finite() && size > 0.).then_some(size)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub source: SourceId,
    pub source_path: PathBuf,
    pub development: Development,
    /// Identity only when correction participated in measurement; grades are never dependencies.
    pub correction: Option<[u8; 32]>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceRegions {
    pub input: Input,
    pub observation: Option<Region>,
    pub picture: Option<Region>,
    pub film: Option<Region>,
    pub holder_opening: Option<Region>,
    pub sampling: SamplingAreas,
    /// Coarse film/holder/light/unknown classification, not a precise physical contour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<crate::scan_regions::Material>,
}

impl SourceRegions {
    /// Finished automatic suggestions, copied for review without changing shared results.
    pub fn sampling_areas(&self) -> crate::scan_regions::Areas {
        self.sampling.areas(self.material.clone())
    }

    /// Nominal picture framing. Missing film or holder coverage does not move its edges.
    pub fn picture_crop(&self) -> Result<Crop, Error> {
        self.input.development.validate()?;
        let picture = self
            .picture
            .as_ref()
            .ok_or(Error::UnusableSample("picture region is unavailable"))?;
        picture.visible_crop(self.input.development.layout.active_area.into(), &[])
    }

    /// Nominal picture sampling window; consumers still qualify film/material footprints.
    pub fn picture_sampling(&self, inset_source_pixels: f64) -> Result<Quad, Error> {
        let mut crop = self.picture_crop()?;
        if !inset_source_pixels.is_finite() || inset_source_pixels < 0. {
            return Err(invalid("invalid spatial sampling inset"));
        }
        let removed = 2. * inset_source_pixels.ceil();
        if crop.size.iter().any(|&n| removed >= f64::from(n)) {
            return Err(Error::UnusableSample(
                "no picture remains after sampling inset",
            ));
        }
        crop.size = crop.size.map(|n| n - removed as u32);
        Ok(crop.coverage()?.corners().map(|p| p.0))
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommonSize {
    pub extent: [Option<f64>; 2],
    pub observations: [Vec<SourceId>; 2],
}

impl CommonSize {
    pub fn fit(sources: &[SourceRegions]) -> Self {
        Self::from_measurements(&Self::measurements(sources))
    }

    pub(crate) fn measurements(sources: &[SourceRegions]) -> [Vec<(SourceId, f64)>; 2] {
        Self::from_observations(sources.iter().map(|source| {
            (
                source.input.source,
                source.input.development.layout.active_area.into(),
                source.observation.as_ref(),
            )
        }))
    }

    pub(crate) fn from_observations<'a>(
        observations: impl Iterator<Item = (SourceId, SourceRegion, Option<&'a Region>)>,
    ) -> [Vec<(SourceId, f64)>; 2] {
        let mut values = [Vec::new(), Vec::new()];
        for (id, active, observation) in observations {
            let Some(observation) = observation else {
                continue;
            };
            for (axis, extents) in values.iter_mut().enumerate() {
                if let Some(size) = observation.measured_extent(active, axis) {
                    extents.push((id, size));
                }
            }
        }
        for extents in &mut values {
            extents.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.0.cmp(&b.0.0)));
        }
        values
    }

    pub(crate) fn from_measurements(values: &[impl AsRef<[(SourceId, f64)]>; 2]) -> Self {
        let extent = values.each_ref().map(|axis| {
            let axis = axis.as_ref();
            let n = axis.len();
            (n > 0).then(|| 0.5 * (axis[(n - 1) / 2].1 + axis[n / 2].1))
        });
        let observations = values.each_ref().map(|axis| {
            let mut ids: Vec<_> = axis.as_ref().iter().map(|(id, _)| *id).collect();
            ids.sort_by_key(|id| id.0);
            ids
        });
        Self {
            extent,
            observations,
        }
    }

    fn matches_observations(&self, sources: &[SourceRegions]) -> bool {
        let mut values = Self::measurements(sources);
        for (axis, donors) in values.iter_mut().zip(&self.observations) {
            if donors.len() < 2 && donors.len() != axis.len() {
                return false;
            }
            axis.retain(|(id, _)| donors.binary_search_by_key(&id.0, |id| id.0).is_ok());
        }
        *self == Self::from_measurements(&values)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollRegions {
    pub white_balance: [f64; 4],
    pub sources: Vec<SourceRegions>,
    pub common_size: CommonSize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub version: u32,
    /// A complete search result for the captured roll, or no prepared evidence.
    pub roll: Option<RollRegions>,
}

impl Default for Metadata {
    fn default() -> Self {
        Self {
            version: VERSION,
            roll: None,
        }
    }
}

impl Metadata {
    pub fn validate(&self) -> Result<(), Error> {
        if self.version != VERSION {
            return Err(invalid("unsupported spatial metadata version"));
        }
        let Some(roll) = &self.roll else {
            return Ok(());
        };
        crate::source::validate_white_balance(roll.white_balance)?;
        if roll.sources.is_empty()
            || roll
                .common_size
                .extent
                .iter()
                .flatten()
                .any(|v| !v.is_finite() || *v <= 0.)
        {
            return Err(invalid("invalid spatial metadata roll"));
        }
        let mut identities = HashSet::new();
        for source in &roll.sources {
            source.input.development.validate()?;
            if let Some(material) = &source.material {
                material.validate()?;
            }
            if !identities.insert(source.input.source) {
                return Err(invalid("invalid spatial metadata source association"));
            }
            let active = SourceRegion::from(source.input.development.layout.active_area);
            active.validate()?;
            source.sampling.validate(active)?;
            if let Some(observation) = &source.observation {
                let camera = crate::coverage::Coverage::rectangle(active).corners();
                for boundary in &observation.boundaries {
                    if let Boundary::Measured { plane: [a, b, c] } = boundary {
                        let distances = camera.map(|p| a * p.0[0] + b * p.0[1] - c);
                        if distances.iter().all(|v| *v > 1e-8)
                            || distances.iter().all(|v| *v < -1e-8)
                        {
                            return Err(invalid(
                                "measured spatial boundary is outside camera coverage",
                            ));
                        }
                    }
                }
            }
            for region in [
                &source.observation,
                &source.picture,
                &source.film,
                &source.holder_opening,
            ]
            .into_iter()
            .flatten()
            {
                region.validate()?;
            }
            if source.observation.as_ref().is_some_and(|r| {
                r.boundaries
                    .iter()
                    .any(|b| matches!(b, Boundary::Inferred { .. }))
            }) {
                return Err(invalid(
                    "inferred geometry cannot supply spatial dimensions",
                ));
            }
        }
        if !roll.common_size.matches_observations(&roll.sources) {
            return Err(invalid(
                "common dimensions do not match spatial observations",
            ));
        }
        Ok(())
    }

    pub fn sources(&self) -> &[SourceRegions] {
        self.roll.as_ref().map_or(&[], |roll| &roll.sources)
    }

    pub fn source(&self, id: SourceId) -> Option<&SourceRegions> {
        self.sources().iter().find(|row| row.input.source == id)
    }

    /// Check the bindings of a validated result without repeating geometry validation.
    /// Even a newly registered photo without known development changes the roll.
    pub fn matches_inputs(&self, project: &Project, inputs: &[Input]) -> bool {
        let sources = self.sources();
        if sources.len() != project.sources.len() || sources.len() != inputs.len() {
            return false;
        }
        let mut current: HashMap<_, _> = inputs.iter().map(|input| (input.source, input)).collect();
        sources
            .iter()
            .all(|row| current.get(&row.input.source).copied() == Some(&row.input))
            && project.source_ids().all(|id| current.remove(&id).is_some())
    }

    /// All sources contribute to the roll search. Reordering alone preserves the result.
    pub fn matching(&self, project: &Project, inputs: &[Input]) -> Self {
        if self.matches_inputs(project, inputs) && self.validate().is_ok() {
            self.clone()
        } else {
            Self::default()
        }
    }
}
