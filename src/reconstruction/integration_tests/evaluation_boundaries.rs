use crate::evaluation::{CellRegion as Rect, Domain, Error, Grid, Source, source};
use crate::photographic::test_support::{block_readback, pixel_comparison::max_error};
use glam::DVec3;
use std::sync::Arc;

pub(crate) fn reduced(domain: Domain, size: [u32; 2]) -> Domain {
    let area = domain.finite().unwrap();
    Domain {
        bounds: Some(crate::evaluation::CellRegion::new([0, 0], size)),
        grid: Grid::axis_aligned(
            domain.point([f64::from(area.x), f64::from(area.y)]),
            [
                f64::from(area.width) * domain.grid.pitch[0] / f64::from(size[0]),
                f64::from(area.height) * domain.grid.pitch[1] / f64::from(size[1]),
            ],
        ),
    }
}

pub(crate) fn reconstruct_scalar(values: &[DVec3], input: Domain, output: Domain) -> Vec<DVec3> {
    let area = output.finite().unwrap();
    (area.y..area.bottom())
        .flat_map(|y| {
            (area.x..area.right()).map(move |x| {
                let lo = output.point([f64::from(x), f64::from(y)]);
                let hi = output.point([f64::from(x + 1), f64::from(y + 1)]);
                let mut sum = DVec3::ZERO;
                let mut mass = 0.;
                for sy in input.finite().unwrap().y..input.finite().unwrap().bottom() {
                    for sx in input.finite().unwrap().x..input.finite().unwrap().right() {
                        let a = input.point([f64::from(sx), f64::from(sy)]);
                        let b = input.point([f64::from(sx + 1), f64::from(sy + 1)]);
                        let w = (hi[0].min(b[0]) - lo[0].max(a[0])).max(0.)
                            * (hi[1].min(b[1]) - lo[1].max(a[1])).max(0.);
                        sum += values[input.finite().unwrap().index([sx, sy])] * w;
                        mass += w;
                    }
                }
                sum / mass
            })
        })
        .collect()
}

#[test]
fn reconstruction_uses_actual_constant_edges_and_handles_nonunit_near_integer_grids() {
    #[derive(Clone)]
    struct Constant(Domain);

    impl Source for Constant {
        fn domain(&self) -> Domain {
            self.0
        }

        fn read(&self, r: Rect) -> Result<Vec<[f32; 4]>, Error> {
            assert!(self.0.contains_region(r));
            Ok(vec![[1., -0.25, 3., 0.]; (r.width * r.height) as usize])
        }
    }
    let (_, queue, renderer) = crate::photographic::test_support::render_context();
    for (origin, pitch) in [([0., 0.], [1., 1.]), ([11.1, 17.3], [0.3, 0.7])] {
        let source_domain = Domain {
            bounds: Some([0, 0, 7, 5].into()),
            grid: Grid::axis_aligned(origin, pitch),
        };
        for offset in [-20., -0.5, 0., 6.5, 20.] {
            let output = Domain {
                bounds: Some([0, 0, 7, 5].into()),
                grid: Grid::axis_aligned(
                    [origin[0] + offset * pitch[0], origin[1] - 0.5 * pitch[1]],
                    pitch,
                ),
            };
            let root = crate::reconstruction::reconstruct(
                source(Arc::new(Constant(source_domain))),
                output,
            )
            .unwrap();
            let actual = block_readback::read(
                renderer.evaluation(),
                &queue,
                root,
                output.finite().unwrap(),
                [3, 2],
            );
            let expected = vec![glam::DVec3::new(1., -0.25, 3.); 35];
            assert!(
                max_error(&expected, &actual) < 1e-6,
                "offset={offset} pitch={pitch:?}"
            );
        }
    }
}

#[test]
fn conservative_reconstruction_demand_preserves_nonconstant_nonunit_grid_samples() {
    struct Grid(Domain);

    impl Source for Grid {
        fn domain(&self) -> Domain {
            self.0
        }

        fn read(&self, region: Rect) -> Result<Vec<[f32; 4]>, Error> {
            assert!(self.0.contains_region(region));
            Ok((region.y..region.bottom())
                .flat_map(|y| {
                    (region.x..region.right()).map(move |x| {
                        [
                            (x % 7) as f32 * 0.3 - 0.2,
                            (y % 5) as f32 * 0.4,
                            (x + y) as f32 * 0.02,
                            0.,
                        ]
                    })
                })
                .collect())
        }
    }
    let (_, queue, renderer) = crate::photographic::test_support::render_context();
    let domain = Domain {
        bounds: Some([11, 17, 17, 13].into()),
        grid: crate::evaluation::Grid::axis_aligned([11.1, 17.3], [0.3, 0.7]),
    };
    let data = Grid(domain);
    let samples = data
        .read(domain.finite().unwrap())
        .unwrap()
        .iter()
        .map(|p| glam::DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64))
        .collect::<Vec<_>>();
    for shift in [-1e-12, 0., 1e-12] {
        let mut output = reduced(domain, [11, 9]);
        output.grid.origin[0] += shift;
        output.grid.origin[1] += shift;
        let expected = reconstruct_scalar(&samples, domain, output);
        let root =
            crate::reconstruction::reconstruct(source(Arc::new(Grid(domain))), output).unwrap();
        let actual = block_readback::read(
            renderer.evaluation(),
            &queue,
            root,
            output.finite().unwrap(),
            [4, 3],
        );
        assert!(
            max_error(&expected, &actual) < 2e-5,
            "near-integer shift {shift}"
        );
    }
}
