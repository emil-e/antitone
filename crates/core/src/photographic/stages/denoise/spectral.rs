//! Source-aligned windows and bounded GPU work for local grain separation.

use super::UNIT_SIDE;
use crate::evaluation::{
    Binding, CellRegion, Domain, Error, Fragment, Operation, PlannedImage, Read, RetainedKey,
    Storage, Tiling, Value, Work, WorkUnits, aligned_units,
    value::{self, Access, Calculation, GpuRasterKernel},
};
use std::sync::{Arc, OnceLock};

const SPANS: [u32; 12] = [8, 12, 16, 24, 32, 48, 64, 96, 128, 192, 256, 512];
const MAX_APERTURE: u32 = 256;

/// Interpolate cached corrections, not spectra. Each endpoint estimates grain
/// in its own window, so Scale edits between the same two endpoints can reuse
/// both estimates, just like edits to either amount.
pub(super) fn correction(source: &Value, scale: f64, chroma: bool) -> Result<Value, Error> {
    let domain = source.domain();
    let bounds = domain.finite()?;
    let [x, y] = domain.grid.pitch;
    let pitch = (x * y).sqrt().max(1.);
    let ideal =
        (128. * scale / pitch).clamp(f64::from(SPANS[0]), f64::from(SPANS[SPANS.len() - 1]));
    let at = |span: u32| {
        Value::from_operation(
            domain,
            [source.clone()],
            Endpoint {
                bounds,
                span,
                chroma,
            },
        )
        .for_reuse()
    };
    let i = SPANS.partition_point(|&span| f64::from(span) < ideal);
    let high = SPANS[i];
    if ideal == f64::from(high) {
        return Ok(at(high));
    }
    let low = SPANS[i - 1];
    let mix = ((ideal / f64::from(low)).ln() / (f64::from(high) / f64::from(low)).ln()) as f32;
    Ok(Value::from_operation(
        domain,
        [at(low), at(high)],
        ApertureBlend(mix),
    ))
}

struct ApertureBlend(f32);

impl Operation for ApertureBlend {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new((
            "Wiener aperture blend",
            self.0.to_bits(),
        )))
    }

    fn access(&self) -> Access {
        Access::Pointwise
    }

    fn reads(&self, out: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, out), Read::new(1, out)])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        out: CellRegion,
        _: Tiling,
    ) -> Result<Option<Calculation>, Error> {
        let program = "fn pixel(p: vec2i, pos: vec2f, a: vec4f, b: vec4f, t: vec4f) -> vec4f {
            return mix(a, b, t.x);
        }";
        Calculation::new(
            domain,
            out,
            vec![
                Calculation::input(inputs[0].request(out)?),
                Calculation::input(inputs[1].request(out)?),
            ],
            value::Operation::new(
                "Wiener aperture blend",
                self.0.to_bits(),
                program,
                "pixel",
                Access::Pointwise,
            )
            .with_uniform("vec4f", &[self.0, 0., 0., 0.]),
        )
        .map(Some)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct Endpoint {
    bounds: CellRegion,
    span: u32,
    chroma: bool,
}

impl Endpoint {
    fn cells(&self) -> u32 {
        // At the largest saved settings keep extending the grain model
        // without exceeding the device workgroup and halo budgets.
        self.span.min(MAX_APERTURE)
    }

    fn input_region(&self, out: CellRegion) -> Result<CellRegion, Error> {
        out.expanded([self.cells() - 1; 2], Some(self.bounds))
    }

    fn shader(&self) -> Arc<str> {
        static SHADERS: [OnceLock<Arc<str>>; SPANS.len()] =
            [const { OnceLock::new() }; SPANS.len()];
        let n = self.cells();
        SHADERS[SPANS.partition_point(|&span| span < n)]
            .get_or_init(|| {
                let lanes = n.max(64).next_power_of_two();
                let engine = concat!(
                    include_str!("conditioning.wgsl"),
                    include_str!("spectral.wgsl")
                );
                format!("const N = {n}u;\nconst LANES = {lanes}u;\n{engine}").into()
            })
            .clone()
    }
}

impl Operation for Endpoint {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(("Film grain separation", *self)))
    }

    fn access(&self) -> Access {
        Access::Neighborhood
    }

    fn reads(&self, out: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, self.input_region(out)?)])
    }

    fn work_units(&self, out: CellRegion, _: Tiling) -> Result<WorkUnits, Error> {
        aligned_units(self.bounds, out, [UNIT_SIDE; 2])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        out: CellRegion,
        _: Tiling,
    ) -> Result<Option<Calculation>, Error> {
        let source = inputs[0].request(self.input_region(out)?)?;
        Calculation::new(
            domain,
            out,
            vec![Calculation::input(source)],
            value::Operation::gpu_raster(*self),
        )
        .map(Some)
    }
}

impl GpuRasterKernel for Endpoint {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), Error> {
        let [source] = inputs else {
            return Err(Error::InvalidParameter(
                "grain separation expects one raster",
            ));
        };
        let n = self.cells();
        let lanes = n.max(64).next_power_of_two();
        let dst = output.region;
        let hop = (n / 4) as i32;
        let axis = |start: i32, end: i32, anchor: i32| {
            let first = (start - anchor).div_euclid(hop) - 3;
            let last = (end - 1 - anchor).div_euclid(hop);
            (anchor + first * hop, (last - first + 1) as u32)
        };
        let (x, columns) = axis(dst.x, dst.right(), self.bounds.x);
        let (y, rows) = axis(dst.y, dst.bottom(), self.bounds.y);
        // Offset every other row by a quarter window. Eight tapered estimates
        // still sum to a constant at every pixel, at half the transform cost.
        let columns = columns.div_ceil(2);
        let half_spectrum = n / 2 + 1;
        let sine_weighted_xx = (0..n)
            .map(|p| {
                let t = (f64::from(p) + 0.5) / f64::from(n);
                (std::f64::consts::PI * t).sin().powi(2) * (t - 0.5).powi(2)
            })
            .sum::<f64>()
            * f64::from(n)
            * 0.5;
        let rect = |r: CellRegion| [r.x as u32, r.y as u32, r.width, r.height];
        let blocks = u64::from(columns) * u64::from(rows);
        let matrix_bytes = blocks * u64::from(n * half_spectrum) * 8;
        let a = fragment.resource(Storage::Buffer(matrix_bytes));
        let b = fragment.resource(Storage::Buffer(matrix_bytes));
        let state = fragment.resource(Storage::Buffer(blocks * 32));
        let tables = fragment.resource(Storage::Buffer(u64::from(n + 2 * n * half_spectrum) * 16));
        let pixels = source.region.width * source.region.height;
        let prepared = fragment.resource(Storage::Buffer(u64::from(pixels) * 4));
        // Only low frequencies can share protection. Keep their luminance
        // evidence across channels, not a second copy of the spectrum.
        let radius = (27 * n).div_ceil(n.max(64));
        let shared = if self.chroma {
            radius * (2 * radius - 1)
        } else {
            0
        };
        let protection = fragment.resource(Storage::Buffer(blocks * u64::from(1 + shared) * 4));
        let count = dst.width * dst.height;
        let channels = if self.chroma { 3 } else { 1 };
        let deltas = fragment.resource(Storage::Buffer(u64::from(count * channels) * 4));
        let row_groups = n.div_ceil(lanes / (n / 2));
        let column_groups = half_spectrum.div_ceil(lanes / n);
        let shader = self.shader();

        // Colour is relative to luminance. Estimate luminance first, even for
        // chroma-only edits, then reuse the same FFT workspace for both axes.
        for channel in 0..channels {
            let u = fragment.uniform(&[
                rect(source.region),
                rect(dst),
                [
                    self.bounds.x,
                    self.bounds.y,
                    self.bounds.right(),
                    self.bounds.bottom(),
                ]
                .map(|v| v as u32),
                [x as u32, y as u32, columns, rows],
                [radius, channel, channels, 0],
                [
                    (self.span as f32 / n as f32).to_bits(),
                    0,
                    (sine_weighted_xx.recip() as f32).to_bits(),
                    0,
                ],
            ]);
            fragment.compute(
                shader.clone(),
                "table",
                vec![(0, u.clone()), (1, Binding::Write(tables))],
                n * half_spectrum,
            );
            fragment.compute(
                shader.clone(),
                "prepare",
                vec![
                    (0, u.clone()),
                    (5, Binding::Read(source.resource)),
                    (7, Binding::Write(prepared)),
                ],
                pixels,
            );

            let mut pass = |entry, resources: &[_], z| {
                let mut bindings = vec![(0, u.clone()), (1, Binding::Write(tables))];
                bindings.extend(
                    resources
                        .iter()
                        .map(|&(i, resource)| (i, Binding::Write(resource))),
                );
                fragment.work.push(Work::Compute {
                    code: shader.clone(),
                    entry,
                    bindings,
                    groups: [columns, rows, z],
                    initialize: None,
                    sampling_work: 1,
                    unit_output: None,
                });
            };
            pass("fit", &[(4, state), (7, prepared)], 1);
            pass(
                "forward_rows",
                &[(3, b), (4, state), (7, prepared)],
                row_groups,
            );
            pass("forward_columns", &[(2, a), (3, b)], column_groups);
            pass("estimate", &[(2, a), (4, state), (8, protection)], 1);
            pass(
                "pool",
                &[(2, a), (3, b), (4, state), (8, protection)],
                n.div_ceil(lanes / n),
            );
            pass(
                "inverse_columns",
                &[(2, a), (3, b), (8, protection)],
                column_groups,
            );
            pass("inverse_rows", &[(2, a), (3, b)], row_groups);
            fragment.compute(
                shader.clone(),
                "overlap",
                vec![
                    (0, u.clone()),
                    (2, Binding::Write(a)),
                    (9, Binding::Write(deltas)),
                ],
                count,
            );
            if channel + 1 == channels {
                fragment.compute(
                    shader.clone(),
                    "separate",
                    vec![
                        (0, u),
                        (5, Binding::Read(source.resource)),
                        (6, Binding::Write(output.resource)),
                        (9, Binding::Write(deltas)),
                    ],
                    count,
                );
            }
        }
        Ok(())
    }
}
