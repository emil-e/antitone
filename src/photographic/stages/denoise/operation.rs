//! Bounded luminance and chroma denoising on an undecimated positive pyramid.

use super::{BANDS, DenoiseSettings};
use crate::evaluation::{
    CellRegion, Domain, Operation, Read, RetainedKey, Tiling, Value, WorkUnits,
    value::{self, Access, Calculation},
};
use crate::{Error, processing::InputSettings};
use std::sync::Arc;

mod film;
use film::FilmChroma;

const MAX_UNIT_SIDE: u32 = 256;

// Relative-light references by source band, estimated from quiet scan patches.
// The local median adjusts within a narrow range around this starting profile.
const FINE_BANDS: usize = 2;
const BROAD_REFERENCES: [[f32; 2]; BANDS - FINE_BANDS] = [
    [0.023, 0.051],
    [0.012, 0.035],
    [0.008, 0.020],
    [0.013, 0.013],
];

type Stride = [i32; 2];

struct ChromaBand {
    guide: ChromaGuide,
    strength: f32,
}

enum ChromaGuide {
    Fine {
        offset: Stride,
    },
    Adaptive {
        estimate: Stride,
        smooth: Stride,
        reference: [f32; 2],
    },
}

impl ChromaBand {
    fn support(&self) -> Stride {
        match self.guide {
            ChromaGuide::Fine { offset } => offset,
            ChromaGuide::Adaptive {
                estimate, smooth, ..
            } => std::array::from_fn(|axis| estimate[axis] + smooth[axis]),
        }
    }

    fn operation(
        label: &'static str,
        shader: &'static str,
        bounds: CellRegion,
        step: Stride,
        args: [f32; 2],
    ) -> value::Operation {
        let bounds = [bounds.x, bounds.y, bounds.right(), bounds.bottom()];
        let uniform = [
            bounds.map(|v| v as u32),
            [step[0] as u32, step[1] as u32, 0, 0],
            [args[0].to_bits(), args[1].to_bits(), 0, 0],
        ];
        value::Operation::new(label, uniform, shader, "pixel", Access::Neighborhood)
            .with_uniform("Parameters", &uniform)
    }

    fn apply(
        &self,
        domain: Domain,
        bounds: CellRegion,
        output: CellRegion,
        [hi, lo]: [Calculation; 2],
        base: Calculation,
    ) -> Result<Calculation, Error> {
        match self.guide {
            ChromaGuide::Fine { offset } => Calculation::new(
                domain,
                output,
                vec![hi, lo, base],
                Self::operation(
                    "Denoise fine chroma v1",
                    include_str!("operation/fine_chroma.wgsl"),
                    bounds,
                    offset,
                    [self.strength, 0.],
                )
                .with_input_access(vec![
                    Access::Pointwise,
                    Access::Neighborhood,
                    Access::Pointwise,
                ])
                .with_sampling_work(11),
            ),
            ChromaGuide::Adaptive {
                estimate,
                smooth,
                reference,
            } => {
                let mask_region = output.expanded(smooth.map(|step| step as u32), Some(bounds))?;
                let mask = Calculation::new(
                    domain,
                    mask_region,
                    vec![hi.clone(), lo.clone()],
                    Self::operation(
                        "Denoise chroma mask v1",
                        include_str!("operation/chroma_mask.wgsl"),
                        bounds,
                        estimate,
                        reference,
                    )
                    .with_sampling_work(18),
                )?;
                Calculation::new(
                    domain,
                    output,
                    vec![hi, lo, mask, base],
                    Self::operation(
                        "Denoise chroma band v1",
                        include_str!("operation/chroma_band.wgsl"),
                        bounds,
                        smooth,
                        [self.strength, 0.],
                    )
                    .with_input_access(vec![
                        Access::Pointwise,
                        Access::Pointwise,
                        Access::Neighborhood,
                        Access::Pointwise,
                    ])
                    .with_sampling_work(8),
                )
            }
        }
    }
}

pub(crate) fn apply(
    image: Value,
    settings: DenoiseSettings,
    input: InputSettings,
) -> Result<Value, Error> {
    let broad = if input.is_negative() {
        BroadChroma::Film
    } else {
        BroadChroma::Adaptive
    };
    denoise(image, settings, broad)
}

#[derive(Clone, Copy)]
enum BroadChroma {
    Adaptive,
    Film,
}

fn denoise(image: Value, settings: DenoiseSettings, broad: BroadChroma) -> Result<Value, Error> {
    settings.validate()?;
    if !settings.enabled() {
        return Ok(image);
    }

    let domain = image.domain();
    let weights = settings.weights();
    let strides = std::array::from_fn::<_, BANDS, _>(|band| {
        let step = f64::from(1 << band);
        domain.grid.pitch.map(|pitch| (step / pitch).round() as i32)
    });
    let adaptive = matches!(broad, BroadChroma::Adaptive) && settings.chroma > 0.;
    let film = match broad {
        BroadChroma::Film => FilmChroma::new(settings, strides, domain.grid.pitch),
        BroadChroma::Adaptive => None,
    };
    // A coarse camera proxy cannot resolve the smallest source-scale bands.
    let rgb_end = (0..BANDS)
        .rfind(|&band| {
            weights[band] > 0.
                && strides[band] != [0; 2]
                && (settings.luminance > 0. || adaptive || band < FINE_BANDS)
        })
        .map_or(0, |band| band + 1);
    let end = film.as_ref().map_or(rgb_end, |f| rgb_end.max(f.end()));
    if end == 0 {
        return Ok(image);
    }

    let mut strides = strides;
    strides[end..].fill([0; 2]);
    let denoise = Denoise {
        bounds: domain.finite()?,
        strides,
        rgb_end: if film.is_some() {
            rgb_end.max(FINE_BANDS)
        } else {
            rgb_end
        },
        weights,
        amount: [settings.luminance as f32, settings.chroma as f32],
        adaptive,
        film,
    };
    Ok(Value::from_operation(domain, [image], denoise))
}

struct Denoise {
    bounds: CellRegion,
    strides: [Stride; BANDS],
    rgb_end: usize,
    weights: [f32; BANDS],
    amount: [f32; 2],
    adaptive: bool,
    film: Option<FilmChroma>,
}

impl Denoise {
    fn chroma_band(&self, band: usize) -> Option<ChromaBand> {
        let stride = self.strides[band];
        let weight = self.weights[band];
        if self.amount[1] == 0. || weight == 0. || stride == [0; 2] {
            return None;
        }
        let amount = self.amount[1];
        if band < FINE_BANDS {
            // Keep moderate settings gentle while letting maximum Chroma use
            // the full scale weight, including for strong isolated residuals.
            return Some(ChromaBand {
                guide: ChromaGuide::Fine { offset: stride },
                strength: weight * amount * (0.55 + 0.45 * amount),
            });
        }

        if !self.adaptive {
            return None;
        }
        let step = |stride: i32, spacing: i32| if stride == 0 { 0 } else { spacing };
        // Compensate for the lower chroma thresholds at the broad end.
        let emphasis = if band >= 4 { 1.15 } else { 1. };
        Some(ChromaBand {
            guide: ChromaGuide::Adaptive {
                estimate: stride.map(|s| step(s, (s + 1).max(7))),
                smooth: stride.map(|s| step(s, (s / 2).max(1))),
                reference: BROAD_REFERENCES[band - FINE_BANDS],
            },
            strength: (weight * emphasis).min(1.) * amount,
        })
    }

    fn pass(&self, stride: i32, axis: usize) -> value::Operation {
        let mut step = [0, 0, 0, 0];
        step[axis] = stride;
        value::Operation::new(
            "Denoise spline pass v1",
            step,
            include_str!("operation/low_pass.wgsl"),
            "pixel",
            Access::Neighborhood,
        )
        .with_uniform(
            "Parameters",
            &[
                [
                    self.bounds.x,
                    self.bounds.y,
                    self.bounds.right(),
                    self.bounds.bottom(),
                ],
                step,
            ],
        )
    }

    /// Each level covers the next level's halo as well as the output. This lets
    /// the recombination and the next blur consume the same unit-local image.
    fn level_regions(&self, output: CellRegion) -> Result<[CellRegion; BANDS + 1], Error> {
        let mut regions = [output; BANDS + 1];
        let mut halo = [0; 2];
        for (i, stride) in self.strides.iter().enumerate().rev() {
            if let Some(chroma) = self.chroma_band(i) {
                for (radius, support) in halo.iter_mut().zip(chroma.support()) {
                    *radius = (*radius).max(support as u32);
                }
            }
            if self.film.as_ref().is_some_and(|f| f.needs_neighbors(i + 1)) {
                halo = halo.map(|radius| radius.max(1));
            }
            regions[i + 1] = output.expanded(halo, Some(self.bounds))?;
            for (radius, step) in halo.iter_mut().zip(stride) {
                *radius += 2 * *step as u32;
            }
        }
        regions[0] = output.expanded(halo, Some(self.bounds))?;
        Ok(regions)
    }

    fn blur_level(
        &self,
        domain: Domain,
        region: CellRegion,
        [x, y]: Stride,
        mut image: Calculation,
    ) -> Result<Calculation, Error> {
        if x != 0 {
            let horizontal = region.expanded([0, 2 * y as u32], Some(self.bounds))?;
            image = Calculation::new(domain, horizontal, vec![image], self.pass(x, 0))?;
        }
        if y != 0 {
            image = Calculation::new(domain, region, vec![image], self.pass(y, 1))?;
        }
        Ok(image)
    }

    fn luminance(&self) -> value::Operation {
        let w = self.weights;
        value::Operation::new(
            "Denoise luminance v1",
            (w.map(f32::to_bits), self.amount[0].to_bits()),
            include_str!("operation/shrink.wgsl"),
            "pixel",
            Access::Pointwise,
        )
        .with_uniform(
            "Parameters",
            &[[w[0], w[1], w[2], w[3]], [w[4], w[5], self.amount[0], 0.]],
        )
    }
}

impl Operation for Denoise {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new((
            "Positive denoise v4",
            self.strides,
            self.weights.map(f32::to_bits),
            self.amount.map(f32::to_bits),
            self.adaptive,
            self.film.as_ref().map(FilmChroma::key),
        )))
    }

    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, self.level_regions(output)?[0])])
    }

    fn work_units(&self, output: CellRegion, _budget: Tiling) -> Result<WorkUnits, Error> {
        crate::evaluation::aligned_units(self.bounds, output, [MAX_UNIT_SIDE; 2])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _budget: Tiling,
    ) -> Result<Option<Calculation>, Error> {
        let regions = self.level_regions(output)?;
        // Blur taps and recombination read overlapping interpreted samples. Keep
        // the bounded AP1 input in scratch instead of repeating interpretation per tap.
        let source = Calculation::input(inputs[0].request(regions[0])?).materialize_in_unit()?;
        let mut levels = Vec::with_capacity(BANDS + 1);
        levels.push(source.clone());
        let mut low = source.clone();
        for (i, &stride) in self.strides[..self.rgb_end].iter().enumerate() {
            low = self.blur_level(domain, regions[i + 1], stride, low)?;
            levels.push(low.clone());
        }
        let mut result = if self.amount[0] == 0. {
            source
        } else {
            let mut luma_levels = levels.clone();
            luma_levels.resize(BANDS + 1, low);
            Calculation::new(domain, output, luma_levels, self.luminance())?
        };
        for (i, pair) in levels.windows(2).enumerate() {
            if let Some(chroma) = self.chroma_band(i) {
                result = chroma.apply(
                    domain,
                    self.bounds,
                    output,
                    [pair[0].clone(), pair[1].clone()],
                    result,
                )?;
            }
        }
        if let Some(film) = &self.film {
            result = film.apply(
                &self,
                domain,
                regions,
                levels[FINE_BANDS].clone(),
                output,
                result,
            )?;
        }
        Ok(Some(result))
    }
}

#[cfg(all(test, feature = "editor"))]
mod tests;
