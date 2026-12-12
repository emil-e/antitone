//! Bridge bounded producer tiles to an ordered stream of complete file scanlines.
use super::{ImageSize, Result, Samples};
use crate::{Error, export_timing::timed};

pub(crate) struct Scanlines<'a> {
    size: ImageSize,
    next_band: &'a mut dyn FnMut() -> Result<Samples>,
    band: Option<Samples>,
    offset: usize,
    remaining: usize,
}

impl<'a> Scanlines<'a> {
    pub(crate) fn new(size: ImageSize, next_band: &'a mut dyn FnMut() -> Result<Samples>) -> Self {
        Self {
            size,
            next_band,
            band: None,
            offset: 0,
            remaining: size.height as usize,
        }
    }

    pub(crate) fn row<T: Sample>(&mut self) -> Result<&[[T; 3]]> {
        if self.remaining == 0 {
            return Err(Error::InvalidParameter(
                "requested a scanline past the image",
            ));
        }
        let width = self.size.width as usize;
        if self
            .band
            .as_ref()
            .is_none_or(|band| self.offset == band.len())
        {
            self.band = None;
            let band = (self.next_band)()?;
            if band.len() == 0
                || !band.len().is_multiple_of(width)
                || band.len() / width > self.remaining
            {
                return Err(Error::InvalidParameter("invalid export band length"));
            }
            self.band = Some(band);
            self.offset = 0;
        }
        let pixels = T::pixels(self.band.as_ref().expect("scanline band"))?;
        let row = &pixels[self.offset..self.offset + width];
        self.offset += width;
        self.remaining -= 1;
        Ok(row)
    }
}

pub(crate) trait Sample: Copy {
    fn pixels(samples: &Samples) -> Result<&[[Self; 3]]>;
}

macro_rules! sample {
    ($type:ty, $variant:ident) => {
        impl Sample for $type {
            fn pixels(samples: &Samples) -> Result<&[[Self; 3]]> {
                match samples {
                    Samples::$variant(pixels) => Ok(pixels),
                    _ => Err(Error::InvalidParameter(
                        "samples do not match the file encoding",
                    )),
                }
            }
        }
    };
}
sample!(u8, Rgb8);
sample!(u16, Rgb16);
sample!(half::f16, F16);
sample!(f32, F32);

#[derive(Clone, Copy)]
pub(crate) enum BlockOrder {
    RowMajor,
    #[cfg(any(test, all(feature = "gpu", feature = "raw")))]
    Spatial2x2,
}

const MAX_BAND_BYTES: u64 = (1 << 30) / 3;

impl BlockOrder {
    /// Allow any of the output sample layouts without making render tiling depend on one.
    #[cfg(any(test, all(feature = "gpu", feature = "raw")))]
    pub(crate) fn max_tile_height(self, width: u32) -> u32 {
        let widest_row = u64::from(width) * size_of::<[f32; 3]>() as u64;
        (MAX_BAND_BYTES / (widest_row * u64::from(self.group_side()))) as u32
    }

    fn group_side(self) -> u32 {
        match self {
            Self::RowMajor => 1,
            #[cfg(any(test, all(feature = "gpu", feature = "raw")))]
            Self::Spatial2x2 => 2,
        }
    }
}

pub(crate) fn ordered_blocks(
    size: ImageSize,
    (order, block): (BlockOrder, [u32; 2]),
) -> impl Iterator<Item = ([u32; 2], [u32; 2])> {
    let group = block.map(|side| side * order.group_side());
    (0..size.height)
        .step_by(group[1] as usize)
        .flat_map(move |gy| {
            (0..size.width)
                .step_by(group[0] as usize)
                .flat_map(move |gx| {
                    (gy..(gy + group[1]).min(size.height))
                        .step_by(block[1] as usize)
                        .flat_map(move |y| {
                            (gx..(gx + group[0]).min(size.width))
                                .step_by(block[0] as usize)
                                .map(move |x| {
                                    (
                                        [x, y],
                                        [
                                            block[0].min(size.width - x),
                                            block[1].min(size.height - y),
                                        ],
                                    )
                                })
                        })
                })
        })
}

pub(crate) fn tile_bands(
    size: ImageSize,
    layout: (BlockOrder, [u32; 2]),
    mut block: impl FnMut([u32; 2], [u32; 2]) -> Result<Samples>,
) -> impl FnMut() -> Result<Samples> {
    let mut top = 0;
    let band_height = layout.1[1] * layout.0.group_side();
    move || {
        let height = band_height.min(size.height - top);
        let band = ImageSize {
            width: size.width,
            height,
        };
        let mut tiles = ordered_blocks(band, layout);
        let mut read = |[x, y]: [u32; 2], extent| block([x, y + top], extent);
        let (origin, extent) = tiles.next().expect("nonempty scanline demand");
        let first = read(origin, extent)?;
        let count = u64::from(band.width) * u64::from(band.height);
        if count * first.bytes_per_pixel() > MAX_BAND_BYTES {
            return Err(Error::Export(
                "scanline band exceeds the export workspace budget".into(),
            ));
        }
        let mut pixels = timed!(FrameAllocation, first.zeroed_like(count as usize));
        timed!(FormatPack, pixels.place(band.width, origin, extent, &first))?;
        drop(first);
        for (origin, extent) in tiles {
            let tile = read(origin, extent)?;
            timed!(FormatPack, pixels.place(band.width, origin, extent, &tile))?;
        }
        top += height;
        Ok(pixels)
    }
}

impl Samples {
    fn len(&self) -> usize {
        match self {
            Self::Rgb8(pixels) => pixels.len(),
            Self::Rgb16(pixels) => pixels.len(),
            Self::F16(pixels) => pixels.len(),
            Self::F32(pixels) => pixels.len(),
        }
    }

    fn bytes_per_pixel(&self) -> u64 {
        match self {
            Self::Rgb8(_) => 3,
            Self::Rgb16(_) | Self::F16(_) => 6,
            Self::F32(_) => 12,
        }
    }

    fn zeroed_like(&self, len: usize) -> Self {
        match self {
            Self::Rgb8(_) => Self::Rgb8(vec![[0; 3]; len]),
            Self::Rgb16(_) => Self::Rgb16(vec![[0; 3]; len]),
            Self::F16(_) => Self::F16(vec![[half::f16::ZERO; 3]; len]),
            Self::F32(_) => Self::F32(vec![[0.; 3]; len]),
        }
    }

    fn place(&mut self, width: u32, origin: [u32; 2], extent: [u32; 2], tile: &Self) -> Result<()> {
        if tile.len() != extent[0] as usize * extent[1] as usize {
            return Err(Error::InvalidParameter("invalid export tile length"));
        }
        fn place<T: Sample>(
            band: &mut [[T; 3]],
            width: usize,
            [x, y]: [u32; 2],
            columns: usize,
            tile: &Samples,
        ) -> Result<()> {
            for (row, samples) in T::pixels(tile)?.chunks_exact(columns).enumerate() {
                let start = (y as usize + row) * width + x as usize;
                band[start..start + columns].copy_from_slice(samples);
            }
            Ok(())
        }
        let width = width as usize;
        let columns = extent[0] as usize;
        match self {
            Self::Rgb8(pixels) => place(pixels, width, origin, columns, tile),
            Self::Rgb16(pixels) => place(pixels, width, origin, columns, tile),
            Self::F16(pixels) => place(pixels, width, origin, columns, tile),
            Self::F32(pixels) => place(pixels, width, origin, columns, tile),
        }
    }
}
