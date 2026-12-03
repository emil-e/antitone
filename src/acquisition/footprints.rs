//! Bounded repair windows on the acquired processing grid.

use super::{
    windows::{self, Window},
    *,
};
#[derive(Clone, Copy)]
pub struct WindowBudget {
    pub destination_tile: [u32; 2],
}
impl Default for WindowBudget {
    fn default() -> Self {
        Self {
            destination_tile: [512, 128],
        }
    }
}
impl WindowBudget {
    fn require(self) -> Result<(), Error> {
        if self.destination_tile.contains(&0) {
            return Err(Error::InvalidParameter(
                "invalid reconstruction window budget",
            ));
        }
        Ok(())
    }
}

impl Plan {
    /// Source changes are mapped into the actual acquired raster, including real-edge extension.
    pub fn affected_windows(
        &self,
        regions: impl IntoIterator<Item = SourceRegion>,
        budget: WindowBudget,
    ) -> Result<Vec<Window>, Error> {
        self.processing_frame()?.affected_windows(regions, budget)
    }

    /// A subwindow of the acquired processing grid, not of the extracted output grid.
    pub fn window_frame(&self, (origin, size): Window) -> Result<FrameRaster, Error> {
        let frame = self.processing_frame()?;
        if size.contains(&0)
            || (0..2).any(|i| origin[i] > frame.output[i] || size[i] > frame.output[i] - origin[i])
        {
            return Err(Error::InvalidParameter("window outside processing raster"));
        }
        frame.processing_region(origin.map(f64::from), size)
    }
}

impl FrameRaster {
    pub(crate) fn affected_windows(
        self,
        regions: impl IntoIterator<Item = SourceRegion>,
        budget: WindowBudget,
    ) -> Result<Vec<Window>, Error> {
        budget.require()?;
        let mut windows = Vec::new();
        for region in regions {
            windows.extend(self.source_windows(region, budget)?);
        }
        windows.sort_unstable();
        windows.dedup();
        Ok(windows)
    }

    fn source_windows(
        self,
        region: SourceRegion,
        budget: WindowBudget,
    ) -> Result<Vec<Window>, Error> {
        region.validate()?;
        let bounds = self.processing_bounds()?;
        let lo = [region.x.max(bounds.x), region.y.max(bounds.y)];
        let hi = [
            (region.x + region.width).min(bounds.x + bounds.width),
            (region.y + region.height).min(bounds.y + bounds.height),
        ];
        if (0..2).any(|i| lo[i] >= hi[i]) {
            return Ok(Vec::new());
        }
        Ok(windows::bounded_by(
            self.processing_window([lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]].into())?,
            budget.destination_tile,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::{Composition, FramePoint, SourcePoint};

    fn plan() -> Plan {
        let composition = Composition::new(
            [100, 80, 90, 60].into(),
            Default::default(),
            Default::default(),
        )
        .unwrap();
        let frame = FrameRaster {
            composition,
            min: FramePoint([-4., -4.]),
            max: FramePoint([8., 8.]),
            output: [12, 12],
        };
        Plan::new(Request {
            output: frame,

            sampling: Sampling::NeutralFootprints,
        })
        .unwrap()
    }

    #[test]
    fn damage_windows_preserve_the_acquired_grid_and_do_not_repeat_duplicate_support() {
        let padded = plan();
        let frame = padded.processing_frame().unwrap();
        let changed: SourceRegion = [100, 80, 1, 1].into();
        let windows = padded
            .affected_windows([changed, changed], Default::default())
            .unwrap();
        assert_eq!(windows.len(), 1);
        let region = padded.window_frame(([1, 2], [3, 4])).unwrap();
        assert_eq!(region.source_point([0.5, 1.5]), SourcePoint([97.5, 79.5]));
        assert_eq!(
            region.source_point([0.5, 1.5]),
            frame.source_point([1.5, 3.5])
        );
        assert!(
            padded
                .affected_windows([[180, 130, 1, 1].into()], Default::default())
                .unwrap()
                .is_empty()
        );
        assert!(padded.window_frame(([0, 0], [0, 1])).is_err());
    }

    #[test]
    fn empty_window_tiles_reject_instead_of_stalling_traversal() {
        for destination_tile in [[0, 8], [3, 0]] {
            assert!(
                plan()
                    .affected_windows([[100, 80, 1, 1].into()], WindowBudget { destination_tile })
                    .is_err()
            );
        }
    }
}
