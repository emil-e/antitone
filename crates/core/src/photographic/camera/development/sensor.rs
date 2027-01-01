//! Uncalibrated sensor codes, packed only for the requested rectangle.

use crate::evaluation::{
    self, CellRegion, Domain, Error, Grid, ImageFormat, RetainedKey, Source, Value,
};
use antitone_capture::FileKey;
use antitone_raw::capture::{Capture, Samples};
use std::sync::Arc;

#[derive(PartialEq, Hash)]
struct SensorIdentity(FileKey);

impl std::fmt::Debug for SensorIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("sensor codes")
    }
}

struct Sensor {
    capture: Arc<Capture>,
    identity: RetainedKey,
    domain: Domain,
}

pub(super) fn domain(capture: &Capture) -> Result<Domain, Error> {
    let pitch = match capture.samples() {
        Samples::Mosaic { .. } => 2,
        Samples::CameraRgb(_) => 1,
    };
    let size = capture.header().geometry.raster.map(|n| n.div_ceil(pitch));
    Ok(Domain {
        bounds: Some(CellRegion::new([0; 2], size).validate()?),
        grid: Grid::axis_aligned([0.; 2], [f64::from(pitch); 2]),
    })
}

pub(super) fn source(file: FileKey, capture: Arc<Capture>) -> Result<Value, Error> {
    Ok(evaluation::source(Arc::new(Sensor {
        domain: domain(&capture)?,
        capture,
        identity: RetainedKey::new(SensorIdentity(file)),
    })))
}

impl Sensor {
    fn rows(
        &self,
        region: CellRegion,
    ) -> Result<impl Iterator<Item = impl Iterator<Item = [u16; 4]>>, Error> {
        if !self.domain.contains_region(region) {
            return Err(Error::InvalidParameter("sensor read outside capture"));
        }
        let [width, height] = self.capture.header().geometry.raster.map(|n| n as usize);
        let samples = self.capture.samples();
        Ok((region.y as usize..region.bottom() as usize).map(move |y| {
            (region.x as usize..region.right() as usize).map(move |x| match samples {
                Samples::CameraRgb(rgb) => {
                    let [r, g, b] = rgb[y * width + x];
                    [r, g, b, 0]
                }
                Samples::Mosaic { sites, .. } => {
                    // Lanes follow sensor order, not CFA colour. Repeat the last site
                    // across unused lanes when the stored raster has an odd extent.
                    let left = 2 * x;
                    let right = (left + 1).min(width - 1);
                    let top = 2 * y * width;
                    let bottom = (2 * y + 1).min(height - 1) * width;
                    [
                        sites[top + left],
                        sites[top + right],
                        sites[bottom + left],
                        sites[bottom + right],
                    ]
                }
            })
        }))
    }

    fn collect<T: From<u16>>(&self, region: CellRegion) -> Result<Vec<[T; 4]>, Error> {
        let rows = self.rows(region)?;
        let mut pixels = Vec::with_capacity(region.width as usize * region.height as usize);
        pixels.extend(rows.flatten().map(|pixel| pixel.map(T::from)));
        Ok(pixels)
    }
}

impl Source for Sensor {
    fn domain(&self) -> Domain {
        self.domain
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(self.identity.clone())
    }

    fn storage_format(&self) -> ImageFormat {
        ImageFormat::Rgba16Uint
    }

    fn read_u16(&self, region: CellRegion) -> Result<Vec<[u16; 4]>, Error> {
        self.collect(region)
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        self.collect(region)
    }

    fn write_rows(
        &self,
        region: CellRegion,
        format: ImageFormat,
        pitch: usize,
        mut output: wgpu::WriteOnly<'_, [u8]>,
    ) -> Result<(), Error> {
        let width = region.width as usize * format.pixel_bytes() as usize;
        for (y, row) in self.rows(region)?.enumerate() {
            let dst = output.slice(y * pitch..y * pitch + width);
            match format {
                ImageFormat::Rgba16Uint => {
                    let (pixels, _) = dst.into_chunks::<8>();
                    for (dst, pixel) in pixels.into_iter().zip(row) {
                        dst.write(bytemuck::cast(pixel));
                    }
                }
                ImageFormat::Rgba32Float => {
                    let (pixels, _) = dst.into_chunks::<16>();
                    for (dst, pixel) in pixels.into_iter().zip(row) {
                        dst.write(bytemuck::cast(pixel.map(f32::from)));
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "dng-sdk"))]
mod tests {
    use super::*;
    use crate::dng_fixture::Fixture;
    use antitone_raw::capture::decode;

    fn check_patch(rgb: bool, pitch: f64, side: u32, region: CellRegion, expected: [[u16; 4]; 4]) {
        let file = Fixture {
            side: 65,
            linear_rgb: rgb,
            signal: [36, 136, 236],
            ramp: true,
            marker: Some((64, 64, u16::MAX)),
            ..Fixture::default()
        }
        .write();
        let value = source(
            FileKey::new(file.path()),
            Arc::new(decode(file.path()).unwrap()),
        )
        .unwrap();
        let input = value.source().unwrap();
        assert_eq!(input.storage_format(), ImageFormat::Rgba16Uint);
        assert_eq!(input.domain().grid, Grid::axis_aligned([0.; 2], [pitch; 2]));
        assert_eq!(
            input.domain().bounds,
            Some(CellRegion::new([0; 2], [side; 2]))
        );
        let floats = expected.map(|pixel| pixel.map(f32::from));
        assert_eq!(input.read_u16(region).unwrap(), expected);
        assert_eq!(input.read(region).unwrap(), floats);
        assert!(
            input
                .read_u16(CellRegion::new([side as i32 - 1, 0], [2, 1]))
                .is_err()
        );

        for (format, bytes) in [
            (
                ImageFormat::Rgba16Uint,
                bytemuck::cast_slice::<_, u8>(&expected),
            ),
            (ImageFormat::Rgba32Float, bytemuck::cast_slice(&floats)),
        ] {
            let mut mapped = [0x55; 128];
            input
                .write_rows(region, format, 64, (&mut mapped[..]).into())
                .unwrap();
            for (row, codes) in mapped.chunks(64).zip(bytes.chunks(bytes.len() / 2)) {
                assert_eq!(&row[..codes.len()], codes);
                assert!(row[codes.len()..].iter().all(|&b| b == 0x55));
            }
        }
    }

    #[test]
    fn mosaic_packs_row_major_quads_through_the_odd_raster_corner() {
        check_patch(
            false,
            2.,
            33,
            [31, 31, 2, 2].into(),
            [
                [472, 576, 574, 678],
                [480, 480, 582, 582],
                [476, 580, 476, 580],
                [65535; 4],
            ],
        );
    }

    #[test]
    fn camera_rgb_preserves_one_triplet_per_cell() {
        check_patch(
            true,
            1.,
            65,
            [1, 2, 2, 2].into(),
            [
                [108, 208, 308, 0],
                [112, 212, 312, 0],
                [110, 210, 310, 0],
                [114, 214, 314, 0],
            ],
        );
    }

    #[test]
    fn sensor_identity_follows_the_file_across_decodes() {
        let open = |path| source(FileKey::new(path), Arc::new(decode(path).unwrap())).unwrap();
        let first = Fixture::default().write();
        let other = Fixture::default().write();
        let value = open(first.path());
        assert_eq!(value.identity(), open(first.path()).identity());
        assert_ne!(value.identity(), open(other.path()).identity());
    }
}
