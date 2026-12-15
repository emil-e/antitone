//! Signed photographic tone and colour in AP1.

use super::{MAX_TONAL_EV, contrast, tonal_ranges};
use crate::color::film_wb_matrix;
use crate::processing::FilmBaseline;
use crate::{Error, color::oklab, grade::GradeSettings};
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
        for (value, low, high, name) in [
            (
                settings.tone.contrast,
                *CONTRAST_RANGE.start(),
                *CONTRAST_RANGE.end(),
                "contrast must be within 0.4..2",
            ),
            (
                settings.tone.pivot,
                0.01,
                1.,
                "pivot must be within 0.01..1",
            ),
            (
                settings.tone.preserve_colour,
                0.,
                1.,
                "tone colour preservation must be within 0..1",
            ),
            (
                settings.tone.shadows,
                -MAX_TONAL_EV,
                MAX_TONAL_EV,
                "shadows must be within -3..3 EV",
            ),
            (
                settings.tone.highlights,
                -MAX_TONAL_EV,
                MAX_TONAL_EV,
                "highlights must be within -3..3 EV",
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
            qp: contrast::encode(settings.tone.pivot),
        })
    }

    pub fn apply(&self, rgb: DVec3) -> Result<DVec3, Error> {
        finite(rgb)?;
        let GradeSettings {
            tone, saturation, ..
        } = self.settings;
        let ev = if tone.shadows == 0. && tone.highlights == 0. {
            0.
        } else {
            tonal_ranges::offset(rgb, tone.shadows, tone.highlights)
        };
        let mut toned = if ev == 0. {
            rgb
        } else {
            finite(rgb * ev.exp2())?
        };
        if tone.contrast != 1. {
            toned = finite(toned.map(|v| contrast::tone(v, tone.contrast, tone.pivot, self.qp)))?;
        }
        let preserve = if ev != 0. || tone.contrast != 1. {
            tone.preserve_colour
        } else {
            0.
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
