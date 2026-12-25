//! Paper-independent colour-negative exposure and development.
use super::{EPSILON, Negative, data, density_at, interpolate_exposure_to_density, matrix};
use crate::{
    Error,
    colour_treatments::{failure, lookup::cubic_2d, require},
};
use glam::DVec3;
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, Ordering},
};

pub(in crate::colour_treatments) struct Formation {
    pub(super) profile: &'static data::Film,
    tc: Vec<DVec3>,
    slope: DVec3,
}

impl Formation {
    pub(in crate::colour_treatments) fn new(
        negative: Negative,
        cancel: &AtomicBool,
    ) -> Result<Self, Error> {
        let catalog = data::catalog();
        let profile = &catalog.negative[negative.0];
        if cancel.load(Ordering::Relaxed) {
            return Err(failure("look preparation cancelled"));
        }
        let tc = data::table(&profile.exposure_file, catalog.spectra_size.pow(2))?;
        let mid = |x| density_at(x, &profile.log_exposure, &profile.density_curves);
        let slope = mid(0.5) - mid(-0.5);
        require(
            slope.min_element() > 0. && tc.iter().all(|v| v.min_element() > 0.),
            "invalid negative response",
        )?;
        Ok(Self { profile, tc, slope })
    }

    pub(super) fn expose(&self, rgb: DVec3) -> DVec3 {
        let xyz = matrix(self.profile.matrix) * rgb;
        let brightness = xyz.element_sum();
        let denominator = brightness.max(EPSILON);
        let x = xyz.x / denominator;
        let y = xyz.y / denominator;
        let coordinates = [
            ((1. - x) * (1. - x)).clamp(0., 1.),
            (y / (1. - x).max(EPSILON)).clamp(0., 1.),
        ];
        let raw = cubic_2d(&self.tc, data::catalog().spectra_size, coordinates) * brightness;
        raw.map(|value| (value.max(0.) + EPSILON).log10())
    }

    pub(in crate::colour_treatments) fn density(&self, rgb: DVec3) -> DVec3 {
        self.develop(self.expose(rgb))
    }

    /// S4 estimates changes relative to the inhibition already in the neutral
    /// curves. All donors see the original exposures, never a corrected neighbour.
    pub(super) fn develop(&self, h: DVec3) -> DVec3 {
        let film = self.profile;
        // Row j contains all three dye curves at record j's log exposure.
        let rows = h
            .to_array()
            .map(|x| density_at(x, &film.log_exposure, &film.density_curves));
        let shift = |receiver: usize, source: usize| {
            let actual = rows[source][source];
            let matched = rows[receiver][source];
            if matched == 0. {
                return 0.;
            }
            // Green acting on blue saturates only for surplus development.
            let load = if receiver == 2 {
                0.5 * (actual - matched).max(0.)
            } else {
                4. * actual
            };
            (matched - actual) * (matched / (matched + load)) / self.slope[source]
        };
        let correction = DVec3::new(
            0.30 * shift(0, 1) + 0.10 * shift(0, 2),
            0.30 * shift(1, 0) + 0.30 * shift(1, 2),
            0.25 * shift(2, 1),
        );
        interpolate_exposure_to_density(h + correction, &film.log_exposure, &film.density_curves)
    }

    /// Coefficients are already in the profile's dye basis, not raw Status-A density.
    pub(in crate::colour_treatments) fn spectrum(
        &self,
    ) -> impl Iterator<Item = (usize, DVec3, f64)> + '_ {
        self.profile
            .support
            .iter()
            .enumerate()
            .filter(|(_, supported)| **supported)
            .map(|(index, _)| (index, self.profile.dyes[index], self.profile.base[index]))
    }
}

pub(in crate::colour_treatments) fn fingerprint(negative: Negative) -> &'static str {
    static VALUES: OnceLock<Vec<String>> = OnceLock::new();
    &VALUES.get_or_init(|| {
        data::catalog()
            .negative
            .iter()
            .map(|profile| {
                let mut hash = blake3::Hasher::new();
                for source in [
                    include_bytes!("../colour_film.rs").as_slice(),
                    include_bytes!("negative.rs").as_slice(),
                    include_bytes!("data.rs").as_slice(),
                    include_bytes!("grid.rs").as_slice(),
                    include_bytes!("../lookup.rs").as_slice(),
                ] {
                    hash.update(source);
                }
                hash.update(
                    &serde_json::to_vec(profile).expect("finite embedded negative profile"),
                );
                hash.update(
                    data::component(&profile.exposure_file).expect("embedded exposure table"),
                );
                hash.finalize().to_hex().to_string()
            })
            .collect()
    })[negative.0]
}
