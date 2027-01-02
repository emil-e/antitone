//! Signed photographic tone and colour in AP1.

use super::contrast;
use crate::color::film_wb_matrix;
use crate::processing::FilmBaseline;
use crate::{
    Error,
    color::oklab,
    grade::{ContrastSettings, DynamicRange, GradeSettings},
};
use glam::{DMat3, DVec3};
use std::ops::RangeInclusive;

pub const CONTRAST_RANGE: RangeInclusive<f64> = 0.4..=2.;

fn finite(rgb: DVec3) -> Result<DVec3, Error> {
    if rgb.is_finite() {
        Ok(rgb)
    } else {
        Err(Error::NumericalOverflow)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Grade {
    settings: GradeSettings,
    pub(crate) qp: f64,
}

impl Grade {
    pub fn new(settings: GradeSettings) -> Result<Self, Error> {
        let range = settings.dynamic_range;
        if !DynamicRange::STRENGTH_RANGE.contains(&range.shadows)
            || !DynamicRange::STRENGTH_RANGE.contains(&range.highlights)
        {
            return Err(Error::InvalidParameter(
                "Dynamic Range strengths must be within -1..1",
            ));
        }
        if !ContrastSettings::BEND_RANGE.contains(&settings.contrast.toe)
            || !ContrastSettings::BEND_RANGE.contains(&settings.contrast.shoulder)
        {
            return Err(Error::InvalidParameter(
                "Toe and Shoulder must be within -1..1",
            ));
        }
        for (value, low, high, name) in [
            (
                settings.contrast.amount,
                *CONTRAST_RANGE.start(),
                *CONTRAST_RANGE.end(),
                "contrast must be within 0.4..2",
            ),
            (
                settings.contrast.pivot,
                0.01,
                1.,
                "pivot must be within 0.01..1",
            ),
            (
                settings.contrast.preserve_colour,
                0.,
                1.,
                "contrast colour preservation must be within 0..1",
            ),
            (
                settings.saturation.amount,
                0.,
                2.,
                "saturation must be within 0..2",
            ),
            (
                settings.saturation.vibrance,
                -1.,
                1.,
                "vibrance must be within -1..1",
            ),
        ] {
            if !value.is_finite() || !(low..=high).contains(&value) {
                return Err(Error::InvalidParameter(name));
            }
        }
        Ok(Self {
            settings,
            qp: contrast::encode(settings.contrast.pivot),
        })
    }

    pub fn apply(&self, rgb: DVec3) -> Result<DVec3, Error> {
        finite(rgb)?;
        if !self.settings.dynamic_range.is_neutral() {
            return Err(Error::InvalidParameter(
                "Dynamic Range requires an image neighbourhood",
            ));
        }
        let GradeSettings {
            contrast,
            saturation,
            ..
        } = self.settings;
        let (toned, preserve) = if contrast.is_identity() {
            (rgb, 0.)
        } else {
            let toned = rgb.map(|v| contrast::tone(v, contrast, self.qp));
            (finite(toned)?, contrast.preserve_colour)
        };
        if preserve == 0. && saturation.amount == 1. && saturation.vibrance == 0.
            || rgb.x == rgb.y && rgb.y == rgb.z
        {
            return Ok(toned);
        }
        // Preserve and colourfulness share roots: an intermediate RGB round trip
        // loses precision near zero cone responses in signed working colours.
        finite(oklab::grade(
            rgb,
            toned,
            preserve,
            saturation.amount,
            saturation.vibrance,
        ))
    }
}

/// Shared photographic balance/exposure on an already interpreted working positive.
#[derive(Debug, Clone)]
pub struct BaselineTransform {
    transform: DMat3,
}

impl BaselineTransform {
    pub fn new(baseline: FilmBaseline) -> Self {
        Self {
            transform: film_wb_matrix(baseline.wb) * baseline.gain(),
        }
    }

    pub fn apply(&self, rgb: DVec3) -> Result<DVec3, Error> {
        let output = self.transform * rgb;
        if !output.is_finite() {
            return Err(Error::NumericalOverflow);
        }
        Ok(output)
    }
}
