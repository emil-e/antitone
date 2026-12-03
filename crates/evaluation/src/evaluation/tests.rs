use super::CellRegion as Rect;
use super::*;

#[derive(Clone)]
pub(super) struct Authored {
    domain: Domain,
    pixels: Arc<Vec<[f32; 4]>>,
}

impl Source for Authored {
    fn domain(&self) -> Domain {
        self.domain
    }

    fn read(&self, rect: Rect) -> Result<Vec<[f32; 4]>, Error> {
        assert!(self.domain.finite().unwrap().contains_region(rect));
        let area = self.domain.finite().unwrap();
        Ok((rect.y..rect.bottom())
            .flat_map(|y| (rect.x..rect.right()).map(move |x| self.pixels[area.index([x, y])]))
            .collect())
    }
}

pub(super) fn fixture() -> Authored {
    let area = Rect {
        x: 11,
        y: 17,
        width: 81,
        height: 67,
    };
    let pixels = (0..area.height)
        .flat_map(|y| {
            (0..area.width).map(move |x| {
                [
                    x as f32 * 0.06 - 0.25,
                    y as f32 * 0.03,
                    ((x ^ y) % 13) as f32 * 0.2,
                    0.,
                ]
            })
        })
        .collect();
    Authored {
        domain: Domain {
            bounds: Some(area),
            grid: Grid::axis_aligned([0., 0.], [1., 1.]),
        },
        pixels: Arc::new(pixels),
    }
}

pub(super) fn make_plan(node: Value, tile: [u32; 2]) -> Plan {
    make_plan_with_policy(node, tile, Policy::Materialized)
}
pub(super) fn make_plan_with_policy(node: Value, tile: [u32; 2], policy: Policy) -> Plan {
    Plan::with_policy(
        node.clone(),
        node.domain().finite().unwrap(),
        Tiling { tile },
        policy,
    )
    .unwrap()
}
