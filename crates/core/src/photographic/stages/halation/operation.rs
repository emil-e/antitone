//! The core and broad tail share one signed input window. Only red and green scatter.

use super::HalationParameters;
use crate::evaluation::{
    Binding, CellRegion, Domain, Error, Fragment, Operation, PlannedImage, Read, RetainedKey,
    Storage, Tiling, Value,
    value::{self, Calculation, GpuRasterKernel},
};
use std::sync::{Arc, OnceLock};

// Share of redistributed light, not of the incident exposure.
const TAIL_FRACTION: f32 = 0.02;

impl HalationParameters {
    pub(crate) fn compose(self, input: Value) -> Result<Value, crate::Error> {
        self.validate()?;
        if self.strength == 0. {
            return Ok(input);
        }
        let domain = input.domain();
        let halo = Halo {
            parameters: self,
            bounds: domain.bounds,
            core: Scale::new(self.sigma, domain.grid.pitch)?,
            tail: Scale::new(self.tail_sigma(), domain.grid.pitch)?,
        };
        Ok(Value::from_operation(domain, [input], halo))
    }
}

#[derive(Clone, Copy)]
struct Scale {
    sigma: [f32; 2],
    radius: [u32; 2],
}

#[derive(Clone, Copy)]
struct Halo {
    parameters: HalationParameters,
    bounds: Option<CellRegion>,
    core: Scale,
    tail: Scale,
}

impl Halo {
    fn input(&self, out: CellRegion) -> Result<CellRegion, Error> {
        out.expanded(self.tail.radius, self.bounds)
    }
}

impl Operation for Halo {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(self.parameters))
    }

    fn access(&self) -> value::Access {
        value::Access::Neighborhood
    }

    fn reads(&self, out: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, self.input(out)?)])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        out: CellRegion,
        _: Tiling,
    ) -> Result<Option<Calculation>, Error> {
        let input = inputs[0].request(self.input(out)?)?;
        Calculation::new(
            domain,
            out,
            vec![Calculation::input(input)],
            value::Operation::gpu_raster(*self),
        )
        .map(Some)
    }
}

fn shader() -> Arc<str> {
    static CODE: OnceLock<Arc<str>> = OnceLock::new();
    CODE.get_or_init(|| include_str!("halation.wgsl").into())
        .clone()
}

impl Scale {
    fn new(sigma: f64, pitch: [f64; 2]) -> Result<Self, crate::Error> {
        let response = Scale {
            sigma: pitch.map(|p| sigma as f32 / p as f32),
            radius: crate::gaussian::support(sigma, pitch),
        };
        // Four consecutive centres span 2r + 4 taps, indexed as signed offsets.
        if response.sigma.iter().any(|s| !s.is_finite() || *s <= 0.)
            || response
                .radius
                .iter()
                .any(|&r| r > (i32::MAX as u32 - 4) / 2)
        {
            return Err(crate::Error::InvalidParameter(
                "halation exceeds GPU representation",
            ));
        }
        Ok(response)
    }

    fn blur(
        self,
        fragment: &mut Fragment,
        source: PlannedImage,
        out: CellRegion,
    ) -> Result<PlannedImage, Error> {
        let domain = source.domain;
        let rows = out.expanded([0, self.radius[1]], domain.bounds)?;
        let mut input = source;
        for (axis, region) in [rows, out].into_iter().enumerate() {
            let output = fragment.image(domain, region);
            let taps = 2 * self.radius[axis] + 4;
            let weights = fragment.resource(Storage::Buffer(u64::from(taps) * 16));
            let args = fragment.uniform(&[
                input.region.packed(),
                region.packed(),
                [
                    axis as u32,
                    self.radius[axis],
                    domain.grid.coverage,
                    self.sigma[axis].to_bits(),
                ],
            ]);
            fragment.compute(
                shader(),
                "weights",
                vec![(0, args.clone()), (2, Binding::Write(weights))],
                taps,
            );
            let mut size = output.size();
            size[axis] = size[axis].div_ceil(4);
            fragment.compute(
                shader(),
                "blur",
                vec![
                    (0, args),
                    (1, Binding::Read(input.resource)),
                    (2, Binding::Write(output.resource)),
                    (3, Binding::Read(weights)),
                ],
                size[0] * size[1],
            );
            input = output;
        }
        Ok(input)
    }
}

impl GpuRasterKernel for Halo {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), Error> {
        let [source] = inputs else {
            return Err(Error::InvalidParameter("halation expects one source"));
        };
        let core = self.core.blur(fragment, *source, output.region)?;
        let tail = self.tail.blur(fragment, *source, output.region)?;
        let [red, green, _] = self.parameters.fractions().map(|a| a as f32);
        let args = fragment.uniform(&[
            source.region.packed(),
            output.region.packed(),
            [red, green, TAIL_FRACTION, 0.].map(f32::to_bits),
        ]);
        fragment.compute(
            shader(),
            "redistribute",
            vec![
                (1, Binding::Read(source.resource)),
                (2, Binding::Write(output.resource)),
                (4, Binding::Read(core.resource)),
                (5, Binding::Read(tail.resource)),
                (6, args),
            ],
            output.cells(),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
