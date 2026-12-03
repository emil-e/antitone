//! Shared geometry/coverage contract for pixel stages; metadata is otherwise opaque.
#[cfg(all(
    test,
    feature = "render",
    any(
        feature = "raw",
        all(
            feature = "gpu",
            feature = "raw",
            feature = "project",
            feature = "render"
        )
    )
))]
use crate::Error;
use crate::{frame_raster::FrameRaster, geometry::SourceRegion};

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct Raster {
    pub dimensions: [u32; 4],
    pub origin: [f32; 4],
    /// xy is the source-coordinate basis; z carries declared source units per cell.
    pub axis_x: [f32; 4],
    pub axis_y: [f32; 4],
}

impl From<Raster> for crate::evaluation::Grid {
    fn from(raster: Raster) -> Self {
        let axes = [
            raster.axis_x[..2].try_into().unwrap(),
            raster.axis_y[..2].try_into().unwrap(),
        ]
        .map(|axis: [f32; 2]| axis.map(f64::from));
        Self {
            origin: std::array::from_fn(|i| {
                f64::from(raster.origin[i]) - 0.5 * (axes[0][i] + axes[1][i])
            }),
            axes,
            pitch: raster.pitch().map(f64::from),
            coverage: raster.dimensions[2],
        }
    }
}

impl Raster {
    pub(crate) fn from_grid(
        grid: crate::evaluation::Grid,
        region: crate::evaluation::CellRegion,
    ) -> Self {
        let origin = grid.point([f64::from(region.x) + 0.5, f64::from(region.y) + 0.5]);
        Self {
            dimensions: [region.width, region.height, grid.coverage, 0],
            origin: [origin[0] as f32, origin[1] as f32, 0., 0.],
            axis_x: [
                grid.axes[0][0] as f32,
                grid.axes[0][1] as f32,
                grid.pitch[0] as f32,
                0.,
            ],
            axis_y: [
                grid.axes[1][0] as f32,
                grid.axes[1][1] as f32,
                grid.pitch[1] as f32,
                0.,
            ],
        }
    }

    pub fn planned(plan: &crate::acquisition::Plan) -> Self {
        let mut raster =
            if let crate::acquisition::Sampling::CameraCells { region, size } = plan.sampling() {
                // Every supplied camera cell exists, so no footprint coverage bit is needed.
                Self::region(region, size)
            } else {
                match plan.input() {
                    crate::acquisition::ProcessingRaster::Originals(region) => Self::native(region),
                    crate::acquisition::ProcessingRaster::Frame(frame) => Self::frame(frame),
                }
            };
        let pitch = plan.pitch().map(|value| value as f32);
        raster.axis_x[2] = pitch[0];
        raster.axis_y[2] = pitch[1];
        raster
    }

    pub fn frame(frame: FrameRaster) -> Self {
        let origin = frame.source_point([0.5, 0.5]).0;
        let x = frame.source_point([1.5, 0.5]).0;
        let y = frame.source_point([0.5, 1.5]).0;
        let pitch = crate::acquisition::ProcessingRaster::Frame(frame)
            .pitch()
            .map(|value| value as f32);
        Self {
            dimensions: [frame.output[0], frame.output[1], 8, 0],
            origin: [origin[0] as f32, origin[1] as f32, 0., 0.],
            axis_x: [
                (x[0] - origin[0]) as f32,
                (x[1] - origin[1]) as f32,
                pitch[0],
                0.,
            ],
            axis_y: [
                (y[0] - origin[0]) as f32,
                (y[1] - origin[1]) as f32,
                pitch[1],
                0.,
            ],
        }
    }

    pub fn region(region: SourceRegion, size: [u32; 2]) -> Self {
        let dx = region.width as f32 / size[0] as f32;
        let dy = region.height as f32 / size[1] as f32;
        Self {
            dimensions: [size[0], size[1], 0, 0],
            origin: [
                region.x as f32 + 0.5 * dx,
                region.y as f32 + 0.5 * dy,
                0.,
                0.,
            ],
            axis_x: [dx, 0., dx, 0.],
            axis_y: [0., dy, dy, 0.],
        }
    }

    pub fn native(region: SourceRegion) -> Self {
        Self {
            dimensions: [region.width, region.height, 0, 0],
            origin: [region.x as f32 + 0.5, region.y as f32 + 0.5, 0., 0.],
            axis_x: [1., 0., 1., 0.],
            axis_y: [0., 1., 1., 0.],
        }
    }

    pub fn size(self) -> [u32; 2] {
        [self.dimensions[0], self.dimensions[1]]
    }
    pub fn pitch(self) -> [f32; 2] {
        [self.axis_x[2], self.axis_y[2]]
    }
    pub fn footprint(self) -> f64 {
        self.pitch().into_iter().fold(0., f32::max) as f64
    }
}

#[cfg(all(
    test,
    feature = "render",
    any(
        feature = "raw",
        all(
            feature = "gpu",
            feature = "raw",
            feature = "project",
            feature = "render"
        )
    )
))]
pub(crate) fn buffer(
    device: &wgpu::Device,
    size: [u32; 2],
    label: &str,
) -> Result<wgpu::Buffer, Error> {
    let bytes = u64::from(size[0]) * u64::from(size[1]) * 16;
    let limits = device.limits();
    if size.contains(&0)
        || bytes > limits.max_buffer_size
        || bytes > limits.max_storage_buffer_binding_size
    {
        return Err(Error::Gpu("pixel raster exceeds GPU buffer limits".into()));
    }
    Ok(device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: bytes,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    }))
}
