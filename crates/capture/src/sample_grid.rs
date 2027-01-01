use crate::Error;
use antitone_raw::Rect;

/// Integer camera sample selection at the centres of a regular grid over a source rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SampleGrid {
    region: Rect,
    size: [u32; 2],
}

impl SampleGrid {
    pub fn new(region: Rect, size: [u32; 2]) -> Result<Self, Error> {
        region.validate()?;
        if size.contains(&0) {
            return Err(Error::InvalidParameter("empty raster grid"));
        }
        Ok(Self { region, size })
    }

    pub fn region(self) -> Rect {
        self.region
    }

    pub fn size(self) -> [u32; 2] {
        self.size
    }

    /// Selects an original integer source pixel, without floating-point rounding.
    pub fn source_pixel(self, pixel: [u32; 2]) -> Result<[u32; 2], Error> {
        if pixel[0] >= self.size[0] || pixel[1] >= self.size[1] {
            return Err(Error::InvalidParameter("pixel outside raster grid"));
        }
        let origin = [self.region.x, self.region.y];
        let extent = [self.region.width, self.region.height];
        Ok(std::array::from_fn(|axis| {
            // Decompose the product so even full u32 dimensions cannot overflow u64.
            let product = u64::from(pixel[axis]) * u64::from(extent[axis]);
            let size = u64::from(self.size[axis]);
            origin[axis]
                + (product / size + (2 * (product % size) + u64::from(extent[axis])) / (2 * size))
                    as u32
        }))
    }
}
