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
    use crate::colour_treatments::{Lut3D, smooth};

    // Affine in grid coordinates: exact on every tetrahedron and representable
    // at each 5³ vertex. Permuting channels also checks upload and node order.
    fn response(p: DVec3) -> DVec3 {
        DVec3::new(
            0.5 * p.y + 0.125,
            0.25 * p.z - 0.03125,
            0.75 * p.x + 0.03125,
        )
    }

    fn probe() -> LutAsset {
        bake(
            "Independent provider".into(),
            5,
            &AtomicBool::new(false),
            &|scene| Ok(response(smooth::position(scene.map(look::encode)))),
        )
        .unwrap()
    }

    // Independent 60-digit decimal evaluation of the smooth RGB equations,
    // from ACEScct input (before clipping) to normalised grid position.
    fn cases() -> impl Iterator<Item = (DVec3, DVec3)> {
        [
            (
                [-0.3, 0.5, 0.8],
                [0.031947425740179884, 0.6346500541475506, 0.891675103378193],
            ),
            (
                [0.7, -0.1, 0.2],
                [0.8499019624953016, 0.07772084871203334, 0.2379851985911928],
            ),
            ([0.3; 3], [0.35090229869233885; 3]),
            (
                [0.413, 0.414, 0.415],
                [0.4967686181447707, 0.5005900537805744, 0.5044114358724586],
            ),
            ([-1., 0.4, 2.], [0., 0.47872689170836125, 1.]),
            ([look::encode(0.18); 3], [0.5; 3]),
            ([-0.5; 3], [0.; 3]),
            ([domain_max(); 3], [1.; 3]),
        ]
        .into_iter()
        .map(|(q, p)| (DVec3::from_array(q), response(DVec3::from_array(p))))
    }

    #[test]
    fn an_unregistered_provider_can_prepare_a_sampled_treatment() {
        let asset = probe();
        for (index, node) in asset.lut().nodes().iter().enumerate() {
            let p = [index % 5, index / 5 % 5, index / 25].map(|i| i as f64 / 4.);
            assert_eq!(*node, response(DVec3::from_array(p)).as_vec3().to_array());
        }
        for (q, expected) in cases() {
            let actual = asset.lut().sample_encoded(q).unwrap();
            assert!((actual - expected).abs().max_element() < 1e-14);
        }
        let renamed = LutAsset::new("Renamed".into(), asset.lut().clone());
        assert_eq!(renamed.id(), asset.id());

        let (min, max) = asset.lut().domain();
        let uniform = Lut3D::new(5, min, max, asset.lut().nodes().to_vec()).unwrap();
        assert_ne!(uniform.id(), asset.id());
        let grey = DVec3::splat(look::encode(0.18));
        assert_ne!(
            uniform.sample_encoded(grey).unwrap(),
            asset.lut().sample_encoded(grey).unwrap()
        );
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn generated_gpu_cube_reproduces_the_analytic_coordinate_ramps() {
        pollster::block_on(async {
            let adapter = crate::gpu::instance()
                .request_adapter(&Default::default())
                .await
                .unwrap();
            let (device, queue) =
                crate::gpu::submission::request_device(&adapter, &Default::default())
                    .await
                    .unwrap();
            let context = crate::evaluation::Context::new(&device, Default::default());
            let pixels = cases()
                .map(|(q, _)| q.map(look::decode).as_vec3().extend(8.).to_array())
                .collect::<Vec<_>>();
            let output = look::sample_lut(&context, &queue, probe().lut(), &pixels);
            assert_eq!(output.len(), pixels.len());
            for (rgba, (q, expected)) in output.iter().zip(cases()) {
                let rgb = DVec3::from_slice(&rgba.map(f64::from));
                let encoded = rgb.map(look::encode);
                // f32 transfer functions, coordinates and interpolation, in ACEScct units.
                assert!(
                    (encoded - expected).abs().max_element() < 8. * f64::from(f32::EPSILON),
                    "{q:?}: {encoded:?} vs {expected:?}"
                );
                assert_eq!(rgba[3], 8.);
            }
        });
    }
}
