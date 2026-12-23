//! Shared native-bank slopes, grey placement and numeric code-domain continuation.
use super::{Variant, failure, require};
use crate::Error;
use glam::DVec3;
use serde::Deserialize;
use std::sync::OnceLock;

pub(super) const DEFINITION: &[u8] = include_bytes!("../../../../../assets/frontier/readout.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Banks<T> {
    standard: T,
    soft: T,
}
impl<T> Banks<T> {
    fn get(&self, variant: Variant) -> &T {
        match variant {
            Variant::Standard => &self.standard,
            Variant::Soft => &self.soft,
        }
    }
}

pub(super) struct Readout {
    pub(super) scene_grey: f64,
    pub(super) slopes: DVec3,
    pub(super) grey_codes: DVec3,
}
impl Readout {
    pub(super) fn get(variant: Variant) -> Result<&'static Self, Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Definition {
            scene_grey: f64,
            #[serde(rename = "gains_RGB")]
            gains: DVec3,
            neutral_rows: Banks<DVec3>,
            native_grey_codes: Banks<DVec3>,
        }
        static VALUE: OnceLock<Result<Banks<Readout>, Error>> = OnceLock::new();
        let banks = VALUE
            .get_or_init(|| {
                let d: Definition = serde_json::from_slice(DEFINITION).map_err(failure)?;
                require(
                    d.scene_grey.is_finite()
                        && d.scene_grey > 0.
                        && d.gains.is_finite()
                        && d.gains.min_element() > 0.,
                    "invalid Frontier readout reference",
                )?;
                let bank = |variant| -> Result<Readout, Error> {
                    let grey_codes = *d.native_grey_codes.get(variant);
                    require(
                        grey_codes.is_finite()
                            && grey_codes.min_element() >= 0.
                            && grey_codes.max_element() <= 1015.,
                        "invalid native Frontier grey coordinate",
                    )?;
                    let slopes = d.gains * *d.neutral_rows.get(variant);
                    require(
                        slopes.is_finite() && slopes.min_element() > 0.,
                        "invalid Frontier neutral slopes",
                    )?;
                    Ok(Readout {
                        scene_grey: d.scene_grey,
                        slopes,
                        grey_codes,
                    })
                };
                Ok(Banks {
                    standard: bank(Variant::Standard)?,
                    soft: bank(Variant::Soft)?,
                })
            })
            .as_ref()
            .map_err(Clone::clone)?;
        Ok(banks.get(variant))
    }

    pub(super) fn raw_codes(&self, delta: DVec3, codes_per_od: f64) -> DVec3 {
        self.grey_codes + self.slopes * codes_per_od * delta
    }
}

pub(super) fn coordinates(raw: DVec3) -> Result<DVec3, Error> {
    require(raw.is_finite(), "nonfinite Frontier readout")?;
    Ok(raw.map(|q| {
        if q < 0. {
            0.
        } else if q > 1015. {
            1023. - 64. / (q - 1007.)
        } else {
            q
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_grey_codes_reproduce_the_printed_bank_grey() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/frontier/positive-controls.json"
        ))
        .unwrap();
        for variant in Variant::all() {
            let readout = Readout::get(variant).unwrap();
            let response = super::super::density::load(variant).unwrap();
            let expected: DVec3 =
                serde_json::from_value(fixture["outputs"][variant.id()]["grey_ap1"].clone())
                    .unwrap();
            assert!(
                (response.sample(readout.grey_codes) - expected)
                    .abs()
                    .max_element()
                    < 1e-12
            );
        }
    }

    #[test]
    fn code_continuation_has_a_fixed_lower_bound_and_matching_upper_slope() {
        for value in [-100., -0.01, 0., 0.18, 450., 1015.] {
            assert_eq!(
                coordinates(DVec3::splat(value)).unwrap(),
                DVec3::splat(value.max(0.))
            );
        }
        for value in [1015.001, 1023., 4095., 1e9] {
            let actual = coordinates(DVec3::splat(value)).unwrap();
            assert_eq!(actual, DVec3::splat(1023. - 64. / (value - 1007.)));
            assert!(actual.max_element() < 1023.);
        }
        let h = 1e-4;
        let left = coordinates(DVec3::splat(1015. - h)).unwrap().x;
        let right = coordinates(DVec3::splat(1015. + h)).unwrap().x;
        assert!(((right - left) / (2. * h) - 1.).abs() < 1e-5);
        assert!(coordinates(DVec3::splat(f64::NAN)).is_err());
        assert!(coordinates(DVec3::splat(f64::INFINITY)).is_err());
    }
}
