//! Bridge bounded producer tiles to an ordered stream of complete file scanlines.
use super::{FloatPrecision, ImageSize, Layout, MAX_WORKSPACE, Result, Samples};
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

pub(crate) struct Block {
    pub origin: [u32; 2],
    pub extent: [u32; 2],
    pub samples: Samples,
}

impl Layout {
    pub(crate) fn max_rows(self, width: u32) -> Result<u32> {
        let bytes = match self {
            Self::Rgb8 => size_of::<[u8; 3]>(),
            Self::Rgb16 | Self::Float(FloatPrecision::Half) => size_of::<[u16; 3]>(),
            Self::Float(FloatPrecision::Full) => size_of::<[f32; 3]>(),
        };
        let row = u64::from(width) * bytes as u64;
        let rows = (MAX_WORKSPACE / 3).checked_div(row).unwrap_or_default();
        if rows == 0 {
            return Err(Error::Export(
                "image is too wide for a bounded scanline band".into(),
            ));
        }
        Ok(rows as u32)
    }

    fn zeroed(self, count: usize) -> Samples {
        match self {
            Self::Rgb8 => Samples::Rgb8(vec![[0; 3]; count]),
            Self::Rgb16 => Samples::Rgb16(vec![[0; 3]; count]),
            Self::Float(FloatPrecision::Half) => Samples::F16(vec![[half::f16::ZERO; 3]; count]),
            Self::Float(FloatPrecision::Full) => Samples::F32(vec![[0.; 3]; count]),
        }
    }
}

/// Blocks cover a full-width band before the next one starts. Their order
/// within that band, including the first block's position, is immaterial.
pub(super) fn assemble(
    size: ImageSize,
    layout: Layout,
    band_height: u32,
    mut next: impl FnMut() -> Result<Block>,
) -> impl FnMut() -> Result<Samples> {
    let mut top = 0;
    move || {
        let height = band_height.min(size.height - top);
        let count = size.width as usize * height as usize;
        let mut band = timed!(FrameAllocation, layout.zeroed(count));
        let mut remaining = count;
        while remaining != 0 {
            let Block {
                origin: [x, y],
                extent,
                samples,
            } = next()?;
            timed!(
                FormatPack,
                band.place(size.width, [x, y - top], extent, &samples)
            )?;
            remaining -= samples.len();
        }
        top += height;
        Ok(band)
    }
}

#[test]
fn band_capacity_matches_the_actual_sample_layout() {
    for (layout, bytes) in [
        (Layout::Rgb8, 3),
        (Layout::Rgb16, 6),
        (Layout::Float(FloatPrecision::Half), 6),
        (Layout::Float(FloatPrecision::Full), 12),
    ] {
        let width = 60_000;
        let rows = u64::from(layout.max_rows(width).unwrap());
        let row = u64::from(width) * bytes;
        assert!(rows * row * 3 <= 1 << 30);
        assert!((rows + 1) * row * 3 > 1 << 30);
        assert!(layout.max_rows(i32::MAX as u32).is_err());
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
