//! Source-grid windows and bounded GPU work for independent spectral corrections.

use super::UNIT_SIDE;
use crate::evaluation::{
    Binding, CellRegion, Domain, Error, Fragment, Operation, PlannedImage, Read, RetainedKey,
    Storage, Tiling, Value, Work, WorkUnits, aligned_units,
    value::{self, Access, Calculation, GpuRasterKernel},
};
use std::sync::{Arc, OnceLock};

const APERTURES: [u32; 15] = [8, 12, 16, 20, 24, 28, 32, 40, 48, 56, 64, 80, 96, 112, 128];
const LANES: u32 = 128;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum Signal {
    Luminance,
    Chroma,
}

/// The target context is 128 original pixels, regardless of which scales the
/// noise prior targets. Ease between adjacent supported view-grid apertures.
pub(super) fn correction(source: &Value, signal: Signal, size: f32) -> Result<Value, Error> {
    let domain = source.domain();
    let bounds = domain.finite()?;
    let [x, y] = domain.grid.pitch;
    let pitch = (x * y).sqrt().max(1.);
    let ideal = 128. / pitch;
    let at = |cells| {
        Value::from_operation(
            domain,
            [source.clone()],
            Endpoint {
                bounds,
                cells,
                pitch: (pitch as f32).to_bits(),
                size: size.to_bits(),
                signal,
            },
        )
        .for_reuse()
    };
    for (&low, &high) in APERTURES.iter().zip(&APERTURES[1..]) {
        let middle = f64::from(low + high) * 0.5;
        if ideal <= middle - 1. {
            return Ok(at(low));
        }
        if ideal < middle + 1. {
            let t = ((ideal - middle + 1.) * 0.5) as f32;
            return Ok(Value::from_operation(
                domain,
                [at(low), at(high)],
                ApertureBlend(t * t * (3. - 2. * t)),
            ));
        }
    }
    Ok(at(128))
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
    cells: u32,
    pitch: u32,
    size: u32,
    signal: Signal,
}

impl Endpoint {
    fn input_region(&self, out: CellRegion) -> Result<CellRegion, Error> {
        out.expanded([self.cells - 1; 2], Some(self.bounds))
    }

    fn shader(&self, packed: bool) -> Arc<str> {
        static PACKED_LUMINANCE: OnceLock<Arc<str>> = OnceLock::new();
        static LUMINANCE: OnceLock<Arc<str>> = OnceLock::new();
        static CHROMA: OnceLock<Arc<str>> = OnceLock::new();
        static FULL_CHROMA: OnceLock<Arc<str>> = OnceLock::new();
        let full = self.cells == LANES;
        let (cache, model) = match self.signal {
            Signal::Luminance if packed => (&PACKED_LUMINANCE, include_str!("luminance.wgsl")),
            Signal::Luminance => (&LUMINANCE, include_str!("luminance.wgsl")),
            Signal::Chroma if full => (&FULL_CHROMA, include_str!("chroma.wgsl")),
            Signal::Chroma => (&CHROMA, include_str!("chroma.wgsl")),
        };
        cache
            .get_or_init(|| {
                let engine = include_str!("directional.wgsl");
                // Original-grid dispatches can specialize the FFT addressing
                // and butterfly loops without a second transform implementation.
                format!("const LANES = {LANES}u;\nconst FULL_APERTURE = {full};\nconst PACKED = {packed};\n{engine}\n{model}").into()
            })
            .clone()
    }

    fn film_prior(&self, pitch: f64) -> ([f64; 4], f64) {
        let size_ratio = f64::from(f32::from_bits(self.size)) / 1.55;
        let view_power = pitch.powf(-4. / 3.) / pitch.min(2.);
        let area = f64::from(self.cells).powi(2);
        match self.signal {
            Signal::Luminance => {
                let power = 19.509_748 * (f64::from(self.cells) / 32.).powi(2) * view_power;
                let broad_power = 2.133_171_98 * size_ratio.powf(1.75);
                let t = size_ratio.log2().clamp(0., 1.);
                (
                    [power, 0.20 / size_ratio, broad_power, 0.],
                    0.98 * t * t * (3. - 2. * t),
                )
            }
            Signal::Chroma => {
                // Dilation in both frequency dimensions preserves the prior's integrated variance.
                let scale = area * size_ratio.powi(2) * view_power;
                (
                    [
                        63.06610794653918 * scale,
                        7.47085459933645 * scale,
                        32.89137848975879 * scale,
                        size_ratio,
                    ],
                    0.49,
                )
            }
        }
    }
}

impl Operation for Endpoint {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(("Directional Wiener correction", *self)))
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
                "directional Wiener expects one raster",
            ));
        };
        let n = self.cells;
        let dst = output.region;
        let hop = (n / 4) as i32;
        let axis = |start: i32, end: i32, anchor: i32| {
            let first = (start - anchor).div_euclid(hop) - 3;
            let last = (end - 1 - anchor).div_euclid(hop);
            (anchor + first * hop, (last - first + 1) as u32)
        };
        let (x, columns) = axis(dst.x, dst.right(), self.bounds.x);
        let (y, rows) = axis(dst.y, dst.bottom(), self.bounds.y);
        let packed = self.signal == Signal::Luminance && n == 128;
        let row_length = if packed { n / 2 } else { n };
        let half_spectrum = n / 2 + 1;
        let stored_columns = if packed { half_spectrum } else { n };
        let signal_components = match self.signal {
            Signal::Luminance => 1,
            Signal::Chroma => 2,
        };
        let pitch = f64::from(f32::from_bits(self.pitch));
        let (prior, relief) = self.film_prior(pitch);
        let sine_weighted_xx = (0..n)
            .map(|p| {
                let t = (f64::from(p) + 0.5) / f64::from(n);
                (std::f64::consts::PI * t).sin().powi(2) * (t - 0.5).powi(2)
            })
            .sum::<f64>()
            * f64::from(n)
            * 0.5;
        let rect = |r: CellRegion| [r.x as u32, r.y as u32, r.width, r.height];
        let floats = |row: [f64; 4]| row.map(|v| (v as f32).to_bits());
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
            [n, 0, 0, 0],
            floats([pitch, relief, sine_weighted_xx.recip(), 0.]),
            floats(prior),
        ]);

        let blocks = u64::from(columns) * u64::from(rows);
        let matrix_bytes = blocks * u64::from(n * stored_columns) * 8;
        let a = fragment.resource(Storage::Buffer(matrix_bytes));
        let b = fragment.resource(Storage::Buffer(matrix_bytes));
        let state = fragment.resource(Storage::Buffer(blocks * signal_components * 16));
        let tables = fragment.resource(Storage::Buffer(u64::from(n + 2 * n * half_spectrum) * 16));
        let pixels = source.region.width * source.region.height;
        let sample_bytes = if self.signal == Signal::Luminance {
            4
        } else {
            16
        };
        let prepared = fragment.resource(Storage::Buffer(u64::from(pixels) * sample_bytes));
        let shader = self.shader(packed);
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

        let row_groups = n.div_ceil(LANES / row_length);
        let column_groups = stored_columns.div_ceil(LANES / n);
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
            });
        };
        pass("fit", &[(4, state), (7, prepared)], 1);
        pass(
            "forward_rows",
            &[(3, b), (4, state), (7, prepared)],
            row_groups,
        );
        pass("forward_columns", &[(2, a), (3, b)], column_groups);
        if relief > 0. {
            pass("directions", &[(2, a), (4, state)], 1);
        }
        pass(
            "inverse_columns",
            &[(2, a), (3, b), (4, state)],
            column_groups,
        );
        pass("inverse_rows", &[(2, a), (3, b)], row_groups);
        let uncondition = match self.signal {
            Signal::Luminance => (5, Binding::Read(source.resource)),
            Signal::Chroma => (7, Binding::Write(prepared)),
        };
        fragment.compute(
            shader,
            "overlap",
            vec![
                (0, u),
                (2, Binding::Write(a)),
                (6, Binding::Write(output.resource)),
                uncondition,
            ],
            dst.width * dst.height,
        );
        Ok(())
    }
}
