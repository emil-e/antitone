pub(crate) mod oklab;

use glam::{DMat2, DMat3, DVec2, DVec3};

use crate::Error;
pub use crate::capture::camera_basis::{AP1_TO_XYZ, BRADFORD};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(rename_all = "snake_case"))]
#[repr(u32)]
pub enum OutputTarget {
    Srgb = 0,
    DisplayP3 = 1,
    Rec2020_500 = 2,
    Rec2020_1000 = 3,
    Rec2020_2000 = 4,
    Rec2020_4000 = 5,
}

impl OutputTarget {
    pub const HDR: [Self; 4] = [
        Self::Rec2020_500,
        Self::Rec2020_1000,
        Self::Rec2020_2000,
        Self::Rec2020_4000,
    ];

    #[cfg(any(
        all(
            feature = "gpu",
            feature = "raw",
            feature = "project",
            feature = "render"
        ),
        all(feature = "gpu", feature = "render")
    ))]
    pub const ALL: [Self; 6] = [
        Self::Srgb,
        Self::DisplayP3,
        Self::Rec2020_500,
        Self::Rec2020_1000,
        Self::Rec2020_2000,
        Self::Rec2020_4000,
    ];

    pub const fn peak_nits(self) -> u32 {
        match self {
            Self::Srgb | Self::DisplayP3 => 100,
            Self::Rec2020_500 => 500,
            Self::Rec2020_1000 => 1000,
            Self::Rec2020_2000 => 2000,
            Self::Rec2020_4000 => 4000,
        }
    }

    pub const fn is_hdr(self) -> bool {
        self.peak_nits() > 100
    }

    pub const fn sdr_fallback(self) -> Self {
        if self.is_hdr() { Self::DisplayP3 } else { self }
    }
}

pub const AP0_TO_XYZ: DMat3 = DMat3::from_cols(
    DVec3::new(0.9525523959381857, 0.3439664497650751, 0.0),
    DVec3::new(0.0, 0.7281660966134857, 0.0),
    DVec3::new(0.0000936786316605, -0.0721325463785608, 1.0088251843515859),
);
pub fn ap0_to_ap1() -> DMat3 {
    AP1_TO_XYZ.inverse() * AP0_TO_XYZ
}

pub fn ap1_to_ap0() -> DMat3 {
    AP0_TO_XYZ.inverse() * AP1_TO_XYZ
}

pub fn opponent(x: f64, y: f64) -> DVec3 {
    let warm = x / 2.0_f64.sqrt();
    let tint = y / 6.0_f64.sqrt();
    DVec3::new(warm + tint, -2.0 * tint, -warm + tint)
}

pub fn opponent_coordinates(value: DVec3) -> DVec2 {
    DVec2::new(
        (value.x - value.z) / 2.0_f64.sqrt(),
        (value.x - 2.0 * value.y + value.z) / 6.0_f64.sqrt(),
    )
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[cfg_attr(feature = "project", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "project", serde(deny_unknown_fields))]
pub struct Balance {
    #[cfg_attr(feature = "project", serde(with = "crate::project::zero_number"))]
    pub warmth: f64,
    #[cfg_attr(feature = "project", serde(with = "crate::project::zero_number"))]
    pub tint: f64,
}

impl std::hash::Hash for Balance {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        for value in [self.warmth, self.tint] {
            crate::float_hash::f64(value, state);
        }
    }
}

pub const FILM_WB_LIMIT: f64 = 1.5;

impl Balance {
    fn within(self, limit: f64) -> bool {
        let coordinates = DVec2::new(self.warmth, self.tint);
        coordinates.is_finite() && coordinates.abs().max_element() <= limit
    }

    pub fn validate(self) -> Result<Self, Error> {
        self.within(1.)
            .then_some(self)
            .ok_or(Error::InvalidParameter(
                "balance coordinates must be within -1..1",
            ))
    }

    pub fn validate_film_wb(self) -> Result<Self, Error> {
        self.within(FILM_WB_LIMIT)
            .then_some(self)
            .ok_or(Error::InvalidParameter(
                "Film WB coordinates must be within -1.5..1.5",
            ))
    }

    /// Coordinates used by the Film baseline, without rewriting the saved adjustment.
    pub fn effective_film(self) -> Self {
        use crate::processing::finite_or_zero;

        Self {
            warmth: finite_or_zero(self.warmth).clamp(-FILM_WB_LIMIT, FILM_WB_LIMIT),
            tint: finite_or_zero(self.tint).clamp(-FILM_WB_LIMIT, FILM_WB_LIMIT),
        }
    }

    pub fn offsets(self) -> Result<DVec3, Error> {
        self.validate()?;
        Ok(opponent(self.warmth, self.tint))
    }
}

pub fn ap1_to_cones() -> DMat3 {
    BRADFORD * AP1_TO_XYZ
}

/// Orient RGB opponent coordinates right/up, with blue at 3 o'clock and yellow at 9.
pub fn resolve_orientation() -> DMat2 {
    let c = 3.0_f64.sqrt() / 2.;
    DMat2::from_cols(DVec2::new(-c, 0.5), DVec2::new(0.5, c))
}

/// Map warmth and tint to the oriented differential response of neutral AP1 white
/// to log Bradford-cone gains. This retains the response scale, not a wheel radius.
pub fn white_balance_axes() -> DMat2 {
    let cones = ap1_to_cones();
    let response = cones.inverse() * DMat3::from_diagonal(cones * DVec3::ONE);
    resolve_orientation()
        * DMat2::from_cols(
            opponent_coordinates(response * opponent(1., 0.)),
            opponent_coordinates(response * opponent(0., 1.)),
        )
}

pub fn wb_matrix(balance: Balance) -> Result<DMat3, Error> {
    Ok(validated_wb_matrix(balance.validate()?))
}

pub fn film_wb_matrix(balance: Balance) -> DMat3 {
    validated_wb_matrix(balance.effective_film())
}

fn validated_wb_matrix(balance: Balance) -> DMat3 {
    if balance == Balance::default() {
        return DMat3::IDENTITY;
    }
    let gains = opponent(balance.warmth, balance.tint).exp();
    let cones = ap1_to_cones();
    cones.inverse() * DMat3::from_diagonal(gains) * cones
}

pub fn neutral_wb(mean: DVec3) -> Result<Balance, Error> {
    neutral_balance(mean)?
        .validate()
        .map_err(|_| Error::UnusableSample("WB correction is outside the control range"))
}

pub fn neutral_film_wb(mean: DVec3) -> Result<Balance, Error> {
    neutral_balance(mean)?
        .validate_film_wb()
        .map_err(|_| Error::UnusableSample("WB correction is outside the Film WB range"))
}

fn neutral_balance(mean: DVec3) -> Result<Balance, Error> {
    if !mean.is_finite() {
        return Err(Error::UnusableSample("WB patch must have finite mean RGB"));
    }
    let cones = ap1_to_cones();
    let sample = cones * mean;
    let white = cones * DVec3::ONE;
    if !sample.is_finite() || sample.min_element() <= 0.0 {
        return Err(Error::UnusableSample(
            "WB patch has invalid Bradford cone responses",
        ));
    }
    let coordinates = opponent_coordinates((white / sample).ln());
    Ok(Balance {
        warmth: coordinates.x,
        tint: coordinates.y,
    })
}
