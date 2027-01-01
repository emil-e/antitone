//! Gather the original site nearest each analysis cell centre, in the camera-light graph.

use crate::{
    Error,
    evaluation::{self, CellRegion, Context, Domain, Grid, Read, Region, Tiling, Value, value},
    geometry::{SourceRaster, cell_region},
    gpu::submission::Queue,
    photographic::camera::{SourceGeometry, coordinates},
};
use std::sync::Arc;

pub(super) fn read(
    context: &Context,
    queue: &Queue,
    light: Value,
    raster: SourceRaster,
    cancelled: impl Fn() -> bool,
) -> Result<Option<Box<[[f32; 3]]>>, Error> {
    let area = raster.region();
    let size = raster.size();
    let geometry = SourceGeometry::new([area.x, area.y, area.width, area.height], size)?;
    let bounds = CellRegion::new([0; 2], size);
    let grid = Grid::axis_aligned(
        [f64::from(area.x), f64::from(area.y)],
        [
            f64::from(area.width) / f64::from(size[0]),
            f64::from(area.height) / f64::from(size[1]),
        ],
    );
    let sites = Value::from_operation(
        Domain {
            bounds: Some(bounds),
            grid,
        },
        Some(light),
        Sites(geometry),
    );
    // Bound the footprint of each gather in original cells, even for large reductions.
    let tile = grid
        .pitch
        .map(|pitch| (crate::reconstruction::COALESCED_SPAN / pitch).max(1.) as u32);
    let query = context.request(sites, Region { bounds, grid }, Tiling { tile })?;
    let mut samples = vec![[0.; 3]; (size[0] * size[1]) as usize].into_boxed_slice();
    let completed = context.read(queue, &query, cancelled, |part, block| {
        for (row, pixels) in block.chunks_exact(part.width as usize).enumerate() {
            let at = bounds.index([part.x, part.y + row as i32]);
            for (dst, &[r, g, b, _]) in samples[at..].iter_mut().zip(pixels) {
                *dst = [r, g, b];
            }
        }
        Ok(())
    })?;
    Ok(completed.map(|_| samples))
}

struct Sites(SourceGeometry);

impl Sites {
    fn footprint(&self, output: CellRegion) -> Result<CellRegion, evaluation::Error> {
        let raster = self.0.raster();
        let [x, y] = raster.source_pixel([output.x as u32, output.y as u32])?;
        let [last_x, last_y] =
            raster.source_pixel([(output.right() - 1) as u32, (output.bottom() - 1) as u32])?;
        Ok(cell_region([x, y, last_x - x + 1, last_y - y + 1].into())?)
    }
}

impl evaluation::Operation for Sites {
    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, evaluation::Error> {
        Ok(vec![Read::new(0, self.footprint(output)?)])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _budget: Tiling,
    ) -> Result<Option<value::Calculation>, evaluation::Error> {
        let inputs = value::Calculation::references(inputs);
        let code = [
            coordinates::FUNCTIONS,
            r#"
fn analysis_site(cell: vec2i, at: vec2f, geometry: SourceCoordinates) -> vec4f {
    let index = u32(cell.y) * geometry.dimensions.x + u32(cell.x);
    return input_0(vec2i(source_pixel(geometry, index)));
}
"#,
        ]
        .join("\n");
        let operation = value::Operation::new(
            "original analysis site",
            self.0,
            code,
            "analysis_site",
            value::Access::Neighborhood,
        )
        .with_uniform(
            "SourceCoordinates",
            &coordinates::SourceCoordinates::new(Some(self.0)),
        );
        value::Calculation::new(
            domain,
            output,
            vec![inputs[0].request(self.footprint(output)?)?],
            operation,
        )
        .map(Some)
    }
}
