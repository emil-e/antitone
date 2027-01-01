//! Developed camera samples and their source geometry for photographic evaluation.

pub(crate) mod coordinates;
use crate::{Error, geometry::SourceRaster};
pub(crate) use coordinates::Mapping;
use glam::DMat3;
use wgpu::util::DeviceExt;

#[cfg(feature = "raw")]
mod development;
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) mod identity;
#[cfg(feature = "raw")]
pub(crate) mod measurement;
#[cfg(feature = "raw")]
pub use development::develop;
#[cfg(feature = "raw")]
pub use measurement::{proxy, read_grid as read};

/// Construct the common camera-light calculation without executing it.
#[cfg(feature = "raw")]
pub fn camera_source(
    source: &crate::scan::LoadedCapture,
) -> Result<crate::evaluation::Value, Error> {
    Ok(develop(source.file().clone(), source.raw().clone())?)
}

/// Validated source mapping: a nearest-centre raster or two concatenated original rectangles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SourceGeometry {
    raster: SourceRaster,
    second: Option<SourceRaster>,
}

impl SourceGeometry {
    pub fn new(area: [u32; 4], size: [u32; 2]) -> Result<Self, Error> {
        for axis in 0..2 {
            if size[axis] == 0
                || area[axis + 2] == 0
                || u64::from(area[axis]) + u64::from(area[axis + 2]) > 1 << 24
                || (2 * u64::from(size[axis]) - 1) * u64::from(area[axis + 2]) > u32::MAX as u64
                || 2 * u64::from(size[axis]) > u32::MAX as u64
            {
                return Err(Error::Gpu(
                    "source geometry exceeds the GPU coordinate domain".into(),
                ));
            }
        }
        if u64::from(size[0]) * u64::from(size[1]) > u32::MAX as u64 {
            return Err(Error::Gpu("source geometry exceeds GPU limits".into()));
        }
        Ok(Self {
            raster: SourceRaster::new(area.into(), size)?,
            second: None,
        })
    }

    /// Two real original rectangles, concatenated vertically without resampling.
    #[cfg(all(test, feature = "raw", feature = "export"))]
    pub(crate) fn original_pair(origins: [[u32; 2]; 2], size: [u32; 2]) -> Result<Self, Error> {
        let height = size[1].checked_mul(2).ok_or(Error::NumericalOverflow)?;
        if u64::from(size[0]) * u64::from(height) > u32::MAX as u64 {
            return Err(Error::Gpu("original pair exceeds GPU limits".into()));
        }
        let mut first = Self::new([origins[0][0], origins[0][1], size[0], size[1]], size)?;
        first.second =
            Some(Self::new([origins[1][0], origins[1][1], size[0], size[1]], size)?.raster);
        Ok(first)
    }

    pub(crate) fn raster(&self) -> SourceRaster {
        self.raster
    }

    pub(crate) fn second_raster(&self) -> Option<SourceRaster> {
        self.second
    }

    pub(crate) fn regions(self) -> impl Iterator<Item = crate::geometry::SourceRegion> {
        [Some(self.raster.region()), self.second.map(|r| r.region())]
            .into_iter()
            .flatten()
    }

    pub(crate) fn is_pair(self) -> bool {
        self.second.is_some()
    }

    pub fn pixel(&self, index: u32) -> Result<[u32; 2], Error> {
        let size = self.raster.size();
        if index >= self.pixels() {
            return Err(Error::InvalidParameter("source index outside geometry"));
        }
        let count = size[0] * size[1];
        let (raster, index) = if index >= count {
            (self.second.unwrap(), index - count)
        } else {
            (self.raster, index)
        };
        raster.source_pixel([index % size[0], index / size[0]])
    }

    pub fn region(&self) -> crate::geometry::SourceRegion {
        self.raster.region()
    }

    pub(crate) fn size(&self) -> [u32; 2] {
        let [width, height] = self.raster.size();
        [width, height * if self.is_pair() { 2 } else { 1 }]
    }

    pub(crate) fn pixels(&self) -> u32 {
        let size = self.size();
        size[0] * size[1]
    }
}

/// Reserve arithmetic headroom for reconstructed and corrected constructed light.
#[cfg(all(feature = "raw", feature = "project"))]
pub(crate) const MAX_CONSTRUCTED_LIGHT: f32 = f32::MAX / 16.;

#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) fn constructed_source_gain(pixels: &[[f32; 4]]) -> Result<f64, Error> {
    pixels
        .iter()
        .flat_map(|pixel| &pixel[..3])
        .try_fold(1_f64, |gain, value| {
            if value.abs() > MAX_CONSTRUCTED_LIGHT || !value.is_finite() {
                return Err(Error::Gpu(
                    "constructed source sample outside the supported range".into(),
                ));
            }
            Ok(gain.max(f64::from(value.abs())))
        })
}

pub struct ProcessingSource {
    pub(crate) input: wgpu::Buffer,
    // Weak calculation keys identify this immutable upload without owning its storage.
    pub(crate) identity: std::sync::Arc<()>,
    pub(crate) pixels: u32,
    camera_to_ap1: DMat3,
    geometry: Option<SourceGeometry>,
    pub(crate) continuous: bool,
    source_gain: f64,
}

impl ProcessingSource {
    pub(crate) fn camera_matrix(&self) -> DMat3 {
        self.camera_to_ap1
    }

    pub(crate) fn source_gain(&self) -> f64 {
        self.source_gain
    }

    pub fn new(
        device: &wgpu::Device,
        pixels: &[[u16; 4]],
        matrix: DMat3,
        geometry: Option<SourceGeometry>,
    ) -> Result<Self, Error> {
        Self::from_bytes(
            device,
            bytemuck::cast_slice(pixels),
            pixels.len(),
            matrix,
            geometry,
            false,
            1.,
        )
    }

    /// Signed camera light in units of nominal sensor white.
    pub fn new_continuous(
        device: &wgpu::Device,
        pixels: &[[f32; 4]],
        matrix: DMat3,
        geometry: Option<SourceGeometry>,
    ) -> Result<Self, Error> {
        // Range validation precedes any residual scan correction.
        if !pixels.iter().all(|pixel| {
            pixel[..3]
                .iter()
                .all(|value| value.abs() <= crate::capture::MAX_SOURCE_GAIN as f32)
        }) {
            return Err(Error::Gpu(
                "continuous camera sample outside the supported range".into(),
            ));
        }
        Self::from_bytes(
            device,
            bytemuck::cast_slice(pixels),
            pixels.len(),
            matrix,
            geometry,
            true,
            crate::capture::MAX_SOURCE_GAIN,
        )
    }

    #[cfg(all(feature = "render", feature = "raw", feature = "project"))]
    pub(crate) fn new_constructed(
        device: &wgpu::Device,
        pixels: &[[f32; 4]],
        matrix: DMat3,
        geometry: Option<SourceGeometry>,
    ) -> Result<Self, Error> {
        let source_gain = constructed_source_gain(pixels)?;
        Self::from_bytes(
            device,
            bytemuck::cast_slice(pixels),
            pixels.len(),
            matrix,
            geometry,
            true,
            source_gain,
        )
    }

    fn from_bytes(
        device: &wgpu::Device,
        bytes: &[u8],
        length: usize,
        matrix: DMat3,
        geometry: Option<SourceGeometry>,
        continuous: bool,
        source_gain: f64,
    ) -> Result<Self, Error> {
        let count =
            u32::try_from(length).map_err(|_| Error::Gpu("source exceeds GPU limits".into()))?;
        if count == 0
            || bytes.len() as u64 > device.limits().max_storage_buffer_binding_size
            || u64::from(count) * 16 > device.limits().max_storage_buffer_binding_size
        {
            return Err(Error::Gpu("source exceeds GPU limits".into()));
        }
        if geometry.is_some_and(|geometry| geometry.pixels() != count) {
            return Err(Error::Gpu(
                "source geometry differs from sample storage".into(),
            ));
        }
        // Silver negatives need no colour basis. Invertibility belongs to
        // the conversions that actually use it, not to the pixel upload.
        if !matrix.is_finite() {
            return Err(Error::InvalidParameter("non-finite camera matrix"));
        }
        Ok(Self {
            input: device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("camera source samples"),
                contents: bytes,
                usage: wgpu::BufferUsages::STORAGE,
            }),
            identity: std::sync::Arc::new(()),
            pixels: count,
            camera_to_ap1: matrix,
            geometry,
            continuous,
            source_gain,
        })
    }

    pub fn byte_len(&self) -> u64 {
        self.input.size()
    }

    pub(crate) fn pixel_count(&self) -> u32 {
        self.pixels
    }

    pub(crate) fn geometry(&self) -> Option<SourceGeometry> {
        self.geometry
    }
}

#[cfg(all(test, feature = "render", feature = "raw", feature = "project"))]
mod tests {
    use super::*;

    #[test]
    fn constructed_light_bound_tracks_signed_hdr_and_preserves_a_unit_minimum() {
        assert_eq!(constructed_source_gain(&[[0.; 4]]).unwrap(), 1.);
        assert_eq!(
            constructed_source_gain(&[[-900., 300., 768., 0.]]).unwrap(),
            900.
        );
        assert_eq!(
            constructed_source_gain(&[[MAX_CONSTRUCTED_LIGHT, 0., 0., 0.]]).unwrap(),
            f64::from(MAX_CONSTRUCTED_LIGHT)
        );
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::MAX] {
            assert!(constructed_source_gain(&[[invalid, 0., 0., 0.]]).is_err());
        }
    }
}
