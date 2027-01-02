use crate::export_timing::timed;
use crate::{Error, rendering::OutputTarget};
use std::{fs, path::Path};
use tempfile::NamedTempFile;
mod codec;
pub use codec::{FileFormat, JpegQuality, exr, tiff_encoded};
#[cfg(all(test, target_os = "macos"))]
use codec::{exr_blocks, exr_blocks_checked, tiff_encoded_checked};
mod samples;
mod scanlines;
pub use samples::{FloatPrecision, FloatPrecision as ExrPrecision};
pub(crate) use samples::{Layout, Samples, SceneEncoding};
pub(crate) use scanlines::{Block, Scanlines};
#[cfg(all(test, target_os = "macos"))]
mod publication_tests;
#[cfg(all(test, target_os = "macos"))]
mod tests;

type Result<T> = std::result::Result<T, Error>;

const MAX_WORKSPACE: u64 = 1 << 30;

#[derive(Debug, Clone, Copy)]
pub struct ImageSize {
    pub width: u32,
    pub height: u32,
}

impl ImageSize {
    fn count(self) -> Result<usize> {
        if self.width == 0
            || self.height == 0
            || self.width > i32::MAX as u32
            || self.height > i32::MAX as u32
        {
            return Err(Error::InvalidParameter("invalid export dimensions"));
        }
        (self.width as usize)
            .checked_mul(self.height as usize)
            .ok_or(Error::NumericalOverflow)
    }
}

/// Selects the photographic endpoint, independent of the file settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderTarget {
    Display(OutputTarget),
    /// Render working AP1; convert to linear AP0 after reconstruction.
    SceneLinearAp0,
}

/// A supported pairing of rendering target and file settings.
#[derive(Debug, Clone, Copy)]
pub struct Plan {
    target: RenderTarget,
    format: FileFormat,
}

impl Plan {
    pub fn new(target: RenderTarget, format: FileFormat) -> Result<Self> {
        if !format.supports_target(target) {
            return Err(Error::InvalidParameter(
                "file format does not support the render target",
            ));
        }
        Ok(Self { target, format })
    }

    pub fn target(self) -> RenderTarget {
        self.target
    }

    pub fn format(self) -> FileFormat {
        self.format
    }
}

pub(crate) fn write_blocks(
    Plan { target, format }: Plan,
    (path, overwrite): (&Path, Overwrite),
    size: ImageSize,
    band_height: u32,
    next: impl FnMut() -> Result<Block>,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    size.count()?;
    let layout = format.layout();
    if band_height.min(size.height) > layout.max_rows(size.width)? {
        return Err(Error::Export(
            "scanline band exceeds the export workspace budget".into(),
        ));
    }
    let mut band = scanlines::assemble(size, layout, band_height, next);
    let mut rows = Scanlines::new(size, &mut band);
    #[cfg(test)]
    let before_publish = {
        let mut before_publish = Some(before_publish);
        if let (RenderTarget::Display(target), Layout::Rgb16) = (target, layout)
            && let Some(result) =
                crate::export_timing::pixels::intercept(size, target, &mut rows, || {
                    before_publish.take().expect("one completion check")()
                })
        {
            return result;
        }
        before_publish.expect("uncaptured completion check")
    };
    atomic_file(
        path,
        overwrite,
        |file| format.encode(file, size, target, &mut rows),
        before_publish,
    )
}

#[derive(Debug, Clone, Copy, Default)]
pub enum Overwrite {
    #[default]
    Refuse,
    Confirmed,
}

fn failure(error: impl std::fmt::Display) -> Error {
    Error::Export(error.to_string())
}

fn atomic_file(
    path: &Path,
    overwrite: Overwrite,
    write: impl FnOnce(&mut fs::File) -> Result<()>,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temporary = NamedTempFile::new_in(parent).map_err(failure)?;
    write(temporary.as_file_mut())?;
    timed!(DestinationFinalize, {
        temporary.as_file().sync_all().map_err(failure)?;
        before_publish()?;
        match overwrite {
            Overwrite::Confirmed => fs::rename(temporary.path(), path).map_err(failure)?,
            Overwrite::Refuse => {
                crate::sys::exclusive_rename(temporary.path(), path).map_err(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        Error::DestinationExists
                    } else {
                        failure(error)
                    }
                })?
            }
        }
        Ok(())
    })
}

// The direct CPU encoders expose a bounded row-major callback, not an evaluator.
const CALLBACK_BLOCK: [u32; 2] = [128; 2];

fn write_callback(
    plan: Plan,
    destination: (&Path, Overwrite),
    size: ImageSize,
    [width, height]: [u32; 2],
    mut read: impl FnMut([u32; 2], [u32; 2]) -> Result<Samples>,
    before_publish: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut origins = (0..size.height)
        .step_by(height as usize)
        .flat_map(|y| (0..size.width).step_by(width as usize).map(move |x| [x, y]));
    write_blocks(
        plan,
        destination,
        size,
        height,
        || {
            let [x, y] = origins.next().expect("nonempty callback demand");
            let extent = [width.min(size.width - x), height.min(size.height - y)];
            Ok(Block {
                origin: [x, y],
                extent,
                samples: read([x, y], extent)?,
            })
        },
        before_publish,
    )
}
