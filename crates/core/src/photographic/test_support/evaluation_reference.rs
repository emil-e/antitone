//! Source and operation fixtures for comparisons with numerical photographs.

use crate::{
    evaluation::{
        CellRegion as Rect, Domain, Error, Function, Grid, Shared, Source, Value, pointwise, source,
    },
    photographic::stages::grading::Grading,
};
use std::sync::Arc;
use wgpu::util::DeviceExt;

pub(crate) fn normalized_camera(developed: Arc<crate::scan::DevelopedSource>) -> Value {
    source(Arc::new(NormalizedCamera(developed)))
}

struct NormalizedCamera(Arc<crate::scan::DevelopedSource>);

impl Source for NormalizedCamera {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(crate::geometry::cell_region(self.0.area()).unwrap()),
            grid: Grid::axis_aligned([0., 0.], [1., 1.]),
        }
    }

    fn read(&self, region: Rect) -> Result<Vec<[f32; 4]>, Error> {
        let region = crate::geometry::source_region(region)?;
        self.0.validate_area(region).map_err(crate::Error::from)?;
        let mut pixels = vec![[0.; 4]; region.width as usize * region.height as usize];
        self.0
            .camera_image()
            .map_err(crate::Error::from)?
            .copy_samples(region, &mut pixels, region.width as usize)
            .map_err(crate::Error::from)?;
        // The reference fixture starts from normalized camera light.
        for pixel in &mut pixels {
            for value in &mut pixel[..3] {
                *value /= 65535.;
            }
        }
        Ok(pixels)
    }
}

pub(crate) fn interpret(
    device: &wgpu::Device,
    input: Value,
    matrix: glam::DMat3,
) -> Result<Value, Error> {
    if !matrix.is_finite() {
        return Err(Error::InvalidParameter(
            "interpretation requires a finite matrix",
        ));
    }
    let columns = crate::photographic::parameters::CameraMatrix::new(matrix)?.columns;
    let constants = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("evaluation immutable source interpretation"),
        contents: bytemuck::cast_slice(&columns),
        usage: wgpu::BufferUsages::UNIFORM,
    });
    Ok(pointwise(
        input,
        Function {
            code: include_str!("matrix.wgsl").into(),
            symbol: "evaluation_interpret",
            bindings: vec![(18, Shared::Buffer(constants).into())],
        },
    ))
}

pub(crate) fn grade(input: Value, grade: Arc<Grading>) -> Result<Value, Error> {
    grade
        .for_grid(input.domain().grid.coverage)
        .compose(input)
        .map_err(Into::into)
}
