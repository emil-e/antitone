//! Fast local Laplacian analysis for two unit-EV responses on the grading grid.

use crate::color::AP1_TO_XYZ;
use crate::evaluation::{
    Binding, CellRegion, Domain, Error, Fragment, Operation, PlannedImage, Read, Resource,
    RetainedKey, Storage, Tiling, Value, Work, WorkUnits, tiled_units,
    value::{self, Access, Calculation, GpuRasterKernel},
};
use crate::grade::DynamicRange;
use std::sync::{Arc, OnceLock};

// Each plane holds four half-precision remaps. The guide and the reconstructed
// responses stay in f32; only the bounded differences trade precision for space.
const PLANES: u32 = 8;
const MAX_DEPTH: f64 = 7.;
const WIDTH_EV: f32 = 5.;

/// Calibrate slider travel against a uniform patch four stops from grey.
/// Use the same signed mapping outward so sensitivity matches across zero.
pub(super) fn exposure_scales(range: DynamicRange) -> [f32; 4] {
    const FULL_SCALE_EV: f64 = 8.;
    const REFERENCE_EV: f64 = 4.;

    let t = REFERENCE_EV / REFERENCE_EV.hypot(f64::from(WIDTH_EV));
    let response = t * t * (3. - 2. * t);
    let full_shift = FULL_SCALE_EV * response;

    // Invert the shader's inward taper a*d/(d+a) so fraction x delivers
    // x times the full correction at the reference, without changing the ends.
    let scale =
        |x: f64| (FULL_SCALE_EV * x / (1. + (1. - x.abs()) * full_shift / REFERENCE_EV)) as f32;
    [scale(range.shadows), scale(range.highlights), 0., 0.]
}

pub(super) fn responses(input: Value, binding_bytes: u64) -> Result<Value, crate::Error> {
    let domain = input.domain();
    let pitch = domain.grid.pitch;
    if pitch.iter().any(|p| !p.is_finite() || *p <= 0.) {
        return Err(crate::Error::InvalidParameter(
            "invalid Dynamic Range grid pitch",
        ));
    }
    // Hold the coarsest scale near 128 original pixels as the view shrinks,
    // fading in the final band continuously between octaves.
    let octaves = (pitch[0].log2() + pitch[1].log2()) * 0.5;
    let analysis = Analysis {
        bounds: domain.finite()?.validate()?,
        depth: (MAX_DEPTH - octaves).clamp(1., MAX_DEPTH) as f32,
        binding_bytes,
    };
    Ok(Value::from_operation(domain, [input], analysis).for_reuse())
}

struct Analysis {
    bounds: CellRegion,
    depth: f32,
    binding_bytes: u64,
}

impl Operation for Analysis {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new((
            "dynamic range responses",
            self.bounds,
            self.depth.to_bits(),
        )))
    }

    fn access(&self) -> Access {
        Access::Neighborhood
    }

    fn work_units(&self, output: CellRegion, _: Tiling) -> Result<WorkUnits, Error> {
        // A 5-tap reduction and expansion each add at most two cells per
        // side per octave. At half resolution the first bank uses four times
        // as many bytes per cell as RGBA, but fits the same full-res bound.
        let halo = 8 * ((1u32 << self.depth.ceil() as u32) - 1);
        let side = ((self.binding_bytes / 16).isqrt() as u32).saturating_sub(halo);
        if output.width > side || output.height > side {
            // Keep wide and edge-clipped windows whole when they actually fit.
            let pyramid = self.pyramid(output)?;
            let cells = |r: CellRegion| u64::from(r.width) * u64::from(r.height);
            if cells(pyramid.input) > self.binding_bytes / 16
                || cells(pyramid.levels[1].gaussian) > self.binding_bytes / (8 * u64::from(PLANES))
            {
                if side == 0 {
                    return Err(Error::EvaluationLimit(
                        "dynamic range support exceeds GPU storage",
                    ));
                }
                return tiled_units(output, [side; 2]);
            }
        }
        Ok(Box::new(std::iter::once(output.validate()?)))
    }

    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, self.pyramid(output)?.input)])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _: Tiling,
    ) -> Result<Option<Calculation>, Error> {
        let pyramid = self.pyramid(output)?;
        let input = inputs[0].request(pyramid.input)?;
        Calculation::new(
            domain,
            output,
            vec![Calculation::input(input)],
            value::Operation::gpu_raster(pyramid),
        )
        .map(Some)
    }
}

/// Both windows use photograph-relative coordinates, never the request's phase.
#[derive(Clone, Copy)]
struct Level {
    gaussian: CellRegion,
    response: CellRegion,
}

struct Pyramid {
    input: CellRegion,
    levels: Vec<Level>,
    depth: f32,
}

impl Analysis {
    fn pyramid(&self, output: CellRegion) -> Result<Pyramid, Error> {
        if !self.bounds.contains_region(output) {
            return Err(Error::InvalidParameter(
                "dynamic range request outside the photograph",
            ));
        }
        let count = self.depth.ceil() as usize;
        let mut response = CellRegion {
            x: output.x - self.bounds.x,
            y: output.y - self.bounds.y,
            ..output
        };
        let mut levels = Vec::with_capacity(count + 1);
        for level in 0..=count {
            if level > 0 {
                // Even cells interpolate three parents; odd cells average two.
                response = self.project(response, level, |start, end| {
                    (start.saturating_sub(1) / 2, end.div_ceil(2) + 1)
                });
            }
            levels.push(Level {
                gaussian: response,
                response,
            });
        }
        // Work back through the 5-tap reductions. These halos also contain
        // every finer response, so only true photograph edges need clamping.
        for level in (0..count).rev() {
            levels[level].gaussian =
                self.project(levels[level + 1].gaussian, level, |start, end| {
                    ((2 * start).saturating_sub(2), 2 * end + 1)
                });
        }
        let first = levels[0].gaussian;
        let input = CellRegion {
            x: self.bounds.x + first.x,
            y: self.bounds.y + first.y,
            ..first
        };
        Ok(Pyramid {
            input,
            levels,
            depth: self.depth,
        })
    }

    fn project(
        &self,
        region: CellRegion,
        level: usize,
        support: impl Fn(u32, u32) -> (u32, u32),
    ) -> CellRegion {
        // Relative edges are in 0..=i32::MAX. Use u32 for doubling a
        // half-resolution edge plus filter support before clipping it.
        let axis = |start: i32, end: i32, extent: u32| {
            let (lo, hi) = support(start as u32, end as u32);
            (lo as i32, hi.min(extent.div_ceil(1 << level)) - lo)
        };
        let (x, width) = axis(region.x, region.right(), self.bounds.width);
        let (y, height) = axis(region.y, region.bottom(), self.bounds.height);
        CellRegion::new([x, y], [width, height])
    }
}

struct Buffers {
    guide: Resource,
    bank: Resource,
    response: Resource,
}

impl GpuRasterKernel for Pyramid {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), Error> {
        use Binding::{Read, Write};

        static CODE: OnceLock<Arc<str>> = OnceLock::new();
        let code = CODE.get_or_init(|| include_str!("dynamic_range/pyramid.wgsl").into());
        let source = inputs[0].resource;

        // Level zero evaluates the guide and remaps directly from RGB. The
        // coarsest level needs only a bank. Bind unused write slots separately
        // so neither entry point aliases a read with a write.
        let unused = fragment.resource(Storage::Buffer(16));
        let mut fine = Buffers {
            guide: source,
            bank: source,
            response: unused,
        };
        let luminance = AP1_TO_XYZ.row(1).as_vec3().extend(WIDTH_EV);

        let mut reconstruct = Vec::new();
        for (index, pair) in self.levels.windows(2).enumerate() {
            let (here, next) = (pair[0], pair[1]);
            let last = index + 2 == self.levels.len();
            let weight = (self.depth - index as f32).min(1.);
            let parameters = fragment.uniform(&[
                here.gaussian.packed(),
                next.gaussian.packed(),
                here.response.packed(),
                next.response.packed(),
                [index as u32, u32::from(last), weight.to_bits(), PLANES],
                luminance.to_array().map(f32::to_bits),
            ]);

            let mut buffer =
                |region: CellRegion, planes: u32, stride: u32| -> Result<Resource, Error> {
                    let elements = region
                        .width
                        .checked_mul(region.height)
                        .and_then(|n| n.checked_mul(planes))
                        .ok_or(Error::EvaluationLimit(
                            "dynamic range pyramid exceeds GPU addressing",
                        ))?;
                    let bytes = u64::from(elements) * u64::from(stride);
                    Ok(fragment.resource(Storage::Buffer(bytes)))
                };
            let coarse = Buffers {
                bank: buffer(next.gaussian, PLANES, 8)?,
                guide: if last {
                    unused
                } else {
                    buffer(next.gaussian, 1, 4)?
                },
                response: if last {
                    source
                } else {
                    buffer(next.response, 1, 8)?
                },
            };

            // One invocation shares a 7x7 footprint across four reduced cells.
            fragment.work.push(Work::Compute {
                code: code.clone(),
                entry: "downsample",
                sampling_work: 1,
                bindings: vec![
                    (0, parameters.clone()),
                    (1, Read(source)),
                    (2, Read(fine.guide)),
                    (3, Read(fine.bank)),
                    (4, Write(coarse.guide)),
                    (5, Write(coarse.bank)),
                ],
                groups: [
                    next.gaussian.width.div_ceil(32),
                    next.gaussian.height.div_ceil(16),
                    PLANES + u32::from(!last),
                ],
                initialize: None,
                unit_output: None,
            });
            reconstruct.push(Work::Compute {
                code: code.clone(),
                entry: "reconstruct",
                sampling_work: 1,
                bindings: vec![
                    (0, parameters),
                    (1, Read(source)),
                    (2, Read(fine.guide)),
                    (3, Read(fine.bank)),
                    (6, Read(coarse.bank)),
                    (7, Read(coarse.response)),
                    (8, Write(fine.response)),
                    (9, Write(if index == 0 { output.resource } else { unused })),
                ],
                groups: [
                    here.response.width.div_ceil(16),
                    here.response.height.div_ceil(8),
                    1,
                ],
                initialize: None,
                unit_output: None,
            });
            fine = coarse;
        }

        fragment.work.extend(reconstruct.into_iter().rev());
        fragment.initialize(output.resource);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evaluation::{self, CachePolicy, Context, Grid, Region, Source};

    #[test]
    fn support_uses_the_photographs_parity_even_at_extreme_origins() {
        let bounds = CellRegion::new([i32::MIN, 0], [i32::MAX as u32; 2]);
        let analysis = Analysis {
            bounds,
            depth: 1.,
            binding_bytes: 128 << 20,
        };
        // One even sample needs three parents and one odd sample needs two.
        // Each parent's reduction then needs two samples on either side.
        let point = CellRegion::new([bounds.x + 8, 9], [1; 2]);
        assert_eq!(
            analysis.pyramid(point).unwrap().input,
            CellRegion::new([bounds.x + 4, 6], [9, 7]),
        );
        let last = CellRegion::new([-2, i32::MAX - 1], [1; 2]);
        assert_eq!(
            analysis.pyramid(last).unwrap().input,
            CellRegion::new([-6, i32::MAX - 5], [5; 2]),
        );
        assert!(analysis.pyramid(CellRegion::new([-1, 0], [1; 2])).is_err());
    }

    #[test]
    fn native_preview_units_fit_both_the_expanded_photo_and_the_first_remap_bank() {
        let analysis = Analysis {
            bounds: [0, 0, 6000, 4000].into(),
            depth: MAX_DEPTH as f32,
            binding_bytes: 128 << 20,
        };
        let view = CellRegion::new([1000, 1000], [2560, 1600]);
        let tiling = Tiling {
            tile: [view.width, view.height],
        };
        let units = analysis
            .work_units(view, tiling)
            .unwrap()
            .collect::<Vec<_>>();
        let cells = |r: CellRegion| u64::from(r.width) * u64::from(r.height);
        assert!(cells(analysis.pyramid(view).unwrap().input) * 16 > analysis.binding_bytes);
        assert_eq!(units.iter().copied().map(cells).sum::<u64>(), cells(view));
        for unit in units {
            let pyramid = analysis.pyramid(unit).unwrap();
            assert!(cells(pyramid.input) * 16 <= analysis.binding_bytes);
            for level in &pyramid.levels[1..] {
                assert!(cells(level.gaussian) * 64 <= analysis.binding_bytes);
            }
        }
    }

    struct Photo {
        bounds: CellRegion,
        pitch: f64,
        pixel: fn(i32, i32) -> [f32; 3],
    }

    impl Source for Photo {
        fn domain(&self) -> Domain {
            Domain {
                bounds: Some(self.bounds),
                grid: Grid::axis_aligned([0.; 2], [self.pitch; 2]),
            }
        }

        fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
            assert!(self.bounds.contains_region(region));
            Ok((region.y..region.bottom())
                .flat_map(|y| {
                    (region.x..region.right()).map(move |x| {
                        let [r, g, b] = (self.pixel)(x - self.bounds.x, y - self.bounds.y);
                        [r, g, b, 0.]
                    })
                })
                .collect())
        }
    }

    fn renderer(
        bounds: CellRegion,
        pixel: fn(i32, i32) -> [f32; 3],
    ) -> impl Fn(CellRegion, f64, u64) -> Vec<[f32; 4]> {
        let (device, queue) = crate::gpu::test_device();
        let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
        move |area, pitch, binding_bytes| {
            let input = evaluation::source(Arc::new(Photo {
                bounds,
                pitch,
                pixel,
            }));
            let field = responses(input, binding_bytes).unwrap();
            let region = Region {
                bounds: area,
                grid: field.domain().grid,
            };
            let tiling = Tiling {
                tile: [area.width, area.height],
            };
            let request = context.request(field, region, tiling).unwrap();
            let mut pixels = Vec::new();
            context
                .read(
                    &queue,
                    &request,
                    || false,
                    |part, values| {
                        assert_eq!(part, area);
                        pixels.extend_from_slice(values);
                        Ok(())
                    },
                )
                .unwrap()
                .unwrap();
            assert!(pixels.iter().flatten().all(|v| v.is_finite()));
            pixels
        }
    }

    const BINDING: u64 = 128 << 20;

    fn curve(stops: f64) -> f64 {
        let t = stops.abs() / stops.hypot(5.);
        t * t * (3. - 2. * t)
    }

    #[test]
    fn flat_patches_follow_the_signed_ap1_luminance_toe_and_hdr_tails() {
        const COLORS: [[f32; 3]; 7] = [
            [-1.; 3],
            [0.; 3],
            [1. / 65536.; 3],
            [-0.5, 0.3, 0.1],
            [0.18; 3],
            [1.44; 3],
            [f32::MAX / 4.; 3],
        ];
        // Read the middle of each strip, beyond one band's four-cell support.
        let bounds = CellRegion::new([-7, 3], [9 * COLORS.len() as u32, 1]);
        let render = renderer(bounds, |x, _| COLORS[x as usize / 9]);
        let field = render(bounds, 64., BINDING);
        for (i, rgb) in COLORS.iter().enumerate() {
            let y = AP1_TO_XYZ
                .row(1)
                .dot(glam::Vec3::from(*rgb).as_dvec3())
                .max(0.);
            let stops = (y.max((y + 1. / 32768.) / 2.) / 0.18).log2();
            let offset = curve(stops);
            let expected = if stops < 0. {
                [offset, 0.]
            } else {
                [0., offset]
            };
            let pixel = field[9 * i + 4];
            for channel in 0..2 {
                // A bounded half-float remap can round by 2^-13 before
                // interpolation and scaling by the curve slope (< 0.25).
                assert!(
                    (f64::from(pixel[channel]) - expected[channel]).abs() < 4e-5,
                    "{rgb:?}: {pixel:?} vs {expected:?}"
                );
            }
        }
    }

    #[test]
    fn one_band_restores_local_contrast_with_constant_extension_at_real_edges() {
        let bounds = CellRegion::new([3, -9], [2, 1]);
        let render = renderer(bounds, |x, _| [0.18 * (-2.25 + 0.5 * x as f32).exp2(); 3]);
        let field = render(bounds, 64., BINDING);
        // Halfway between nodes the cubic weights are [-1, 9, 9, -1]/16.
        // The odd remap cancels for self, but not for the opposite pixel.
        let remap = |d: f64| d * (-0.5 * (d / 0.55).powi(2)).exp();
        let neighbour = (10. * remap(0.25) + 9. * remap(0.75) - remap(1.25)) / 16.;
        // The only parent sees weights [1+4+6, 4+1]/16 because it is centred at pixel 0.
        for (pixel, stops, weight) in [(field[0], -2.25, -5.), (field[1], -1.75, 11.)] {
            let slope = (curve(stops - 1e-5) - curve(stops + 1e-5)) / 2e-5;
            let expected = curve(stops) + weight / 16. * neighbour * slope;
            assert!(
                (f64::from(pixel[0]) - expected).abs() < 4e-5,
                "{pixel:?} vs {expected}"
            );
            assert_eq!(pixel[1], 0.);
        }
    }

    #[test]
    fn fractional_depth_blends_only_the_last_band_and_crops_keep_phase() {
        let bounds = CellRegion::new([-61, 13], [183, 115]);
        let render = renderer(bounds, |x, y| {
            let stops = 3. * (x as f32 * 0.12).sin() + 0.75 * (y as f32 * 0.31).cos();
            [0.18 * stops.exp2(); 3]
        });
        let pitch = 32. / 2f64.powf(0.25);
        let full = render(bounds, pitch, BINDING);
        let crop = CellRegion::new([-18, 30], [101, 73]);
        let cut = render(crop, pitch, BINDING);
        // The output fits this smaller binding, but its halo requires multiple units.
        assert!(cut == render(crop, pitch, 128 * 128 * 16));
        let shallow = render(crop, 32., BINDING);
        let deep = render(crop, 16., BINDING);
        let mut delta = 0_f32;
        for y in crop.y..crop.bottom() {
            for x in crop.x..crop.right() {
                let i = crop.index([x, y]);
                assert_eq!(cut[i], full[bounds.index([x, y])]);
                for c in 0..2 {
                    let band = deep[i][c] - shallow[i][c];
                    delta = delta.max(band.abs());
                    assert!((cut[i][c] - shallow[i][c] - 0.25 * band).abs() < 5e-7);
                }
            }
        }
        assert!(
            delta > 1e-3,
            "the additional scale must contribute: {delta}"
        );
    }
}
