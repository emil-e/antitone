//! Operation fixtures for comparisons with numerical photographs.

use crate::{
    evaluation::{Error, Function, Shared, Value, pointwise},
    photographic::stages::grading::Grading,
};
use std::sync::Arc;
use wgpu::util::DeviceExt;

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
