//! Authored operation arguments applied to a consumer's camera cells, not a second image recipe.
#![allow(dead_code)] // Integration executables exercise different subsets of these consumers.

use antitone::photographic::stages::{grading::Grading, interpretation::InputTransform};
use antitone::{
    Error,
    evaluation::{Context, GpuImage, Value},
    geometry::SourceRegion,
    gpu::submission::Queue,
    grade::GradingSnapshot,
    photographic::parameters::ProcessingParameters,
    processing::{FilmBaseline, InputInterpretation},
    rendering::preview::CameraCalculation,
};
use glam::DMat3;
use std::sync::Arc;

pub type Calculation = Arc<dyn Fn(&CameraCalculation) -> Result<Value, Error> + Send + Sync>;

pub fn photograph(
    limits: &wgpu::Limits,
    input: impl Into<InputInterpretation>,
    roll: FilmBaseline,
    layers: GradingSnapshot,
    matrix: DMat3,
    area: SourceRegion,
) -> Result<Calculation, Error> {
    photograph_with_field(limits, input, roll, layers, matrix, area, None)
}

pub fn photograph_with_field(
    limits: &wgpu::Limits,
    input: impl Into<InputInterpretation>,
    roll: FilmBaseline,
    layers: GradingSnapshot,
    matrix: DMat3,
    area: SourceRegion,
    field: Option<Arc<antitone::photographic::stages::flat_field::GpuFlatField>>,
) -> Result<Calculation, Error> {
    let program = InputTransform::new(input, matrix)?;
    let grading = Grading::new(limits, roll, layers, area)?;
    Ok(Arc::new(move |image| {
        let prefix = image.photograph(program.clone(), grading.clone(), field.clone())?;
        image.output(prefix, &Default::default())
    }))
}

pub fn inspection(parameters: ProcessingParameters) -> Calculation {
    inspection_with_field(parameters, None)
}

pub fn inspection_with_field(
    parameters: ProcessingParameters,
    field: Option<Arc<antitone::photographic::stages::flat_field::GpuFlatField>>,
) -> Calculation {
    Arc::new(move |image| {
        let prefix = image.inspection(parameters, field.clone())?;
        image.output(prefix, &Default::default())
    })
}

pub async fn trace(context: &Context, queue: &Queue, trace: Value) -> GpuImage {
    let job = context.request_full(trace).unwrap().without_retention();
    context
        .request_images(queue, vec![job])
        .await
        .unwrap()
        .pop()
        .unwrap()
}

pub fn trace_pixels(
    device: &wgpu::Device,
    queue: &antitone::gpu::submission::Queue,
    image: &GpuImage,
) -> Vec<[f32; 4]> {
    let source = image.buffer();
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: source.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(source, 0, &staging, 0, source.size());
    queue.submit([encoder.finish()]);
    let (send, recv) = std::sync::mpsc::channel();
    staging.map_async(wgpu::MapMode::Read, .., move |result| {
        send.send(result).unwrap();
    });
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    recv.recv().unwrap().unwrap();
    let mapped = staging.get_mapped_range(..).unwrap();
    let output = bytemuck::cast_slice(&mapped).to_vec();
    drop(mapped);
    staging.unmap();
    output
}

pub fn paint_callback(
    callback: &impl egui_wgpu::CallbackTrait,
    pass: &mut wgpu::RenderPass<'static>,
    size: [u32; 2],
) {
    let rect =
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(size[0] as f32, size[1] as f32));
    callback.paint(
        egui::PaintCallbackInfo {
            viewport: rect,
            clip_rect: rect,
            pixels_per_point: 1.,
            screen_size_px: size,
        },
        pass,
        &egui_wgpu::CallbackResources::default(),
    );
}
