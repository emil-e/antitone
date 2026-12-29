//! Frank Markesteijn's directional reconstruction, evaluated on the active grid.

use std::sync::{Arc, OnceLock};

use antitone_raw::capture::{Colour, ColourFilterArray, Filter};
use glam::{DMat3, DVec3};

use crate::evaluation::{
    Binding::{self, Read, Write},
    Error, Fragment, PlannedImage, Storage, Work,
    value::GpuRasterKernel,
};

// Each reconstruction goes green → solitary → opposite → block. The largest
// raw reach per pass is 7, 10, 13 sites (diagonals); the axial candidates
// reach 7, 9, 12. Selection adds 1 + 1 + 2. Keep the three-site edge
// initialization outside even the outermost contributing stencil.
pub(super) const SUPPORT: u32 = 13 + 4 + 3;

#[derive(Clone)]
pub(super) struct XTrans {
    phase: [u32; 2],
    balance: [f32; 3],
    xyz: DMat3,
}

// Origin at an isolated green with blue to its right. The green geometry
// repeats every three sites; the red/blue assignment needs all six.
const CFA: [[u32; 6]; 6] = {
    const R: u32 = 0;
    const G: u32 = 1;
    const B: u32 = 2;
    [
        [G, B, R, G, R, B],
        [R, G, G, B, G, G],
        [B, G, G, R, G, G],
        [G, R, B, G, B, R],
        [B, G, G, R, G, G],
        [R, G, G, B, G, G],
    ]
};

impl XTrans {
    pub(super) fn new(
        pattern: &ColourFilterArray,
        active_origin: [u32; 2],
        colour: &Colour,
    ) -> Result<Self, Error> {
        if pattern.period() != 6 {
            return Err(Error::InvalidParameter("X-Trans requires a 6×6 repeat"));
        }
        let [x, y] = active_origin;
        let cells = std::array::from_fn(|i| pattern.at(x + i as u32 % 6, y + i as u32 / 6));
        Self::from_active_repeat(cells, colour)
    }

    fn from_active_repeat(cells: [Filter; 36], colour: &Colour) -> Result<Self, Error> {
        let matches = |shift: &usize| {
            cells.iter().enumerate().all(|(i, &cell)| {
                let x = (i % 6 + shift % 6) % 6;
                let y = (i / 6 + shift / 6) % 6;
                cell == [Filter::Red, Filter::Green, Filter::Blue][CFA[y][x] as usize]
            })
        };
        let Some(shift) = (0..36).find(matches) else {
            return Err(Error::InvalidParameter("unsupported X-Trans layout"));
        };
        let phase = [(shift % 6) as u32, (shift / 6) as u32];

        // A fixed comparison space, independent of the photographic WB.
        // Match the scale of highlight-preserving development without clipping.
        let gains = DVec3::from_array(colour.capture_balance().unwrap_or([1.; 3]));
        let balance = (gains / gains.max_element()).as_vec3().to_array();
        let srgb = match colour {
            Colour::Matrix { to_linear_srgb, .. } => *to_linear_srgb,
            #[cfg(feature = "dng-sdk")]
            Colour::Profile(_) => DMat3::IDENTITY,
        };
        let xyz_srgb = DMat3::from_cols(
            DVec3::new(0.4124564, 0.2126729, 0.0193339),
            DVec3::new(0.3575761, 0.7151522, 0.1191920),
            DVec3::new(0.1804375, 0.0721750, 0.9503041),
        );
        let xyz = DMat3::from_diagonal((xyz_srgb * DVec3::ONE).recip()) * xyz_srgb * srgb;
        if !xyz.as_mat3().is_finite() || balance.iter().any(|g| !g.is_normal() || *g <= 0.) {
            return Err(Error::InvalidParameter(
                "invalid X-Trans colour calibration",
            ));
        }
        Ok(Self {
            phase,
            balance,
            xyz,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Parameters {
    size: [u32; 2],
    offset: [u32; 2],
    output_size: [u32; 2],
    phase: [u32; 2],
    balance: [f32; 4],
    xyz: [[f32; 4]; 3],
    rows: [u32; 8],
}

impl GpuRasterKernel for XTrans {
    fn lower(
        &self,
        fragment: &mut Fragment,
        inputs: &[PlannedImage],
        output: PlannedImage,
    ) -> Result<(), Error> {
        let [input] = inputs else {
            return Err(Error::InvalidParameter(
                "X-Trans expects one calibrated mosaic",
            ));
        };
        let src = input.region;
        let dst = output.region;
        let sites = src
            .width
            .checked_mul(src.height)
            .ok_or(Error::EvaluationLimit(
                "X-Trans scratch exceeds shader indexing",
            ))?;
        let size = [src.width, src.height];
        let output_size = [dst.width, dst.height];
        let mut rows = [0; 8];
        for (row, cells) in rows.iter_mut().zip(CFA) {
            *row = cells.into_iter().rev().fold(0, |row, c| (row << 2) | c);
        }
        let [r, g, b] = self.balance;
        let args = fragment.uniform(&Parameters {
            size,
            offset: [(dst.x - src.x) as u32, (dst.y - src.y) as u32],
            output_size,
            phase: [
                (src.x as u32 + self.phase[0]) % 6,
                (src.y as u32 + self.phase[1]) % 6,
            ],
            balance: [r, g, b, 0.],
            xyz: std::array::from_fn(|i| self.xyz.row(i).as_vec3().extend(0.).to_array()),
            rows,
        });
        // Four directions travel together in each vector. Only the first and
        // last estimates compete, so the intermediate refinement can be reused.
        let [initial, refined, lab, first_metric, last_metric, votes] = [48, 48, 48, 16, 16, 8]
            .map(|stride| fragment.resource(Storage::Buffer(u64::from(sites) * stride)));
        static SHADER: OnceLock<Arc<str>> = OnceLock::new();
        let code = SHADER.get_or_init(|| include_str!("xtrans.wgsl").into());
        let mut pass = |entry, [w, h]: [u32; 2], resources: &[(u32, Binding)]| {
            let mut bindings = vec![(0, args.clone())];
            bindings.extend_from_slice(resources);
            fragment.work.push(Work::Compute {
                code: code.clone(),
                entry,
                bindings,
                groups: [w.div_ceil(16), h.div_ceil(16), 1],
                initialize: None,
                sampling_work: 1,
                unit_output: None,
            });
        };
        let raw = (1, Read(input.resource));
        let current = (2, Write(refined));
        let saved = (3, Write(initial));
        pass("seed", size, &[raw.clone(), current.clone()]);
        for i in 0..3 {
            if i != 0 {
                pass("refine_green", size, &[raw.clone(), current.clone()]);
            }
            pass("solitary", size, std::slice::from_ref(&current));
            pass("opposite", size, &[raw.clone(), current.clone()]);
            pass("block", size, std::slice::from_ref(&current));
            if i == 0 {
                pass("preserve", size, &[current.clone(), saved.clone()]);
            }
        }
        for (candidates, metric) in [(initial, first_metric), (refined, last_metric)] {
            pass("to_lab", size, &[(2, Write(candidates)), (4, Write(lab))]);
            pass("derivatives", size, &[(4, Write(lab)), (5, Write(metric))]);
        }
        pass(
            "homogeneity",
            size,
            &[
                (5, Write(first_metric)),
                (6, Read(last_metric)),
                (7, Write(votes)),
            ],
        );
        pass(
            "finish",
            output_size,
            &[
                raw,
                current,
                saved,
                (7, Write(votes)),
                (8, Write(output.resource)),
            ],
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::evaluation::{
        CachePolicy, CellRegion, Context, Domain, Grid, Operation, Read, Region, Source, Tiling,
        Value, source, value,
    };

    const PATTERN: &[u8; 36] = b"RBGBRGGGRGGBGGBGGRBRGRBGGGBGGRGGRGGB";

    struct Mosaic(fn(i32, i32) -> f32);

    fn site(x: i32, y: i32) -> (usize, f32) {
        let channel = match PATTERN[(y % 6 * 6 + x % 6) as usize] {
            b'R' => 0,
            b'B' => 2,
            _ => 1,
        };
        // Vertical colour stripes above, aperiodic two-dimensional detail below.
        let light = if y < 72 {
            [0.75, 0.4, blue(x)][channel]
        } else {
            crate::photographic::test_inputs::noise(x, y)
        };
        (channel, light)
    }

    fn blue(x: i32) -> f32 {
        1. + 0.25 * (std::f32::consts::TAU * x as f32 / 8.).sin()
    }

    impl Source for Mosaic {
        fn domain(&self) -> Domain {
            mosaic_domain()
        }

        fn read(&self, area: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
            Ok((area.y..area.bottom())
                .flat_map(|y| {
                    (area.x..area.right()).map(move |x| {
                        let light = (self.0)(x, y);
                        [light, light - 1., 0., 0.]
                    })
                })
                .collect())
        }
    }

    impl Operation for XTrans {
        fn access(&self) -> value::Access {
            value::Access::Neighborhood
        }

        fn reads(&self, area: CellRegion) -> Result<Vec<Read>, Error> {
            Ok(vec![Read::new(
                0,
                area.expanded([SUPPORT; 2], mosaic_domain().bounds)?,
            )])
        }

        fn calculation(
            self: Arc<Self>,
            inputs: &[Value],
            domain: Domain,
            output: CellRegion,
            _: Tiling,
        ) -> Result<Option<value::Calculation>, Error> {
            let sites = inputs[0].request(self.reads(output)?[0].region)?;
            value::Calculation::new(
                domain,
                output,
                vec![value::Calculation::input(sites)],
                value::Operation::gpu_raster((*self).clone()),
            )
            .map(Some)
        }
    }

    fn mosaic_domain() -> Domain {
        Domain {
            bounds: Some(CellRegion::new([0, 0], [131, 123])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn image(mosaic: Mosaic) -> Value {
        let cells = PATTERN.map(|c| match c {
            b'R' => Filter::Red,
            b'B' => Filter::Blue,
            _ => Filter::Green,
        });
        let colour = Colour::Matrix {
            to_linear_srgb: DMat3::IDENTITY,
            as_shot: Some([2., 1., 1.75]),
            daylight: None,
        };
        let kernel = XTrans::from_active_repeat(cells, &colour).unwrap();
        Value::from_operation(mosaic.domain(), [source(Arc::new(mosaic))], kernel)
    }

    #[test]
    fn black_and_signed_shadow_fields_preserve_all_three_channels() {
        for mosaic in [
            Mosaic(|_, _| 0.),
            Mosaic(|_, _| -1. / 4096.),
            Mosaic(|_, _| 1. / 262144.),
        ] {
            let expected = (mosaic.0)(0, 0);
            let root = image(mosaic);
            let pixels = read(&root, root.domain().finite().unwrap());
            for (i, p) in pixels.iter().enumerate() {
                assert!(
                    p[..3]
                        .iter()
                        .all(|v| (*v - expected).abs() <= expected.abs() * 1e-6),
                    "site {i}: {p:?}, expected {expected}"
                );
            }
        }
    }

    fn read(root: &Value, bounds: CellRegion) -> Vec<[f32; 4]> {
        let domain = root.domain();
        let (device, queue) = crate::gpu::test_device();
        let context = Context::new(&device, CachePolicy::default());
        let region = Region {
            bounds,
            grid: domain.grid,
        };
        let query = context
            .request(root.clone(), region, Tiling { tile: [160; 2] })
            .unwrap()
            .without_retention();
        let mut pixels = vec![[f32::NAN; 4]; (bounds.width * bounds.height) as usize];
        context
            .read(
                &queue,
                &query,
                || false,
                |part, block| {
                    for (y, row) in
                        (part.y..part.bottom()).zip(block.chunks_exact(part.width as usize))
                    {
                        let start = bounds.index([part.x, y]);
                        pixels[start..start + row.len()].copy_from_slice(row);
                    }
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        pixels
    }

    #[test]
    fn shifted_partition_preserves_sites_and_independent_blue_stripes() {
        let root = image(Mosaic(|x, y| site(x, y).1));
        let bounds = root.domain().finite().unwrap();
        let whole = read(&root, bounds);
        let cut = CellRegion::new([35, 29], [63, 69]);
        let tile = read(&root, cut);
        for y in cut.y..cut.bottom() {
            for x in cut.x..cut.right() {
                let rgb = tile[cut.index([x, y])];
                assert_eq!(rgb, whole[bounds.index([x, y])], "partition at {x},{y}");
                let (channel, light) = site(x, y);
                assert_eq!([rgb[channel], rgb[3]], [light, light - 1.]);
                // A vertical candidate sees constant colour along each stripe,
                // even at a blue peak above sensor white.
                if y < 52 {
                    assert!((rgb[2] - blue(x)).abs() < 1e-5, "blue at {x},{y}: {rgb:?}");
                }
            }
        }
    }
}
