//! Authored healing is a nonlocal CPU image calculation over unrepaired neutral pixels.
use crate::evaluation::*;
use crate::{
    Error,
    dust_repair::{Ap1, BaseImage, Execution, Repair, RepairMask},
    geometry::SourceRegion,
};
use std::sync::Arc;

use super::solver::{evaluate_image, input_regions};

const HEALING_KERNEL: &str = "ungraded-ap1-boundary-ranked-offset-v2";

#[cfg(test)]
pub(crate) mod kernel_observation;

pub(crate) fn compose(base: Value, repairs: &[Repair]) -> Result<Value, Error> {
    let replacements = repairs
        .iter()
        .map(|repair| Ok((repair.mask.clone(), healing_image(&base, repair)?)))
        .collect::<Result<Vec<_>, Error>>()?;
    compose_images(base, replacements)
}

pub(crate) fn compose_images(
    base: Value,
    replacements: Vec<(RepairMask, Value)>,
) -> Result<Value, Error> {
    if base.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2]) {
        return Err(Error::InvalidParameter(
            "healing requires original neutral cells",
        ));
    }
    let active = crate::geometry::SourceRegion::try_from(base.domain().finite()?)?;
    if replacements.is_empty() {
        return Ok(base);
    }
    let mut inputs = vec![base.clone()];
    let mut masks: Vec<RepairMask> = Vec::new();
    for (mask, image) in replacements {
        mask.validate()?;
        let region = bounds(&mask);
        if !active.contains_region(region) || masks.iter().any(|other| other.intersects(&mask)) {
            return Err(Error::InvalidParameter(
                "repair masks overlap or exceed the source",
            ));
        }
        if !image.domain().same_grid(base.domain())
            || !image.domain().contains_region(region.try_into()?)
        {
            return Err(Error::InvalidParameter(
                "replacement image differs from its original neutral cells",
            ));
        }
        inputs.push(image);
        masks.push(mask);
    }
    Ok(Value::from_operation(
        base.domain(),
        inputs,
        Compose { masks },
    ))
}

/// Failed healing is a finite image with a negative fourth component. Composition
/// keeps the underlying pixels; Dust can inspect the same result for its failure cue.
pub(crate) fn healing_image(base: &Value, repair: &Repair) -> Result<Value, Error> {
    if base.domain().grid != Grid::axis_aligned([0.; 2], [1.; 2]) {
        return Err(Error::InvalidParameter(
            "healing requires original neutral cells",
        ));
    }
    repair.mask.validate()?;
    let active = crate::geometry::SourceRegion::try_from(base.domain().finite()?)?;
    let bounds = bounds(&repair.mask);
    if !active.contains_region(bounds) {
        return Err(Error::InvalidParameter(
            "repair masks overlap or exceed the source",
        ));
    }
    let region = bounds.try_into()?;
    let calculation = Heal {
        repair: repair.clone(),
        active,
    };
    let (values, operation) = match calculation.input_regions() {
        Ok(regions) => {
            let identity = calculation.identity();
            let kernel: Arc<dyn CpuKernel> = Arc::new(calculation);
            #[cfg(test)]
            let (identity, kernel) = kernel_observation::decorate(identity, kernel);
            (
                regions
                    .into_iter()
                    .map(|region| base.request(region)?.read(region))
                    .collect::<Result<Vec<_>, _>>()?,
                value::Operation::cpu(HEALING_KERNEL, identity, kernel),
            )
        }
        Err(_) => (
            Vec::new(),
            value::Operation::new(
                "failed healing image v1",
                calculation.identity(),
                "fn pixel(p:vec2i,position:vec2f)->vec4f{return vec4f(0.0,0.0,0.0,-1.0);}",
                "pixel",
                value::Access::Pointwise,
            ),
        ),
    };
    value::Value::new(
        Domain {
            bounds: Some(region),
            ..base.domain()
        },
        region,
        values,
        operation,
    )
    .map_err(Into::into)
}

fn bounds(mask: &RepairMask) -> SourceRegion {
    let [x, y] = mask.origin();
    let [width, height] = mask.size();
    SourceRegion {
        x,
        y,
        width,
        height,
    }
}

struct Heal {
    repair: Repair,
    active: SourceRegion,
}
#[derive(Debug, PartialEq, Hash)]
struct HealingIdentity {
    contract: &'static str,
    mask: RepairMask,
    offset: [i32; 2],
    active: SourceRegion,
    #[cfg(test)]
    observation: Option<u64>,
}
impl Heal {
    fn identity(&self) -> HealingIdentity {
        HealingIdentity {
            contract: HEALING_KERNEL,
            mask: self.repair.mask.clone(),
            offset: self.repair.offset,
            active: self.active,
            #[cfg(test)]
            observation: None,
        }
    }

    fn input_regions(&self) -> Result<Vec<CellRegion>, Error> {
        input_regions(&self.repair, self.active)?
            .into_iter()
            .map(CellRegion::try_from)
            .collect()
    }
}
impl CpuKernel for Heal {
    fn run(
        &self,
        inputs: &[CpuImage],
        output: CellRegion,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<[f32; 4]>>, crate::evaluation::Error> {
        let mut base = Inputs(inputs);
        let mut execution = Execution { cancelled };
        let evaluated = evaluate_image(&self.repair, self.active, &mut base, &mut execution);
        if cancelled() || matches!(evaluated, Ok(None) | Err(Error::Cancelled)) {
            return Ok(None);
        }
        let cells = output.width as usize * output.height as usize;
        let Ok(Some(evaluated)) = evaluated else {
            return Ok(Some(vec![[0., 0., 0., -1.]; cells]));
        };
        let mut pixels = vec![[0.; 4]; cells];
        for (point, value) in evaluated.pixels() {
            if !value.iter().all(|value| value.is_finite()) {
                pixels.fill([0., 0., 0., -1.]);
                return Ok(Some(pixels));
            }
            pixels[output.index(point.map(|value| value as i32))] =
                [value[0], value[1], value[2], 0.];
        }
        Ok(Some(pixels))
    }
}
struct Inputs<'a>(&'a [CpuImage]);
impl BaseImage for Inputs<'_> {
    fn read(
        &mut self,
        region: SourceRegion,
        needed: Option<&[bool]>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<Ap1>>, Error> {
        let region: CellRegion = region.try_into()?;
        let input =
            self.0
                .iter()
                .find(|input| input.region == region)
                .ok_or(Error::InvalidParameter(
                    "healer requested an undeclared input",
                ))?;
        if needed.is_some_and(|mask| mask.len() != input.pixels.len()) {
            return Err(Error::InvalidParameter(
                "repair selection differs from its input",
            ));
        }
        let mut pixels = vec![[0.; 3]; input.pixels.len()];
        for (index, value) in input.pixels.iter().enumerate() {
            if cancelled() {
                return Ok(None);
            }
            if needed.is_none_or(|mask| mask[index]) {
                let rgb = [value[0], value[1], value[2]];
                if !rgb.iter().all(|value| value.is_finite()) {
                    return Err(Error::NumericalOverflow);
                }
                pixels[index] = rgb;
            }
        }
        Ok(Some(pixels))
    }
}

struct Compose {
    masks: Vec<RepairMask>,
}
impl Compose {
    fn influencing(
        &self,
        region: CellRegion,
    ) -> impl Iterator<Item = (usize, &RepairMask, CellRegion)> {
        self.masks
            .iter()
            .enumerate()
            .filter_map(move |(index, mask)| {
                let patch = bounds(mask);
                let origin = [region.x.max(patch.x as i32), region.y.max(patch.y as i32)];
                let end = [
                    region.right().min((patch.x + patch.width) as i32),
                    region.bottom().min((patch.y + patch.height) as i32),
                ];
                if end[0] <= origin[0] || end[1] <= origin[1] {
                    return None;
                }
                let selected = mask.selected_points().any(|point| {
                    i64::from(point[0]) >= i64::from(origin[0])
                        && i64::from(point[0]) < i64::from(end[0])
                        && i64::from(point[1]) >= i64::from(origin[1])
                        && i64::from(point[1]) < i64::from(end[1])
                });
                if !selected {
                    return None;
                }
                Some((
                    index + 1,
                    mask,
                    CellRegion::new(
                        origin,
                        [(end[0] - origin[0]) as u32, (end[1] - origin[1]) as u32],
                    ),
                ))
            })
    }
}
impl Operation for Compose {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(self.masks.clone()))
    }

    fn describe(
        &self,
        output: Output,
        inputs: &[crate::evaluation::value::Value],
        requested: &[CellRegion],
    ) -> Result<Output, crate::evaluation::Error> {
        let selected: Vec<_> = self
            .influencing(output.region)
            .filter(|(_, mask, _)| {
                mask.selected_points().any(|point| {
                    requested.iter().any(|read| {
                        i64::from(point[0]) >= i64::from(read.x)
                            && i64::from(point[0]) < i64::from(read.right())
                            && i64::from(point[1]) >= i64::from(read.y)
                            && i64::from(point[1]) < i64::from(read.bottom())
                    })
                })
            })
            .collect();
        if selected.is_empty() {
            return inputs[0].output(output.region);
        }
        Ok(output.with_dependencies(
            Some(RetainedKey::new(
                selected
                    .iter()
                    .map(|(_, mask, _)| (*mask).clone())
                    .collect::<Vec<_>>(),
            )),
            std::iter::once(inputs[0].dependency()).chain(
                selected
                    .iter()
                    .map(|(index, _, _)| inputs[*index].dependency()),
            ),
        ))
    }
    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, crate::evaluation::Error> {
        Ok(std::iter::once(Read::new(0, output))
            .chain(
                self.influencing(output)
                    .map(|(index, _, region)| Read::new(index, region)),
            )
            .collect())
    }
    fn calculation(
        self: std::sync::Arc<Self>,
        inputs: &[crate::evaluation::value::Value],
        domain: Domain,
        output: CellRegion,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, crate::evaluation::Error> {
        let inputs = crate::evaluation::value::Calculation::references(inputs);
        self.express(&inputs, domain, output)
            .map(Some)
            .map_err(Into::into)
    }
}

mod callable;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod tests;

#[cfg(all(test, target_os = "macos", feature = "raw", feature = "export"))]
#[test]
fn masked_replacement_declares_only_its_requested_original_cells_without_reading_pixels() {
    use crate::evaluation as e;

    struct Unread(e::Domain);
    impl e::Source for Unread {
        fn domain(&self) -> e::Domain {
            self.0
        }
        fn read(&self, _: e::CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
            panic!("describing reads must not acquire pixels")
        }
    }
    let domain = e::Domain {
        bounds: Some(e::CellRegion::new([0, 0], [128, 128])),
        grid: e::Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let base = e::source(Arc::new(Unread(domain)));
    let replacement = e::source(Arc::new(Unread(e::Domain {
        bounds: Some(e::CellRegion::new([16, 24], [16, 16])),
        ..domain
    })));
    let mask = crate::dust_repair::RepairMask::new([16, 24], [16, 16], vec![true; 256]).unwrap();
    let root = crate::photographic::stages::healing::operation::compose_images(
        base.clone(),
        vec![(mask, replacement.clone())],
    )
    .unwrap();
    for (output, expected) in [
        (
            e::CellRegion::new([0, 0], [128, 128]),
            vec![e::CellRegion::new([16, 24], [16, 16])],
        ),
        (
            e::CellRegion::new([20, 28], [4, 6]),
            vec![e::CellRegion::new([20, 28], [4, 6])],
        ),
        (e::CellRegion::new([100, 100], [8, 8]), Vec::new()),
    ] {
        assert_eq!(
            root.regions_for(&replacement, output, e::Tiling { tile: [128; 2] })
                .unwrap(),
            expected
        );
        assert_eq!(
            root.regions_for(&base, output, e::Tiling { tile: [128; 2] })
                .unwrap(),
            vec![output]
        );
    }
}
