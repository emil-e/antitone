//! JPEG encoding from ordered scanlines of target-encoded RGB8.
use super::workspace;
use crate::{
    Error,
    export::{ImageSize, Result, Scanlines, failure},
    export_timing::timed,
    profiles,
    rendering::OutputTarget,
};
use image::{GenericImageView, ImageEncoder, Rgb, codecs::jpeg::JpegEncoder};
use std::{
    cell::RefCell,
    fs::File,
    io::{self, BufWriter, Write},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegQuality(u8);

impl JpegQuality {
    pub const RANGE: std::ops::RangeInclusive<u8> = 1..=100;

    pub fn new(value: u8) -> Result<Self> {
        if !Self::RANGE.contains(&value) {
            return Err(Error::InvalidParameter(
                "JPEG quality must be within 1..=100",
            ));
        }
        Ok(Self(value))
    }

    pub fn get(self) -> u8 {
        self.0
    }
}

impl Default for JpegQuality {
    fn default() -> Self {
        Self(95)
    }
}

const MCU_ROWS: u32 = 8;

pub(super) fn encode(
    file: &mut File,
    size: ImageSize,
    target: OutputTarget,
    quality: JpegQuality,
    scanlines: &mut Scanlines<'_>,
) -> Result<()> {
    if size.width > u32::from(u16::MAX) || size.height > u32::from(u16::MAX) {
        return Err(Error::Export(
            "JPEG dimensions must not exceed 65,535 pixels per side".into(),
        ));
    }
    let count = workspace(size, MCU_ROWS, 3, 0)?;
    let view = BandView {
        size,
        band: RefCell::new(Band {
            top: None,
            pixels: timed!(FrameAllocation, vec![[0; 3]; count]),
            scanlines,
        }),
        producer_error: RefCell::new(None),
    };
    let mut output = BufWriter::new(file);
    let mut encoder = JpegEncoder::new_with_quality(
        StopOnProducerError {
            output: &mut output,
            producer_error: &view.producer_error,
        },
        quality.get(),
    );
    encoder
        .set_icc_profile(profiles::icc(target).to_vec())
        .map_err(failure)?;
    let result = timed!(FileEncode, encoder.encode_image(&view));
    if let Some(error) = view.producer_error.into_inner() {
        return Err(error);
    }
    result.map_err(failure)?;
    timed!(FileFlush, output.flush().map_err(failure))
}

struct Band<'a, 'b> {
    top: Option<u32>,
    pixels: Vec<[u8; 3]>,
    scanlines: &'a mut Scanlines<'b>,
}

impl Band<'_, '_> {
    fn load(&mut self, size: ImageSize, top: u32) -> Result<()> {
        if top != self.top.map_or(0, |previous| previous + MCU_ROWS) {
            return Err(Error::Export(
                "JPEG encoder requested bands out of order".into(),
            ));
        }
        let rows = MCU_ROWS.min(size.height - top) as usize;
        let width = size.width as usize;
        for destination in self.pixels[..rows * width].chunks_exact_mut(width) {
            destination.copy_from_slice(self.scanlines.row::<u8>()?);
        }
        self.top = Some(top);
        Ok(())
    }
}

// The pinned image encoder visits 8-row groups left to right and replicates edge pixels.
// Keep that group available for random pixel access while pulling scanlines in order.
struct BandView<'a, 'b> {
    size: ImageSize,
    band: RefCell<Band<'a, 'b>>,
    producer_error: RefCell<Option<Error>>,
}

impl GenericImageView for BandView<'_, '_> {
    type Pixel = Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        (self.size.width, self.size.height)
    }

    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        let mut band = self.band.borrow_mut();
        let top = y / MCU_ROWS * MCU_ROWS;
        if band.top != Some(top) {
            let mut error = self.producer_error.borrow_mut();
            if error.is_some() {
                return Rgb([0; 3]);
            }
            if let Err(failure) = band.load(self.size, top) {
                *error = Some(failure);
                return Rgb([0; 3]);
            }
        }
        Rgb(band.pixels[(y - top) as usize * self.size.width as usize + x as usize])
    }
}

// Pixel access is infallible in image's API. The next encoder write interrupts it;
// the original producer error is returned instead of the resulting I/O error.
struct StopOnProducerError<'a, W> {
    output: W,
    producer_error: &'a RefCell<Option<Error>>,
}

impl<W: Write> Write for StopOnProducerError<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.producer_error.borrow().is_some() {
            return Err(io::Error::other("JPEG pixel producer failed"));
        }
        self.output.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

#[cfg(test)]
mod tests;
