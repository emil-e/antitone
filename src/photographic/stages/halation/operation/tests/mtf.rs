use super::HalationParameters;
use crate::evaluation::*;
use crate::gaussian::operation as gaussian;
use std::sync::Arc;

struct Plane;
impl Source for Plane {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some([0, 0, 64, 64].into()),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("shared regional plane"))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right())
                    .map(move |x| [x as f32 / 8. - 3., y as f32 / 4. + 2., -2., 8.])
            })
            .collect())
    }
}

#[test]
fn upstream_mtf_and_halation_preserve_signed_light_through_a_shared_graph() {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let input = source(Arc::new(Plane));
    let mtf = gaussian::blur(input, 1.).unwrap();
    let root = HalationParameters {
        sigma: 1.5,
        strength: 0.5,
    }
    .compose(mtf)
    .unwrap();
    let region = CellRegion::new([24, 20], [8, 8]);
    let evaluation = context
        .request(
            root,
            Region {
                bounds: region,
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
            Tiling { tile: [8, 8] },
        )
        .unwrap()
        .without_retention();
    let mut pixels = Vec::new();
    context
        .read(
            &queue,
            &evaluation,
            || false,
            |bounds, block| {
                assert_eq!(bounds, region);
                assert!(pixels.is_empty());
                pixels.extend_from_slice(block);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(pixels.len(), (region.width * region.height) as usize);
    let weight = |offset: i32| (-0.5 * (f64::from(offset) / 1.5).powi(2)).exp();
    let normalization = (-6..=6).map(weight).sum::<f64>();
    for (index, pixel) in pixels.iter().enumerate() {
        let x = region.x + (index % 8) as i32;
        let y = region.y + (index / 8) as i32;
        let red = f64::from(x) / 8. - 3.;
        let positive = (-6..=6)
            .map(|offset| (f64::from(x + offset) / 8. - 3.).max(0.) * weight(offset))
            .sum::<f64>()
            / normalization;
        let expected = [
            red + (positive - red.max(0.)) / 3.,
            f64::from(y) / 4. + 2.,
            -2.,
            8.,
        ];
        for (actual, expected) in pixel.iter().zip(expected) {
            assert!(
                (f64::from(*actual) - expected).abs() < 2e-5,
                "signed input plus positive-light redistribution: {pixel:?} {expected}"
            );
        }
    }
}
