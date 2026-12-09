use crate::{
    Error,
    evaluation::{
        CellRegion, Domain, Operation, Read, RetainedKey, Tiling, Value, WorkUnits, aligned_units,
        value::{self, Access, Calculation},
    },
    processing::FilmNoiseReduction,
};
use std::sync::Arc;

mod directional;
use directional::Signal;

const UNIT_SIDE: u32 = 256;

pub(crate) fn apply(source: Value, settings: FilmNoiseReduction) -> Result<Value, Error> {
    if !settings.enabled() {
        return Ok(source);
    }
    settings.validate()?;

    let domain = source.domain();
    let mut inputs = vec![source.clone()];
    let luminance = settings.luminance as f32;
    let chroma = settings.chroma as f32;
    for (signal, amount) in [(Signal::Luminance, luminance), (Signal::Chroma, chroma)] {
        if amount > 0. {
            inputs.push(directional::correction(
                &source,
                signal,
                settings.grain_size as f32,
            )?);
        }
    }
    let blend = match (luminance > 0., chroma > 0.) {
        (true, true) => Blend::Both { luminance, chroma },
        (true, false) => Blend::Luminance(luminance),
        (false, true) => Blend::Chroma(chroma),
        (false, false) => return Ok(source),
    };
    Ok(Value::from_operation(
        domain,
        inputs,
        Finish {
            bounds: domain.finite()?,
            blend,
        },
    ))
}

/// The two estimates are reusable independently of Amount and of each other.
/// Reading both in one aligned unit avoids materializing a raster between blends.
struct Finish {
    bounds: CellRegion,
    blend: Blend,
}

#[derive(Clone, Copy)]
enum Blend {
    Luminance(f32),
    Chroma(f32),
    Both { luminance: f32, chroma: f32 },
}

impl Blend {
    fn amounts(self) -> [f32; 4] {
        let (luminance, chroma) = match self {
            Self::Luminance(a) => (a, 0.),
            Self::Chroma(a) => (0., a),
            Self::Both { luminance, chroma } => (luminance, chroma),
        };
        [luminance, chroma, 0., 0.]
    }
}

impl Operation for Finish {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new((
            "Film noise correction",
            self.bounds,
            self.blend.amounts().map(f32::to_bits),
        )))
    }

    fn access(&self) -> Access {
        Access::Pointwise
    }

    fn reads(&self, out: CellRegion) -> Result<Vec<Read>, crate::evaluation::Error> {
        let count = if matches!(self.blend, Blend::Both { .. }) {
            3
        } else {
            2
        };
        Ok((0..count).map(|i| Read::new(i, out)).collect())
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
        let code = match self.blend {
            Blend::Luminance(_) => {
                "fn pixel(p: vec2i, pos: vec2f, a: vec4f, l: vec4f, u: vec4f) -> vec4f {
                return vec4f(a.rgb + vec3f(u.x * l.x), a.w);
            }"
            }
            Blend::Chroma(_) => {
                "fn pixel(p: vec2i, pos: vec2f, a: vec4f, c: vec4f, u: vec4f) -> vec4f {
                return vec4f(a.rgb + u.y * c.rgb, a.w);
            }"
            }
            Blend::Both { .. } => {
                "fn pixel(p: vec2i, pos: vec2f, a: vec4f, l: vec4f, c: vec4f, u: vec4f) -> vec4f {
                return vec4f((a.rgb + vec3f(u.x * l.x)) + u.y * c.rgb, a.w);
            }"
            }
        };
        let values = inputs
            .iter()
            .map(|v| v.request(out).map(Calculation::input))
            .collect::<Result<Vec<_>, _>>()?;
        let amounts = self.blend.amounts();
        Calculation::new(
            domain,
            out,
            values,
            value::Operation::new(
                "Film noise correction",
                amounts.map(f32::to_bits),
                code,
                "pixel",
                Access::Pointwise,
            )
            .with_uniform("vec4f", &amounts),
        )
        .map(Some)
    }
}

#[cfg(test)]
mod tests;
