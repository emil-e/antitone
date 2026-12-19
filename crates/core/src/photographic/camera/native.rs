//! Developed camera rectangles on the original grid.

use crate::{
    Error,
    evaluation::{CellRegion, Domain, Grid, ImageFormat, RetainedKey, Source, Value, source},
    scan::{CameraIdentity, DevelopedSource},
};
use std::sync::Arc;

struct Native {
    developed: Arc<DevelopedSource>,
    bounds: CellRegion,
    format: ImageFormat,
}

#[derive(PartialEq, Hash)]
struct NativeIdentity(CameraIdentity);
impl std::fmt::Debug for NativeIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("developed camera samples")
    }
}

impl Native {
    fn area(&self, region: CellRegion) -> Result<crate::geometry::SourceRegion, Error> {
        if !self.bounds.contains_region(region) {
            return Err(Error::InvalidParameter(
                "camera storage outside acquired image",
            ));
        }
        crate::geometry::source_region(region)
    }
}

impl Source for Native {
    fn storage_format(&self) -> ImageFormat {
        self.format
    }

    fn read_u16(&self, region: CellRegion) -> Result<Vec<[u16; 4]>, crate::evaluation::Error> {
        let area = self.area(region)?;
        self.developed
            .camera_image()
            .map_err(Error::from)?
            .read_codes(area)
            .map_err(|error| Error::from(error).into())
    }

    fn write_rows(
        &self,
        region: CellRegion,
        format: ImageFormat,
        pitch: usize,
        mut output: wgpu::WriteOnly<'_, [u8]>,
    ) -> Result<(), crate::evaluation::Error> {
        let area = self.area(region)?;
        let image = self.developed.camera_image().map_err(Error::from)?;
        let width = area.width as usize * format.pixel_bytes() as usize;
        match format {
            ImageFormat::Rgba16Uint => {
                for (y, row) in image.code_rows(area).map_err(Error::from)?.enumerate() {
                    output
                        .slice(y * pitch..y * pitch + width)
                        .copy_from_slice(bytemuck::cast_slice(row));
                }
            }
            ImageFormat::Rgba32Float => {
                for (y, row) in image.sample_rows(area).map_err(Error::from)?.enumerate() {
                    let (pixels, _) = output
                        .slice(y * pitch..y * pitch + width)
                        .into_chunks::<16>();
                    for (dst, pixel) in pixels.into_iter().zip(row) {
                        dst.write(bytemuck::cast(pixel));
                    }
                }
            }
        }
        Ok(())
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(NativeIdentity(self.developed.identity())))
    }

    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(self.bounds),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        let region = self.area(region)?;
        let width = region.width as usize;
        let mut values = vec![[0.; 4]; width * region.height as usize];
        self.developed
            .camera_image()
            .map_err(Error::from)?
            .copy_samples(region, &mut values, width)
            .map_err(Error::from)?;
        Ok(values)
    }
}

/// Retain the original camera samples, before photographic correction or interpretation.
pub fn camera_source(developed: &Arc<DevelopedSource>) -> Result<Value, Error> {
    let bounds = crate::geometry::cell_region(developed.area())?;
    let format = if developed.camera_image()?.is_continuous() {
        ImageFormat::Rgba32Float
    } else {
        ImageFormat::Rgba16Uint
    };
    Ok(source(Arc::new(Native {
        developed: developed.clone(),
        bounds,
        format,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raw::{RawFile, fixture};

    #[test]
    fn original_and_reconstruction_definitions_own_their_value_identity() {
        let file = crate::raw::fixture::bayer_dng();
        let scan = crate::scan::DevelopedSource::open_fixture(file.path(), Some([1.; 4])).unwrap();
        let first = camera_source(&scan).unwrap();
        let second = camera_source(&scan).unwrap();
        assert!(!first.same_capture(&second));
        assert!(first.identity().is_some());
        assert_eq!(first.identity(), second.identity());
        let output = Domain {
            bounds: Some([0, 0, 4, 3].into()),
            grid: Grid::axis_aligned([1., 2.], [2., 3.]),
        };
        let reduced = crate::reconstruction::reconstruct(first, output).unwrap();
        let same = crate::reconstruction::reconstruct(second.clone(), output).unwrap();
        assert_eq!(reduced.identity(), same.identity());
        let shifted = crate::reconstruction::reconstruct(
            second,
            Domain {
                grid: Grid::axis_aligned([1.25, 2.], [2., 3.]),
                ..output
            },
        )
        .unwrap();
        assert_ne!(
            reduced.identity(),
            shifted.identity(),
            "the aperture mapping belongs to the calculation, not cache bookkeeping"
        );
    }

    #[test]
    fn native_rectangles_keep_codes_or_continuous_headroom() {
        let file = fixture::bayer_dng_with_rgb([64000; 3]);
        let region = CellRegion::new([31, 32], [2, 2]);
        for (wb, expected_format) in [
            ([1.; 4], ImageFormat::Rgba16Uint),
            ([4., 1., 2., 1.], ImageFormat::Rgba32Float),
        ] {
            let source = Arc::new(
                DevelopedSource::from_fixture(
                    RawFile::open_uncorrected(file.path()).unwrap(),
                    Some(wb),
                )
                .unwrap(),
            );
            let lease = Arc::downgrade(&source);
            let bounds: CellRegion = crate::geometry::cell_region(source.area()).unwrap();
            let input = camera_source(&source).unwrap().source().unwrap();
            drop(source);
            let source = lease
                .upgrade()
                .expect("camera value retains the native lease");
            assert_eq!(input.storage_format(), expected_format);
            assert_eq!(input.domain().bounds, Some(bounds));
            assert_eq!(input.domain().grid, Grid::axis_aligned([0.; 2], [1.; 2]));

            let developed = source.camera_image().unwrap();
            let cells = (32..34).flat_map(|y| (31..33).map(move |x| (x, y)));
            match expected_format {
                ImageFormat::Rgba16Uint => {
                    let expected: Vec<_> = cells
                        .map(|(x, y)| developed.pixel_codes(x, y).unwrap())
                        .collect();
                    assert_eq!(input.read_u16(region).unwrap(), expected);
                }
                ImageFormat::Rgba32Float => {
                    let expected: Vec<_> = cells
                        .map(|(x, y)| developed.pixel_samples(x, y).unwrap())
                        .collect();
                    assert!(expected.iter().all(|pixel| pixel[0] > 65535.));
                    assert_eq!(input.read(region).unwrap(), expected);
                    assert!(input.read_u16(region).is_err());
                }
            }
            for format in [ImageFormat::Rgba16Uint, ImageFormat::Rgba32Float] {
                if format == ImageFormat::Rgba16Uint && format != expected_format {
                    continue;
                }
                let mut bytes = [0x55; 128];
                input
                    .write_rows(region, format, 64, (&mut bytes[..]).into())
                    .unwrap();
                let expected: Vec<u8> = match format {
                    ImageFormat::Rgba16Uint => {
                        bytemuck::cast_slice(&input.read_u16(region).unwrap()).to_vec()
                    }
                    ImageFormat::Rgba32Float => {
                        bytemuck::cast_slice(&input.read(region).unwrap()).to_vec()
                    }
                };
                for (row, samples) in bytes
                    .chunks(64)
                    .zip(expected.chunks_exact(expected.len() / 2))
                {
                    assert_eq!(&row[..samples.len()], samples);
                    assert!(row[samples.len()..].iter().all(|&b| b == 0x55));
                }
            }
            let outside = CellRegion::new([bounds.right() - 1, region.y], [2, 1]);
            assert!(input.read(outside).is_err());
            assert!(input.read_u16(outside).is_err());
        }
    }
}
