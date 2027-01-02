//! Ordered photographic adjustment layers in source-anchored AP1.
use crate::{
    Error,
    color::{Balance, wb_matrix},
    geometry::SourcePoint,
    grade::{ContrastSettings, DynamicRange, GradeSettings, GradingSnapshot, SaturationSettings},
    photographic::stages::grading::Grade,
    processing::{FilmBaseline, InputPipeline, InvertedPixel, exposure_multiplier},
};
use glam::{DVec2, DVec3};

/// Analytic coverage in original developed-source pixel-edge coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(
    feature = "project",
    serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)
)]
pub enum AdjustmentLayerCoverage {
    // Struct form makes serde reject stray geometry on whole-image coverage.
    Global {},
    Linear {
        start: SourcePoint,
        end: SourcePoint,
    },
    Radial {
        center: SourcePoint,
        radii: [f64; 2],
        /// Clockwise radians in the source plane (x right, y down).
        angle: f64,
        /// Fraction of normalized radius occupied by the transition, in 0..1.
        feather: f64,
    },
}

impl std::hash::Hash for AdjustmentLayerCoverage {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::mem::discriminant(self).hash(state);
        match *self {
            Self::Global {} => {}
            Self::Linear { start, end } => {
                start.hash(state);
                end.hash(state);
            }
            Self::Radial {
                center,
                radii,
                angle,
                feather,
            } => {
                center.hash(state);
                for value in radii.into_iter().chain([angle, feather]) {
                    crate::float_hash::f64(value, state);
                }
            }
        }
    }
}

impl AdjustmentLayerCoverage {
    pub fn validate(self) -> Result<Self, Error> {
        match self {
            Self::Global {} => {}
            Self::Linear { start, end } => {
                let start = source_point(start)?;
                let end = source_point(end)?;
                let delta = end - start;
                let length = delta.x.hypot(delta.y);
                if !length.is_finite() || length <= 0. {
                    return Err(Error::InvalidParameter(
                        "linear gradient endpoints must have finite, nonzero separation",
                    ));
                }
            }
            Self::Radial {
                center,
                radii,
                angle,
                feather,
            } => {
                source_point(center)?;
                if radii.iter().any(|r| !r.is_finite() || *r <= 0.) || !angle.is_finite() {
                    return Err(Error::InvalidParameter(
                        "radial gradient requires positive finite radii and a finite angle",
                    ));
                }
                unit_interval(feather, "radial feather must be within 0..1")?;
            }
        }
        Ok(self)
    }

    /// Coverage before adjustment inversion/strength; no image bounds are imposed.
    pub fn coverage(self, point: SourcePoint) -> Result<f64, Error> {
        self.validate()?.coverage_at(source_point(point)?)
    }

    fn coverage_at(self, point: DVec2) -> Result<f64, Error> {
        let coverage = match self {
            Self::Global {} => 1.,
            Self::Linear { start, end } => {
                let start = DVec2::from_array(start.0);
                let delta = DVec2::from_array(end.0) - start;
                let length = delta.x.hypot(delta.y);
                let t = ((point - start) / length).dot(delta / length);
                if !t.is_finite() {
                    return Err(Error::NumericalOverflow);
                }
                smoothstep(t)
            }
            Self::Radial {
                center,
                radii,
                angle,
                feather,
            } => {
                let delta = point - DVec2::from_array(center.0);
                let (sin, cos) = angle.sin_cos();
                let x = delta.dot(DVec2::new(cos, sin)) / radii[0];
                let y = delta.dot(DVec2::new(-sin, cos)) / radii[1];
                let radius = x.hypot(y);
                if !radius.is_finite() {
                    return Err(Error::NumericalOverflow);
                }
                if radius >= 1. {
                    0.
                } else if radius <= 1. - feather {
                    1.
                } else {
                    smoothstep((1. - radius) / feather)
                }
            }
        };
        Ok(coverage)
    }
}

fn source_point(point: SourcePoint) -> Result<DVec2, Error> {
    let point = DVec2::from_array(point.0);
    if !point.is_finite() {
        return Err(Error::InvalidParameter("nonfinite local-mask coordinate"));
    }
    Ok(point)
}

fn unit_interval(value: f64, reason: &'static str) -> Result<(), Error> {
    if !value.is_finite() || !(0. ..=1.).contains(&value) {
        return Err(Error::InvalidParameter(reason));
    }
    Ok(())
}

fn smoothstep(t: f64) -> f64 {
    let t = t.clamp(0., 1.);
    // Evaluate from the nearer endpoint to keep rounded coverage within 0..1.
    let u = t.min(1. - t);
    let value = u * u * (3. - 2. * u);
    if t <= 0.5 { value } else { 1. - value }
}

/// Attenuates layer amounts towards identity, retaining pivot and blend settings.
pub fn weighted_settings(grade: GradeSettings, weight: f64) -> Result<GradeSettings, Error> {
    grade.validate()?;
    unit_interval(weight, "adjustment layer weight must be within 0..1")?;
    Ok(weighted(grade, weight))
}

fn weighted(grade: GradeSettings, weight: f64) -> GradeSettings {
    if weight == 1. {
        return grade;
    }
    GradeSettings {
        exposure: weight * grade.exposure,
        wb: Balance {
            warmth: weight * grade.wb.warmth,
            tint: weight * grade.wb.tint,
        },
        dynamic_range: DynamicRange {
            shadows: weight * grade.dynamic_range.shadows,
            highlights: weight * grade.dynamic_range.highlights,
        },
        contrast: ContrastSettings {
            amount: 1. + weight * (grade.contrast.amount - 1.),
            toe: weight * grade.contrast.toe,
            shoulder: weight * grade.contrast.shoulder,
            ..grade.contrast
        },
        saturation: SaturationSettings {
            amount: 1. + weight * (grade.saturation.amount - 1.),
            vibrance: weight * grade.saturation.vibrance,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct AdjustmentLayer {
    pub mask: AdjustmentLayerCoverage,
    pub grade: GradeSettings,
    pub enabled: bool,
    pub invert: bool,
    pub strength: f64,
}

impl std::hash::Hash for AdjustmentLayer {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.mask.hash(state);
        self.grade.hash(state);
        self.enabled.hash(state);
        self.invert.hash(state);
        crate::float_hash::f64(self.strength, state);
    }
}

impl AdjustmentLayer {
    pub fn global(grade: GradeSettings) -> Self {
        Self {
            mask: AdjustmentLayerCoverage::Global {},
            grade,
            enabled: true,
            invert: false,
            strength: 1.,
        }
    }

    pub(crate) fn is_active(self) -> bool {
        self.enabled
            && self.strength != 0.
            && !(self.invert && matches!(self.mask, AdjustmentLayerCoverage::Global {}))
            && !self.grade.is_identity()
    }

    pub fn weight(self, point: SourcePoint) -> Result<f64, Error> {
        self.validate()?.weight_at(source_point(point)?)
    }

    fn weight_at(self, point: DVec2) -> Result<f64, Error> {
        if !self.enabled {
            return Ok(0.);
        }
        let coverage = self.mask.coverage_at(point)?;
        Ok((if self.invert { 1. - coverage } else { coverage }) * self.strength)
    }

    pub fn validate(self) -> Result<Self, Error> {
        self.mask.validate()?;
        self.grade.validate()?;
        unit_interval(
            self.strength,
            "adjustment layer strength must be within 0..1",
        )?;
        Ok(self)
    }
}

/// Photographic processing of working positives at original source pixel centres.
#[derive(Debug, Clone)]
pub struct GradingPipeline {
    baseline: crate::processing::BaselineTransform,
    grade: GradingSnapshot,
}

impl GradingPipeline {
    pub fn new(baseline: FilmBaseline, grade: GradingSnapshot) -> Result<Self, Error> {
        Ok(Self {
            baseline: crate::processing::BaselineTransform::new(baseline),
            grade,
        })
    }

    pub fn apply(&self, rgb: DVec3, source_pixel: [u32; 2]) -> Result<DVec3, Error> {
        self.grade.apply_rgb(
            self.baseline.apply(rgb)?,
            SourcePoint(source_pixel.map(|v| f64::from(v) + 0.5)),
        )
    }
}

/// Scalar composition of input interpretation and photographic grading before reconstruction.
#[derive(Debug, Clone)]
pub struct AdjustmentLayerPipeline {
    input: InputPipeline,
    grading: GradingPipeline,
}

impl AdjustmentLayerPipeline {
    pub fn new(
        input: impl Into<crate::processing::InputInterpretation>,
        baseline: FilmBaseline,
        grade: GradingSnapshot,
        basis: impl Into<crate::processing::InputBasis>,
    ) -> Result<Self, Error> {
        Ok(Self {
            input: InputPipeline::new(input, basis)?,
            grading: GradingPipeline::new(baseline, grade)?,
        })
    }

    pub fn grade_neutral(
        &self,
        mut pixel: InvertedPixel,
        source_pixel: [u32; 2],
    ) -> Result<InvertedPixel, Error> {
        pixel.rgb = self.grading.apply(pixel.rgb, source_pixel)?;
        Ok(pixel)
    }

    pub fn apply(&self, scan: DVec3, source_pixel: [u32; 2]) -> Result<InvertedPixel, Error> {
        self.grade_neutral(self.input.apply(scan)?, source_pixel)
    }
}

impl GradingSnapshot {
    /// Takes Baseline-graded AP1 at an original source pixel centre.
    pub fn apply(
        &self,
        mut pixel: InvertedPixel,
        point: SourcePoint,
    ) -> Result<InvertedPixel, Error> {
        pixel.rgb = self.apply_rgb(pixel.rgb, point)?;
        Ok(pixel)
    }

    pub fn apply_rgb(&self, mut rgb: DVec3, point: SourcePoint) -> Result<DVec3, Error> {
        if !rgb.is_finite() {
            return Err(Error::NumericalOverflow);
        }
        let point = source_point(point)?;
        for adjustment in self.active_adjustments() {
            let weight = adjustment.weight_at(point)?;
            if weight == 0. {
                continue;
            }
            let grade = weighted(adjustment.grade, weight);
            let matrix = wb_matrix(grade.wb)? * exposure_multiplier(grade.exposure)?;
            rgb = Grade::new(grade)?.apply(matrix * rgb)?;
        }
        Ok(rgb)
    }
}
