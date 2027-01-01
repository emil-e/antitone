//! Identity-registered RGB source construction on original developed camera cells.

use crate::{Error, evaluation::*};
use std::sync::Arc;

pub(crate) fn combine(inputs: [Value; 3]) -> Result<Value, Error> {
    let domain = inputs[0].domain();
    domain.finite()?.validate()?;
    if domain.grid != Grid::axis_aligned([0.; 2], [1.; 2])
        || inputs.iter().any(|input| input.domain() != domain)
    {
        return Err(Error::InvalidParameter(
            "RGB source inputs require identical original camera grids",
        ));
    }
    Ok(Value::from_operation(domain, inputs, Rgb))
}

struct Rgb;

impl Operation for Rgb {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("RGB source camera-channel sums"))
    }

    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, crate::evaluation::Error> {
        Ok((0..3).map(|input| Read::new(input, output)).collect())
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, crate::evaluation::Error> {
        let inputs = value::Calculation::references(inputs);
        let inputs = inputs
            .iter()
            .map(|input| input.request(output))
            .collect::<Result<Vec<_>, _>>()?;
        value::Calculation::new(
            domain,
            output,
            inputs,
            value::Operation::new(
                "RGB source camera-channel sums",
                (),
                include_str!("rgb.wgsl"),
                "rgb_source",
                value::Access::Pointwise,
            ),
        )
        .map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Samples {
        domain: Domain,
        pixels: [[f32; 4]; 2],
    }

    impl Source for Samples {
        fn domain(&self) -> Domain {
            self.domain
        }

        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
            let bounds = self.domain.finite()?;
            Ok((region.y..region.bottom())
                .flat_map(|_| {
                    (region.x..region.right()).map(|x| self.pixels[(x - bounds.x) as usize])
                })
                .collect())
        }
    }

    fn samples(domain: Domain, pixels: [[f32; 4]; 2]) -> Value {
        source(Arc::new(Samples { domain, pixels }))
    }

    fn domain() -> Domain {
        Domain {
            bounds: Some(CellRegion::new([11, 17], [2, 2])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn inputs() -> [Value; 3] {
        [
            [[-0.5, 0.125, 0.125, 90.], [1., 2., 4., 80.]],
            [[0.5, 1., 2., 70.], [-1., -2., -4., 60.]],
            [[0.25, 0.5, 1., 50.], [0.125, -0.5, 0.25, 40.]],
        ]
        .map(|pixels| samples(domain(), pixels))
    }

    #[test]
    fn rgb_requires_the_same_finite_original_cells() {
        let original = inputs();
        let mut shifted = domain();
        shifted.bounds = Some(CellRegion::new([12, 17], [2, 2]));
        let mut reduced = domain();
        reduced.grid.pitch = [2.; 2];
        let mut unbounded = domain();
        unbounded.bounds = None;
        for domain in [shifted, reduced, unbounded] {
            let other = samples(domain, [[0.; 4]; 2]);
            assert!(combine([original[0].clone(), other, original[2].clone()]).is_err());
        }
        for domain in [reduced, unbounded] {
            let other = samples(domain, [[0.; 4]; 2]);
            assert!(combine([other.clone(), other.clone(), other]).is_err());
        }
        assert!(combine(original).is_ok());
    }

    #[test]
    fn rgb_identity_keeps_order_and_shares_unchanged_inputs() {
        let inputs = inputs();
        let first = combine(inputs.clone()).unwrap();
        let second = combine(inputs.clone()).unwrap();
        let reordered = combine([inputs[1].clone(), inputs[0].clone(), inputs[2].clone()]).unwrap();
        assert!(first.same_definition(&second));
        assert!(!first.same_definition(&reordered));
        for (combined, original) in first.inputs().iter().zip(&inputs) {
            assert!(combined.same_capture(original));
        }
    }

    #[cfg(all(feature = "render", feature = "raw", feature = "project"))]
    #[test]
    fn rgb_correction_admission_includes_the_three_channel_nominal_gain() {
        let (device, _, _) = crate::photographic::test_support::render_context();
        let field = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                [11, 17, 2, 2],
                [2, 2],
                vec![glam::DVec3::splat(5e34); 4],
            )
            .unwrap(),
        );
        let gpu_field = Arc::new(
            crate::photographic::stages::flat_field::GpuFlatField::new(&device, field.clone())
                .unwrap(),
        );
        let binding = crate::capture::CaptureInfo::synthetic(
            [11, 17, 2, 2],
            glam::DMat3::IDENTITY.to_cols_array_2d(),
        );
        use crate::source_recipe::{Inputs, SourceRecipe};
        let capture = Inputs::Capture(binding.clone().into());
        let rgb = Inputs::Rgb(Box::new(std::array::from_fn(|_| capture.clone())));
        let mut recipe = SourceRecipe::from_bindings(rgb.clone()).unwrap();
        recipe.set_correction(Some(field.clone()));
        let single = SourceRecipe::capture(binding.into(), Some(field));
        let nested =
            SourceRecipe::from_bindings(Inputs::Rgb(Box::new([rgb, capture.clone(), capture])))
                .unwrap();
        let nominal = crate::capture::MAX_SOURCE_GAIN;
        assert_eq!(single.source_gain(), nominal);
        assert_eq!(recipe.source_gain(), 3. * nominal);
        assert_eq!(nested.source_gain(), 9. * nominal);

        let light = combine(inputs()).unwrap();
        assert!(
            single
                .developed(light.clone(), Some(gpu_field.clone()))
                .is_ok()
        );
        assert!(recipe.developed(light, Some(gpu_field)).is_err());
    }

    #[cfg(all(feature = "render", feature = "raw", feature = "project"))]
    #[test]
    fn rgb_sums_signed_hdr_samples_and_applies_component_correction_after_combining() {
        let (device, queue, renderer) = crate::photographic::test_support::render_context();
        let combined = combine(inputs()).unwrap();
        let nested = combine([combined.clone(), combined.clone(), combined.clone()]).unwrap();
        let field = Arc::new(
            crate::photographic::stages::flat_field::GpuFlatField::new(
                &device,
                Arc::new(
                    crate::flat_field::FlatField::from_nodes(
                        [11, 17, 2, 2],
                        [2, 2],
                        vec![glam::DVec3::new(2., 0.5, 4.); 4],
                    )
                    .unwrap(),
                ),
            )
            .unwrap(),
        );
        let corrected = crate::photographic::stages::flat_field::operation::apply(
            combined.clone(),
            Some(field),
            crate::photographic::camera::Mapping::Originals,
        )
        .unwrap();
        assert!(corrected.inputs()[0].same_capture(&combined));
        for (value, expected) in [
            (combined, [[-0.25, 3.5, 1.75, 0.], [7., -7., -0.125, 0.]]),
            (corrected, [[-0.5, 1.75, 7., 0.], [14., -3.5, -0.5, 0.]]),
            (nested, [[5., 5., 5., 0.], [-0.125, -0.125, -0.125, 0.]]),
        ] {
            let request = renderer
                .evaluation()
                .request(
                    value.clone(),
                    Region {
                        bounds: value.domain().finite().unwrap(),
                        grid: value.domain().grid,
                    },
                    Tiling { tile: [1, 1] },
                )
                .unwrap();
            renderer
                .evaluation()
                .read(
                    &queue,
                    &request,
                    || false,
                    |region, pixels| {
                        for (i, actual) in pixels.iter().enumerate() {
                            let x = region.x + i as i32 % region.width as i32;
                            assert_eq!(*actual, expected[(x - 11) as usize]);
                        }
                        Ok(())
                    },
                )
                .unwrap()
                .unwrap();
        }
    }
}
