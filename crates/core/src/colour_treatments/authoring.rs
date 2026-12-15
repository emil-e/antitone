//! Shared preparation boundary: provider models become self-contained numeric LUTs.
use super::LutAsset;
use crate::Error;
use crate::photographic::stages::look;
use glam::DVec3;
use std::sync::atomic::AtomicBool;

/// Sample a provider's scene-linear AP1 input / ACEScct-encoded AP1 output function.
/// Provider definitions are not needed to execute the sampled treatment.
pub fn bake(
    name: String,
    size: u32,
    cancel: &AtomicBool,
    evaluate_encoded_ap1: &(impl Fn(DVec3) -> Result<DVec3, Error> + Sync),
) -> Result<LutAsset, Error> {
    let lut = super::sampling::bake(size, cancel, evaluate_encoded_ap1)?;
    Ok(LutAsset::new(name, lut))
}

pub const DEFAULT_GRID: u32 = 65;
pub const REFERENCE: [f64; 9] = [
    100., 0.694, 0.306, 0.2175, 0.7435, 0.1405, 0.053, 0.3127, 0.3290,
];
pub const DOMAIN_MIN: f64 = -0.5;
pub fn domain_max() -> f64 {
    DOMAIN_MIN + (look::encode(0.18) - DOMAIN_MIN) * (64. / 38.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour_treatments::LutId;

    #[test]
    fn an_unregistered_provider_can_prepare_a_sampled_treatment() {
        let response = |rgb: DVec3| {
            let q = rgb.map(look::encode);
            Ok(DVec3::new(
                0.5 * q.y + 0.1,
                0.25 * q.z - 0.02,
                0.75 * q.x + 0.03,
            ))
        };
        let asset = bake(
            "Independent provider".into(),
            5,
            &AtomicBool::new(false),
            &response,
        )
        .unwrap();
        let id: LutId = asset.id();
        for q in [
            DVec3::new(-0.3, 0.5, 0.8),
            DVec3::new(0.7, -0.1, 0.2),
            DVec3::splat(0.3),
        ] {
            let expected = DVec3::new(0.5 * q.y + 0.1, 0.25 * q.z - 0.02, 0.75 * q.x + 0.03);
            assert!(
                (asset.lut().sample_encoded(q).unwrap() - expected)
                    .abs()
                    .max_element()
                    < 1e-7
            );
        }
        let imported = LutAsset::new("Same numbers".into(), asset.lut().clone());
        assert_eq!(imported.id(), id);
        assert_eq!(imported.lut().nodes(), asset.lut().nodes());
    }
}
