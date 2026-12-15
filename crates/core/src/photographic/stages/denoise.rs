use crate::{
    Error,
    evaluation::{
        CellRegion, Domain, Operation, Read, RetainedKey, Tiling, Value, WorkUnits, aligned_units,
        value::{self, Access, Calculation},
    },
    processing::FilmNoiseReduction,
};
use std::sync::Arc;

mod spectral;

const UNIT_SIDE: u32 = 256;

pub(crate) fn apply(source: Value, settings: FilmNoiseReduction) -> Result<Value, Error> {
    let amounts = settings.amounts();
    if amounts == [0.; 2] {
        return Ok(source);
    }
    settings.validate()?;

    let domain = source.domain();
    let correction = spectral::correction(&source, settings.grain_size as f32, amounts[1] > 0.)?;
    Ok(Value::from_operation(
        domain,
        [source, correction],
        Finish {
            bounds: domain.finite()?,
            amounts,
        },
    ))
}

/// Amounts fade the original texture in linear AP1, never changing the separation.
struct Finish {
    bounds: CellRegion,
    amounts: [f32; 2],
}

impl Operation for Finish {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new((
            "Film noise correction",
            self.bounds,
            self.amounts.map(f32::to_bits),
        )))
    }

    fn access(&self) -> Access {
        Access::Pointwise
    }

    fn reads(&self, out: CellRegion) -> Result<Vec<Read>, crate::evaluation::Error> {
        Ok(vec![Read::new(0, out), Read::new(1, out)])
    }

    fn work_units(
        &self,
        out: CellRegion,
        _: Tiling,
    ) -> Result<WorkUnits, crate::evaluation::Error> {
        aligned_units(self.bounds, out, [UNIT_SIDE; 2])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        out: CellRegion,
        _: Tiling,
    ) -> Result<Option<Calculation>, crate::evaluation::Error> {
        let code = "fn pixel(p: vec2i, pos: vec2f, a: vec4f, delta: vec4f, u: vec4f) -> vec4f {
            let rgb = a.rgb + vec3f(u.x * delta.w) + u.y * delta.rgb;
            return vec4f(rgb, a.w);
        }";
        let [light, colour] = self.amounts;
        Calculation::new(
            domain,
            out,
            vec![
                Calculation::input(inputs[0].request(out)?),
                Calculation::input(inputs[1].request(out)?),
            ],
            value::Operation::new(
                "Film noise correction",
                self.amounts.map(f32::to_bits),
                code,
                "pixel",
                Access::Pointwise,
            )
            .with_uniform("vec4f", &[light, colour, 0., 0.]),
        )
        .map(Some)
    }
}

#[cfg(test)]
mod tests;
