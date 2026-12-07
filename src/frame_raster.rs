//! Destination raster footprints; resolution is separate from accepted composition.

use crate::{
    Error,
    coverage::Coverage,
    geometry::{Composition, FramePoint, SourcePoint, SourceRegion},
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameRaster {
    pub composition: Composition,
    pub min: FramePoint,
    pub max: FramePoint,
    pub output: [u32; 2],
}

#[cfg(feature = "gpu")]
impl From<FrameRaster> for crate::evaluation::Grid {
    fn from(frame: crate::frame_raster::FrameRaster) -> Self {
        let origin = frame.source_point([0.; 2]).0;
        let axes = [[1., 0.], [0., 1.]].map(|point| {
            let next = frame.source_point(point).0;
            std::array::from_fn(|i| next[i] - origin[i])
        });
        Self {
            origin,
            axes,
            pitch: frame.cell_pitch(),
            coverage: 0,
        }
    }
}

impl FrameRaster {
    pub fn new(
        composition: Composition,
        min: FramePoint,
        max: FramePoint,
        output: [u32; 2],
    ) -> Result<Self, Error> {
        let size = composition.size();
        if output.contains(&0)
            || (0..2).any(|i| {
                !min.0[i].is_finite()
                    || !max.0[i].is_finite()
                    || min.0[i] < 0.
                    || max.0[i] > f64::from(size[i])
                    || min.0[i] >= max.0[i]
            })
        {
            return Err(Error::InvalidParameter("invalid frame raster"));
        }
        let raster = Self {
            composition,
            min,
            max,
            output,
        };
        raster.bounds()?;
        Ok(raster)
    }

    pub fn full(composition: Composition) -> Result<Self, Error> {
        Self::new(
            composition,
            FramePoint([0., 0.]),
            FramePoint(composition.size().map(f64::from)),
            composition.size(),
        )
    }

    /// A window on this grid, including processing cells beyond the accepted composition.
    #[cfg(all(feature = "gpu", feature = "render"))]
    pub(crate) fn processing_region(
        self,
        origin: [f64; 2],
        output: [u32; 2],
    ) -> Result<Self, Error> {
        if output.contains(&0) {
            return Err(Error::InvalidParameter("invalid frame raster"));
        }
        let point = |offset: [f64; 2]| {
            FramePoint(std::array::from_fn(|i| {
                self.min.0[i]
                    + offset[i] * (self.max.0[i] - self.min.0[i]) / f64::from(self.output[i])
            }))
        };
        let raster = Self {
            composition: self.composition,
            min: point(origin),
            max: point(std::array::from_fn(|i| origin[i] + f64::from(output[i]))),
            output,
        };
        raster.processing_bounds()?;
        Ok(raster)
    }

    #[cfg(feature = "gpu")]
    pub(crate) fn cell_pitch(self) -> [f64; 2] {
        // Composition is rigid; subtracting transformed source points can round
        // an integral support ratio up by another cell.
        std::array::from_fn(|i| (self.max.0[i] - self.min.0[i]) / f64::from(self.output[i]))
    }

    pub fn source_point(self, point: [f64; 2]) -> SourcePoint {
        self.composition
            .frame_to_source(FramePoint(std::array::from_fn(|i| {
                self.min.0[i]
                    + point[i] * (self.max.0[i] - self.min.0[i]) / f64::from(self.output[i])
            })))
    }

    pub fn footprint(self, pixel: [u32; 2]) -> Result<Coverage, Error> {
        if (0..2).any(|i| pixel[i] >= self.output[i]) {
            return Err(Error::InvalidParameter("pixel outside frame raster"));
        }
        let [x, y] = pixel.map(f64::from);
        Coverage::new(
            [[x, y], [x + 1., y], [x + 1., y + 1.], [x, y + 1.]].map(|p| self.source_point(p)),
        )
    }

    pub fn bounds(self) -> Result<SourceRegion, Error> {
        self.composition
            .coverage(self.min, self.max)?
            .bounds(self.composition.area())
    }

    pub(crate) fn processing_bounds(self) -> Result<SourceRegion, Error> {
        self.composition
            .coverage(self.min, self.max)?
            .clipped_bounds(self.composition.area())
    }

    /// Source coordinates relative to the iteration bounds, per destination pixel edge.
    pub fn affine(self) -> Result<[[f32; 2]; 3], Error> {
        self.affine_in(self.bounds()?)
    }

    pub(crate) fn affine_in(self, bounds: SourceRegion) -> Result<[[f32; 2]; 3], Error> {
        let origin = self.source_point([0., 0.]).0;
        let x = self.source_point([1., 0.]).0;
        let y = self.source_point([0., 1.]).0;
        Ok([
            [
                origin[0] - f64::from(bounds.x),
                origin[1] - f64::from(bounds.y),
            ]
            .map(|v| v as f32),
            std::array::from_fn(|i| (x[i] - origin[i]) as f32),
            std::array::from_fn(|i| (y[i] - origin[i]) as f32),
        ])
    }
}

#[cfg(all(test, feature = "gpu"))]
mod tests {
    use super::*;
    use crate::evaluation::Grid;

    #[test]
    fn output_grid_carries_oriented_source_coordinates_and_declared_pitch() {
        use crate::geometry::{Orientation, QuarterTurns};
        let composition = Composition::new(
            [11, 17, 9, 7].into(),
            Default::default(),
            Orientation {
                turns: QuarterTurns::One,
                ..Default::default()
            },
        )
        .unwrap();
        let frame = FrameRaster::new(
            composition,
            FramePoint([1., 2.]),
            FramePoint([6., 8.]),
            [5, 3],
        )
        .unwrap();
        let grid = Grid::from(frame);
        assert_eq!(grid.origin, [13., 23.]);
        assert_eq!(grid.axes, [[0., -1.], [2., 0.]]);
        assert_eq!(grid.pitch, [1., 2.]);
        assert_eq!(grid.point([1.5, 1.5]), [16., 21.5]);
    }
}
