use super::*;
use crate::evaluation::Context;
use crate::gpu::submission::Queue;
use std::{sync::mpsc, time::Duration};

fn read_words(device: &wgpu::Device, queue: &Queue, source: &wgpu::Buffer) -> Vec<u32> {
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("scope test readback"),
        size: source.size(),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_buffer_to_buffer(source, 0, &staging, 0, source.size());
    let submission = queue.submit([encoder.finish()]);
    let (send, receive) = mpsc::channel();
    staging.map_async(wgpu::MapMode::Read, .., move |result| {
        let _ = send.send(result);
    });
    let timeout = Duration::from_secs(30);
    device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(timeout),
        })
        .unwrap();
    receive.recv_timeout(timeout).unwrap().unwrap();
    let mapped = staging.get_mapped_range(..).unwrap();
    let words = bytemuck::cast_slice(&mapped).to_vec();
    drop(mapped);
    staging.unmap();
    words
}

/// Inspect the actual reduction before its density curve saturates. Keep both
/// scratch buffers readable past the last pass instead of recycling their slots.
pub(crate) fn histogram(
    context: &Context,
    queue: &Queue,
    trace: &Value,
    pixels: &wgpu::Buffer,
) -> [Vec<u32>; 2] {
    let device = context.device();
    let mut fragment = Fragment::default();
    let input = trace.unary_input().unwrap().domain();
    let image = PlannedImage {
        domain: input,
        region: input.finite().unwrap(),
        resource: fragment.resource(Storage::Input {
            slot: 0,
            bytes: pixels.size(),
            writable: false,
        }),
    };
    let output = fragment.image(trace.domain(), trace.domain().finite().unwrap());
    let resources = trace
        .operation_as::<Trace>()
        .unwrap()
        .encode(&mut fragment, image, output);
    let [bins, totals] = std::array::from_fn(|slot| {
        let storage = &mut fragment.resources[resources[slot].0];
        let bytes = storage.bytes();
        *storage = Storage::Input {
            slot: slot + 1,
            bytes,
            writable: true,
        };
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("scope histogram readback"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        })
    });

    let mut encoder = device.create_command_encoder(&Default::default());
    context
        .encode_work(fragment, output, &mut encoder, &[pixels, &bins, &totals])
        .unwrap();
    queue.submit([encoder.finish()]);
    [bins, totals].map(|buffer| read_words(device, queue, &buffer))
}
