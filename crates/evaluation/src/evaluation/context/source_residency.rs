//! Select optional source storage for a complete evaluation demand, before tiled execution.
use super::*;

#[cfg(test)]
mod tests;

impl Context {
    /// Lease one common input through execution, independently of optional retention.
    /// A narrow first request must not veto a later whole-image demand.
    pub(super) fn acquire_source<'a>(
        &self,
        queue: &antitone_gpu::submission::Queue,
        mut evaluations: impl Iterator<Item = &'a Demand> + Clone,
        retain: bool,
        cancelled: &dyn Fn() -> bool,
    ) -> Option<Image<ImageLayout>> {
        let mut sources = evaluations
            .clone()
            .flat_map(|evaluation| evaluation.image().ancestors())
            .filter(|value| value.source().is_some());
        let source = sources.next()?;
        // At most one full texture per run. Multiple independent sources
        // still use the ordinary bounded rectangle acquisition.
        if sources.any(|other| !other.same_definition(source)) {
            return None;
        }
        let scope = self.materializations();
        let upload = self.resident_source_texture(
            queue,
            source,
            |layout| {
                evaluations.any(|evaluation| {
                    let demand = Region {
                        bounds: evaluation.bounds(),
                        grid: evaluation.image().domain().grid,
                    };
                    admitted(layout, demand, self.source_texture_limit)
                        && needs_source(&scope, evaluation.image(), demand.bounds, layout)
                })
            },
            retain,
            cancelled,
        );
        match upload {
            Ok(texture) => texture,
            Err(Error::Cancelled) => None,
            Err(error) => {
                log::debug!(error = error.to_string().as_str(); "resident_source_unavailable");
                None
            }
        }
    }
}

fn admitted(source: ImageLayout, demand: Region, limit: u64) -> bool {
    // The projected demand is an upload heuristic, not a bound on declared reads.
    let grid = source.domain.grid;
    if !(32 << 20..=limit).contains(&source.bytes())
        || grid != Grid::axis_aligned(grid.origin, grid.pitch)
        || grid.pitch.iter().any(|&p| p <= 0. || !p.is_finite())
    {
        return false;
    }
    let Some(footprint) = clipped_footprint(demand, source.region, grid) else {
        return false;
    };
    let cells = u64::from(source.region.width) * u64::from(source.region.height);
    footprint >= cells.div_ceil(2)
}

fn clipped_footprint(demand: Region, source: CellRegion, grid: Grid) -> Option<u64> {
    let [x, y, width, height]: [u32; 4] = source.try_into().ok()?;
    let bounds = demand.bounds.validate().ok()?;
    let corners = [
        [bounds.x, bounds.y],
        [bounds.right(), bounds.y],
        [bounds.right(), bounds.bottom()],
        [bounds.x, bounds.bottom()],
    ]
    .map(|p| {
        let point = demand.grid.point(p.map(f64::from));
        std::array::from_fn::<_, 2, _>(|i| (point[i] - grid.origin[i]) / grid.pitch[i])
    });
    if corners.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let mut orientation = 0.;
    for i in 0..4 {
        let a = corners[i];
        let b = corners[(i + 1) % 4];
        let c = corners[(i + 2) % 4];
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross == 0. || (orientation != 0. && cross.signum() != orientation) {
            return None;
        }
        orientation = cross.signum();
    }

    let start = [x, y];
    let end = [x + width, y + height];
    let span = |axis| {
        let min = corners
            .iter()
            .map(|p| p[axis])
            .fold(f64::INFINITY, f64::min);
        let max = corners
            .iter()
            .map(|p| p[axis])
            .fold(f64::NEG_INFINITY, f64::max);
        // Keep the nearest real cell for constant boundary extension.
        let lo = min
            .floor()
            .clamp(f64::from(start[axis]), f64::from(end[axis] - 1)) as u32;
        let hi = max
            .ceil()
            .clamp(f64::from(start[axis] + 1), f64::from(end[axis])) as u32;
        u64::from(hi - lo)
    };
    Some(span(0) * span(1))
}

fn needs_source(
    scope: &Materializations,
    root: &Value,
    region: CellRegion,
    layout: ImageLayout,
) -> bool {
    // A cached value inside a fused expression does not supply that expression.
    // Stop only at the requested output, a reusable raster or a source.
    // Unavailable descriptions or a large probe can keep the ordinary plan.
    let mut pending = vec![(root, region)];
    for _ in 0..value::MAX_UNIT_VALUES {
        let Some((node, region)) = pending.pop() else {
            break;
        };
        let source = node.source().is_some();
        if source || node.same_capture(root) || node.reuse {
            match super::super::materialized::Stored::find(Some(scope), &[], node, region) {
                // Lease a matching texture before output reservations can evict it.
                Ok(Some(stored)) if source && stored.is_single_image(layout) => return true,
                Ok(Some(_)) | Err(_) => continue,
                Ok(None) if source => return true,
                Ok(None) => {}
            }
        }
        if let Ok(reads) = node.operation().reads(region) {
            pending.extend(reads.into_iter().rev().filter_map(|read| {
                let input = node.inputs().get(read.input)?;
                Some((input, read.region))
            }));
        }
    }
    false
}
