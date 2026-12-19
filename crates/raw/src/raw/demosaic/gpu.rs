//! Bayer development on the caller's device, returning packed camera RGBG to LibRaw.

mod strips;

use std::sync::{Mutex, mpsc};
use std::time::Duration;
use strips::{Layout, Plan, STORAGE_BUFFERS};
use wgpu::util::DeviceExt;

const TRANSFER_BYTES: u64 = 128 << 20;
const STAGES: &[&str] = &[
    "prepare",
    "hot_ab",
    "hot_ba",
    "hot_ab",
    "hv_directions",
    "checker0",
    "checker1",
    "hv_refine",
    "make_green",
    "diagonal_directions",
    "diagonal_refine",
    "red_blue",
    "output",
];

/// Shared-device Bayer reconstruction. Calls serialize their bounded working storage;
/// pipelines survive calls, but completed frames do not retain scratch allocations.
/// Failure leaves the supplied prepared image unchanged.
pub struct Demosaicer {
    device: wgpu::Device,
    queue: antitone_gpu::submission::Queue,
    working_bytes: u64,
    programs: Mutex<Option<Programs>>,
}

struct Programs {
    layout: wgpu::BindGroupLayout,
    pipelines: Vec<wgpu::ComputePipeline>,
}

struct Workspace {
    buffers: Vec<wgpu::Buffer>,
    group: wgpu::BindGroup,
    readback: wgpu::Buffer,
}

impl Demosaicer {
    /// Headless consumers without an existing host own a dedicated device.
    pub fn standalone() -> Result<Self, String> {
        pollster::block_on(async {
            let adapter = antitone_gpu::instance()
                .request_adapter(&Default::default())
                .await
                .map_err(|e| format!("Bayer GPU adapter: {e}"))?;
            let limits = adapter.limits();
            let descriptor = wgpu::DeviceDescriptor {
                required_limits: wgpu::Limits {
                    max_storage_buffer_binding_size: limits.max_storage_buffer_binding_size,
                    max_buffer_size: limits.max_buffer_size,
                    ..Default::default()
                },
                ..Default::default()
            };
            let (device, queue) = antitone_gpu::submission::request_device(&adapter, &descriptor)
                .await
                .map_err(|e| format!("Bayer GPU device: {e}"))?;
            Ok(Self::new(&device, &queue, 3 << 30))
        })
    }

    /// Handles and submission authority must belong to the same device/queue.
    /// The allowance bounds GPU buffers, readback and input staging. Multi-strip
    /// development also assembles a host RGBG16 image before publishing.
    pub fn new(
        device: &wgpu::Device,
        queue: &antitone_gpu::submission::Queue,
        working_bytes: u64,
    ) -> Self {
        Self {
            device: device.clone(),
            queue: queue.clone(),
            working_bytes,
            programs: Mutex::new(None),
        }
    }

    pub fn demosaic(
        &self,
        image: &mut [[u16; 4]],
        width: u32,
        height: u32,
        pattern: [u8; 4],
    ) -> Result<(), String> {
        let plan = Plan::new(
            width,
            height,
            image.len(),
            pattern,
            &self.device.limits(),
            self.working_bytes,
        )?;
        // Hold the device workspace slot through readback. A failed initialization
        // does not turn a transient allocation error into a permanent failure.
        let mut slot = self
            .programs
            .lock()
            .map_err(|_| "demosaic execution failed")?;
        let programs = match &*slot {
            Some(programs) => programs,
            None => slot.insert(self.create_programs()?),
        };
        let scopes = [
            wgpu::ErrorFilter::Validation,
            wgpu::ErrorFilter::OutOfMemory,
            wgpu::ErrorFilter::Internal,
        ]
        .map(|filter| self.device.push_error_scope(filter));
        let result = self
            .workspace(programs, &plan.layout, image, TRANSFER_BYTES)
            .and_then(|workspace| {
                plan.reconstruct(image, |strip| {
                    self.execute(programs, &plan.layout, &workspace, strip, TRANSFER_BYTES)
                })
            });
        let mut error = None;
        for scope in scopes.into_iter().rev() {
            if let Some(found) = pollster::block_on(scope.pop()) {
                error = Some(found.to_string());
            }
        }
        if let Some(error) = error {
            return Err(error);
        }
        // Mapping and all GPU errors are resolved before the sole write to the caller's image.
        result?.publish(image)
    }

    fn create_programs(&self) -> Result<Programs, String> {
        let scopes = [
            wgpu::ErrorFilter::Validation,
            wgpu::ErrorFilter::OutOfMemory,
            wgpu::ErrorFilter::Internal,
        ]
        .map(|filter| self.device.push_error_scope(filter));
        let entries: Vec<_> = (0..=STORAGE_BUFFERS as u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: if binding == 0 {
                        wgpu::BufferBindingType::Uniform
                    } else {
                        wgpu::BufferBindingType::Storage {
                            read_only: binding == 1,
                        }
                    },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        let layout = self
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("Bayer DHT"),
                entries: &entries,
            });
        let pipeline_layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("Bayer DHT"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
        let shader = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("Bayer DHT"),
                source: wgpu::ShaderSource::Wgsl(include_str!("dht.wgsl").into()),
            });
        let pipelines = STAGES
            .iter()
            .map(|entry| {
                self.device
                    .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some(entry),
                        layout: Some(&pipeline_layout),
                        module: &shader,
                        entry_point: Some(entry),
                        compilation_options: Default::default(),
                        cache: None,
                    })
            })
            .collect();
        let mut error = None;
        for scope in scopes.into_iter().rev() {
            if let Some(found) = pollster::block_on(scope.pop()) {
                error = Some(found.to_string());
            }
        }
        match error {
            Some(error) => Err(error),
            None => Ok(Programs { layout, pipelines }),
        }
    }

    fn workspace(
        &self,
        programs: &Programs,
        layout: &Layout,
        image: &[[u16; 4]],
        transfer_bytes: u64,
    ) -> Result<Workspace, String> {
        let uniform = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("DHT parameters"),
                contents: bytemuck::cast_slice(&layout.parameters(image)),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let buffers: Vec<_> = layout
            .sizes
            .iter()
            .map(|&size| {
                self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("DHT working storage"),
                    size,
                    usage: wgpu::BufferUsages::STORAGE
                        | wgpu::BufferUsages::COPY_SRC
                        | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        }];
        entries.extend(
            buffers
                .iter()
                .enumerate()
                .map(|(i, b)| wgpu::BindGroupEntry {
                    binding: i as u32 + 1,
                    resource: b.as_entire_binding(),
                }),
        );
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("DHT frame"),
            layout: &programs.layout,
            entries: &entries,
        });
        let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("DHT readback"),
            size: layout.image_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // Initialize scratch once in bounded submissions. Every pass rewrites its
        // live region, including the padding used by neighbouring invocations.
        for buffer in &buffers[1..] {
            self.transfer_batches(buffer.size(), transfer_bytes, |encoder, offset, size| {
                encoder.clear_buffer(buffer, offset, Some(size));
                Ok(())
            })?;
        }
        Ok(Workspace {
            buffers,
            group,
            readback,
        })
    }

    fn execute(
        &self,
        programs: &Programs,
        layout: &Layout,
        workspace: &Workspace,
        image: &[[u16; 4]],
        transfer_bytes: u64,
    ) -> Result<Frame, String> {
        let buffers = &workspace.buffers;
        self.transfer_batches(
            buffers[0].size(),
            transfer_bytes,
            |encoder, offset, size| {
                // Explicit staging keeps this copy off wgpu's pending-write list, where it could
                // otherwise become part of an unrelated window submission.
                let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("DHT upload staging"),
                    size,
                    usage: wgpu::BufferUsages::MAP_WRITE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: true,
                });
                {
                    let mut mapped = staging
                        .slice(..)
                        .get_mapped_range_mut()
                        .map_err(|error| error.to_string())?;
                    layout.pack_mosaic(
                        image,
                        offset as usize / 2,
                        mapped.slice(..).into_chunks().0,
                    );
                }
                staging.unmap();
                encoder.copy_buffer_to_buffer(&staging, 0, &buffers[0], offset, size);
                Ok(())
            },
        )?;

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Bayer DHT"),
            });
        for (stage, pipeline) in STAGES.iter().zip(&programs.pipelines) {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(stage),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &workspace.group, &[]);
            let [x, y] = layout.dispatch;
            pass.dispatch_workgroups(x, y, 1);
        }
        self.submit_batch(encoder)?;

        self.transfer_batches(
            layout.image_bytes,
            transfer_bytes,
            |encoder, offset, size| {
                encoder.copy_buffer_to_buffer(
                    &buffers[7],
                    offset,
                    &workspace.readback,
                    offset,
                    size,
                );
                Ok(())
            },
        )?;
        let mut frame = Frame {
            readback: workspace.readback.clone(),
            mapping: false,
        };
        let (send, receive) = mpsc::sync_channel(1);
        frame
            .readback
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = send.send(result);
            });
        frame.mapping = true;
        self.await_callback(receive)?
            .map_err(|error| error.to_string())?;
        Ok(frame)
    }

    fn transfer_batches(
        &self,
        bytes: u64,
        batch_bytes: u64,
        mut record: impl FnMut(&mut wgpu::CommandEncoder, u64, u64) -> Result<(), String>,
    ) -> Result<(), String> {
        for offset in (0..bytes).step_by(batch_bytes as usize) {
            let size = (bytes - offset).min(batch_bytes);
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("DHT transfer"),
                });
            record(&mut encoder, offset, size)?;
            self.submit_batch(encoder)?;
        }
        Ok(())
    }

    fn submit_batch(&self, encoder: wgpu::CommandEncoder) -> Result<(), String> {
        let (send, receive) = mpsc::sync_channel(1);
        self.queue
            .submit_with_completion([encoder.finish()], move || {
                let _ = send.send(());
            });
        self.await_callback(receive)
    }

    fn await_callback<T>(&self, receive: mpsc::Receiver<T>) -> Result<T, String> {
        // A blocking wgpu poll can hold a device lock needed by surface presentation.
        // Drive callbacks here as well as in the host so DHT does not depend on redraws.
        loop {
            self.device
                .poll(wgpu::PollType::Poll)
                .map_err(|error| error.to_string())?;
            match receive.recv_timeout(Duration::from_millis(1)) {
                Ok(result) => return Ok(result),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(error) => return Err(error.to_string()),
            }
        }
    }
}

struct Frame {
    readback: wgpu::Buffer,
    mapping: bool,
}

impl Frame {
    fn copy_rows(&self, first: usize, image: &mut [[u16; 4]]) -> Result<(), String> {
        let mapped = self
            .readback
            .slice(..)
            .get_mapped_range()
            .map_err(|e| e.to_string())?;
        let offset = first * 8;
        let dst = bytemuck::cast_slice_mut(image);
        dst.copy_from_slice(&mapped[offset..offset + dst.len()]);
        Ok(())
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        if self.mapping {
            self.readback.unmap();
        }
    }
}

#[cfg(test)]
mod tests;
