//! Codec-independent bounded original-sample execution and destination-only readback.

use super::{OutputBlock, Request, SampleEncoding};
#[cfg(test)]
use crate::rendering::OutputTarget;
use crate::rendering::display_pack::{self, Depth, Packer};
#[cfg(all(test, target_os = "macos"))]
use crate::scan::LoadedCapture;
use crate::{Error, evaluation};

#[cfg(feature = "export")]
use crate::export_timing::timed;

#[cfg(not(feature = "export"))]
macro_rules! timed {
    ($stage:ident, $body:expr) => {
        $body
    };
}

// Independent region oracle for partition and reconstruction tests.
#[cfg(test)]
pub(crate) const TILE: [u32; 2] = [128; 2];

#[cfg(test)]
pub(crate) type RenderBlock<'a> = dyn FnMut([u32; 2], [u32; 2]) -> Result<OutputBlock, Error> + 'a;

#[cfg(feature = "export")]
pub(crate) type NextBlock<'a> =
    dyn FnMut() -> Result<Option<(evaluation::CellRegion, OutputBlock)>, Error> + 'a;

#[cfg(all(test, target_os = "macos", feature = "export"))]
type Timestamps = std::cell::RefCell<Option<crate::gpu::timestamp_ledger::TimestampProbe>>;

type Encode<'a> = dyn FnMut(
        &mut wgpu::CommandEncoder,
        evaluation::CellRegion,
        &wgpu::Buffer,
    ) -> Result<(), evaluation::Error>
    + 'a;

pub(crate) type Complete<'a> = dyn FnMut() -> Result<(), Error> + 'a;

#[cfg(test)]
use crate::{
    frame_raster::FrameRaster,
    geometry::{Composition, FramePoint, SourceRegion},
};
#[cfg(test)]
use wgpu::util::DeviceExt;

#[cfg(all(test, target_os = "macos"))]
mod film_tests;

#[cfg(all(test, target_os = "macos"))]
mod intent_tests;

#[cfg(test)]
mod unit_fixture;
#[cfg(test)]
pub(crate) use unit_fixture::{Mapping, Unit};

/// Bounded readback and optional target encoding after reconstruction.
pub(super) struct Reconstructor {
    #[cfg(test)]
    context: Option<evaluation::Context>,
    #[cfg(test)]
    output: Option<wgpu::Buffer>,
    readback: wgpu::Buffer,
    display: Option<(Packer, wgpu::Buffer)>,
}

impl Reconstructor {
    #[cfg(test)]
    pub fn new(device: &wgpu::Device) -> Result<Self, Error> {
        let mut reconstruction = Self::new_output(device, SampleEncoding::LinearFloat, TILE)?;
        let bytes = u64::from(TILE[0]) * u64::from(TILE[1]) * 16;
        let output = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("bounded reconstructed destination"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        reconstruction.context = Some(evaluation::Context::new(
            device,
            evaluation::CachePolicy { generated_bytes: 0 },
        ));
        reconstruction.output = Some(output);
        Ok(reconstruction)
    }

    fn new_output(
        device: &wgpu::Device,
        encoding: SampleEncoding,
        [width, height]: [u32; 2],
    ) -> Result<Self, Error> {
        let cells = u64::from(width) * u64::from(height);
        let display = match encoding {
            SampleEncoding::LinearFloat => None,
            SampleEncoding::Rgb8(target) => Some((target, Depth::Eight)),
            SampleEncoding::Rgb16(target) => Some((target, Depth::Sixteen)),
        };
        let bytes = cells * display.map_or(16, |(_, depth)| depth.bytes_per_pixel());
        let display = display
            .map(|(target, depth)| {
                let packer = Packer::new(device, target, depth)?;
                let packed = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("bounded packed display samples"),
                    size: bytes,
                    usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
                    mapped_at_creation: false,
                });
                Ok::<_, Error>((packer, packed))
            })
            .transpose()?;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("destination-only reconstruction readback"),
            size: bytes,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Ok(Self {
            #[cfg(test)]
            context: None,
            #[cfg(test)]
            output: None,
            readback,
            display,
        })
    }

    #[cfg(test)]
    fn encode(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        unit: &Unit,
        texture: &wgpu::Texture,
        working: &wgpu::Buffer,
    ) -> Result<(), Error> {
        crate::reconstruction::encode_supplied(
            self.context.as_ref().unwrap(),
            encoder,
            (
                texture,
                working,
                unit.mapping.space[0] == 0,
                [unit.mapping.sizes[0], unit.mapping.sizes[1]],
            ),
            self.output.as_ref().unwrap(),
            (
                crate::evaluation::CellRegion::new(
                    [0, 0],
                    [unit.mapping.sizes[2], unit.mapping.sizes[3]],
                ),
                crate::reconstruction::Mapping {
                    start: [unit.mapping.origin[0], unit.mapping.origin[1]].map(f64::from),
                    axes: [
                        [unit.mapping.dx[0], unit.mapping.dx[1]],
                        [unit.mapping.dy[0], unit.mapping.dy[1]],
                    ]
                    .map(|a| a.map(f64::from)),
                },
            ),
            unit.support
                .as_deref()
                .filter(|_| unit.mapping.space[1] != 0),
        )?;
        self.encode_pixels(
            device,
            encoder,
            self.output.as_ref().unwrap(),
            unit.mapping.sizes[2] * unit.mapping.sizes[3],
        )
    }

    fn encode_pixels(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        pixels: &wgpu::Buffer,
        count: u32,
    ) -> Result<(), Error> {
        let output = if let Some((packer, packed)) = &self.display {
            packer.encode(device, encoder, pixels, packed, count)?;
            packed
        } else {
            pixels
        };
        encoder.copy_buffer_to_buffer(
            output,
            0,
            &self.readback,
            0,
            u64::from(count) * self.bytes_per_pixel(),
        );
        Ok(())
    }

    fn bytes_per_pixel(&self) -> u64 {
        self.display
            .as_ref()
            .map_or(16, |(packer, _)| packer.depth.bytes_per_pixel())
    }

    #[cfg(test)]
    fn read(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
        extent: [u32; 2],
    ) -> Result<Vec<[f32; 4]>, Error> {
        // Shader tests inspect raw failure markers; consumers receive validated blocks.
        match self.read_raw_output(device, submission, extent)? {
            OutputBlock::Linear(pixels) => Ok(pixels),
            _ => Err(Error::Gpu(
                "expected linear reconstruction test output".into(),
            )),
        }
    }

    #[cfg(test)]
    fn read_output(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
        extent: [u32; 2],
    ) -> Result<OutputBlock, Error> {
        let block = self.read_raw_output(device, submission, extent)?;
        block.validate()?;
        Ok(block)
    }

    #[cfg(test)]
    fn read_raw_output(
        &self,
        device: &wgpu::Device,
        submission: wgpu::SubmissionIndex,
        extent: [u32; 2],
    ) -> Result<OutputBlock, Error> {
        let rx = self.arm(extent);
        timed!(
            DeviceWait,
            device.poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(std::time::Duration::from_secs(10))
            })
        )
        .map_err(|e| Error::Gpu(e.to_string()))?;
        self.mapped_output(extent, rx)
    }

    fn deliver(
        &self,
        device: &wgpu::Device,
        extent: [u32; 2],
        #[cfg(all(test, target_os = "macos", feature = "export"))] timestamps: &Timestamps,
        deliver: impl FnOnce(
            evaluation::Sink<&mut Encode<'_>, &mut dyn FnMut()>,
        ) -> Result<evaluation::WorkCounts, evaluation::Error>,
    ) -> Result<(OutputBlock, evaluation::WorkCounts), Error> {
        let mut receiver = None;
        let counts = deliver(evaluation::Sink {
            encode: &mut |encoder, image, pixels| {
                self.encode_pixels(device, encoder, pixels, image.width * image.height)?;
                #[cfg(all(test, target_os = "macos", feature = "export"))]
                if let Some(probe) = timestamps.borrow_mut().as_mut() {
                    probe.resolve(encoder);
                    probe.submitting();
                }
                Ok(())
            },
            submitted: &mut || {
                receiver = Some(self.arm(extent));
                #[cfg(all(test, target_os = "macos", feature = "export"))]
                if let Some(probe) = timestamps.borrow_mut().as_mut() {
                    probe.arm();
                }
            },
        })?;
        let pixels = timed!(
            TileAccess,
            self.mapped_output(extent, receiver.expect("submitted destination readback"))
        )?;
        pixels.validate()?;
        #[cfg(all(test, target_os = "macos", feature = "export"))]
        if let Some(probe) = timestamps.borrow_mut().as_mut() {
            probe.complete(device)?;
        }
        Ok((pixels, counts))
    }

    fn arm(
        &self,
        extent: [u32; 2],
    ) -> std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>> {
        let bytes = u64::from(extent[0]) * u64::from(extent[1]) * self.bytes_per_pixel();
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        timed!(
            MapArm,
            self.readback
                .map_async(wgpu::MapMode::Read, 0..bytes, move |result| {
                    let _ = tx.send(result);
                })
        );

        rx
    }

    fn mapped_output(
        &self,
        extent: [u32; 2],
        rx: std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    ) -> Result<OutputBlock, Error> {
        let bytes = u64::from(extent[0]) * u64::from(extent[1]) * self.bytes_per_pixel();
        rx.recv_timeout(std::time::Duration::from_secs(2))
            .map_err(|e| Error::Gpu(e.to_string()))?
            .map_err(|e| Error::Gpu(e.to_string()))?;
        let result = timed!(
            ReadbackCopy,
            self.readback
                .get_mapped_range(0..bytes)
                .map(|mapped| match &self.display {
                    Some((packer, _)) => match packer.depth {
                        Depth::Eight => OutputBlock::Rgb8 {
                            target: packer.target,
                            pixels: display_pack::unpack8(bytemuck::cast_slice(&mapped)),
                        },
                        Depth::Sixteen => OutputBlock::Rgb16 {
                            target: packer.target,
                            pixels: display_pack::unpack16(bytemuck::cast_slice(&mapped)),
                        },
                    },
                    None =>
                        OutputBlock::Linear(bytemuck::cast_slice::<u8, [f32; 4]>(&mapped).to_vec()),
                })
                .map_err(|e| Error::Gpu(e.to_string()))
        );
        timed!(ReadbackUnmap, self.readback.unmap());
        result
    }
}

#[cfg(all(feature = "export", test, target_os = "macos"))]
#[derive(Default)]
pub(crate) struct Stats {
    pub source_pixels: u64,
    pub destination_pixels: u64,
    pub submissions: u64,
    pub readback_bytes: u64,
    pub buffer_allocations: u64,
    pub generated_initializations: u64,
    pub planned_input_layout_changes: u64,
    pub look_payload_bytes: u64,
}

#[cfg(all(feature = "export", not(all(test, target_os = "macos"))))]
#[derive(Default)]
pub(crate) struct Stats {}

fn demand(request: Request) -> Result<evaluation::Demand, Error> {
    if crate::geometry::source_region(request.definition.domain().finite()?)?
        != request.composition.area()
        || request.definition.domain().grid != evaluation::Grid::axis_aligned([0.; 2], [1.; 2])
    {
        return Err(Error::InvalidParameter(
            "original calculation and output source grid differ",
        ));
    }
    let size = request.composition.size();
    let domain = evaluation::Domain {
        bounds: Some(crate::evaluation::CellRegion::new([0, 0], size)),
        grid: evaluation::Grid {
            coverage: 8,
            ..evaluation::Grid::from(crate::frame_raster::FrameRaster::full(request.composition)?)
        },
    };
    let root = crate::reconstruction::reconstruct_complete(request.definition, domain)?;
    Ok(evaluation::Demand::full(root)?)
}

#[cfg(test)]
pub(crate) fn execute(
    context: &evaluation::Context,
    queue: &crate::gpu::submission::Queue,
    request: Request,
    sink: impl FnOnce(&mut RenderBlock<'_>, &mut Complete<'_>) -> Result<(), Error>,
    check: impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    execute_blocks(context, queue, request, TILE, sink, check)
}

#[cfg(test)]
pub(crate) fn execute_blocks(
    context: &evaluation::Context,
    queue: &crate::gpu::submission::Queue,
    request: Request,
    capacity: [u32; 2],
    sink: impl FnOnce(&mut RenderBlock<'_>, &mut Complete<'_>) -> Result<(), Error>,
    mut check: impl FnMut() -> Result<(), Error>,
) -> Result<(), Error> {
    check()?;
    let checks = std::cell::RefCell::new(check);
    let check = || (checks.borrow_mut())();
    let encoding = request.encoding;
    let mut traversal = context.test_traversal(queue, demand(request)?, capacity, || {
        check().map_err(Into::into)
    })?;
    let device = context.device();
    let reconstruction = Reconstructor::new_output(device, encoding, capacity)?;
    let mut complete = check;
    sink(
        &mut |origin, extent| {
            let region = [origin[0], origin[1], extent[0], extent[1]].try_into()?;
            let (pixels, _) = reconstruction.deliver(
                device,
                extent,
                #[cfg(all(target_os = "macos", feature = "export"))]
                &Default::default(),
                |sink| traversal.deliver(region, sink, Default::default()),
            )?;
            check()?;
            Ok(pixels)
        },
        &mut complete,
    )
}

#[cfg(feature = "export")]
pub(crate) fn execute_scanlines(
    context: &evaluation::Context,
    queue: &crate::gpu::submission::Queue,
    request: Request,
    max_rows: u32,
    sink: impl FnOnce(u32, &mut NextBlock<'_>, &mut Complete<'_>) -> Result<(), Error>,
    mut check: impl FnMut() -> Result<(), Error>,
) -> Result<Stats, Error> {
    check()?;
    let device = context.device();
    let checks = std::cell::RefCell::new(check);
    let check = || (checks.borrow_mut())();
    #[cfg(all(test, target_os = "macos"))]
    let look_payload_bytes = crate::photographic::stages::look::applied_luts(&request.definition)
        .iter()
        .map(|lut| lut.byte_len())
        .sum();
    let encoding = request.encoding;
    let mut stream = context.scanlines(queue, demand(request)?, max_rows, || {
        check().map_err(Into::into)
    })?;
    let reconstruction = timed!(
        Setup,
        Reconstructor::new_output(device, encoding, stream.capacity())
    )?;
    #[cfg(all(test, target_os = "macos"))]
    let mut stats = Stats {
        look_payload_bytes,
        ..Default::default()
    };
    #[cfg(not(all(test, target_os = "macos")))]
    let stats = Stats::default();
    #[cfg(all(test, target_os = "macos"))]
    let mut input_layouts = evaluation::InputLayoutChanges::default();
    #[cfg(all(test, target_os = "macos"))]
    let clock = crate::gpu_export::observation_clock::timebase();
    #[cfg(all(test, target_os = "macos"))]
    let timestamps = std::cell::RefCell::new(
        clock
            .clone()
            .map(|clock| crate::gpu::timestamp_ledger::TimestampProbe::new(device, clock)),
    );
    sink(
        stream.band_height(),
        &mut || {
            let Some(region) = stream.next_region() else {
                return Ok(None);
            };
            let extent = [region.width, region.height];
            #[cfg(not(all(test, target_os = "macos")))]
            let probe = evaluation::BlockProbe::default();
            #[cfg(all(test, target_os = "macos"))]
            let queries = timestamps
                .borrow()
                .as_ref()
                .map(|p| {
                    p.processing_queries()
                        .map(|(set, begin)| (set.clone(), begin))
                })
                .transpose()?;
            #[cfg(all(test, target_os = "macos"))]
            let probe = evaluation::BlockProbe {
                input_layouts: Some(&mut input_layouts),
                timestamps: queries.as_ref().map(|(queries, begin)| {
                    evaluation::ComputeTimestamps {
                        queries,
                        begin: *begin,
                    }
                }),
            };

            let (pixels, _executed) = reconstruction.deliver(
                device,
                extent,
                #[cfg(all(test, target_os = "macos"))]
                &timestamps,
                |sink| stream.deliver(sink, probe),
            )?;
            check()?;
            #[cfg(all(test, target_os = "macos"))]
            {
                stats.source_pixels += _executed.source_cells;
                stats.destination_pixels += u64::from(extent[0]) * u64::from(extent[1]);
                stats.submissions += _executed.submissions as u64;
                stats.buffer_allocations += _executed.buffer_allocations as u64;
                stats.generated_initializations += _executed.initializations as u64;
                stats.planned_input_layout_changes = input_layouts.count();
                stats.readback_bytes +=
                    u64::from(extent[0]) * u64::from(extent[1]) * reconstruction.bytes_per_pixel();
            }
            Ok(Some((region, pixels)))
        },
        &mut || {
            #[cfg(all(test, target_os = "macos"))]
            {
                if let Some(probe) = timestamps.borrow_mut().as_mut() {
                    probe.flush(device, queue)?;
                }
                if let Some(clock) = &clock {
                    clock.require_valid()?;
                }
            }
            check()
        },
    )?;
    #[cfg(all(test, target_os = "macos"))]
    {
        if let Some(probe) = timestamps.borrow().as_ref() {
            probe.stats.report();
        }
        println!(
            "export_area source_pixels={} destination_pixels={} submissions={} readback_bytes={} job_look_payload_bytes={} evaluation_buffer_allocations={} generated_initializations={}",
            stats.source_pixels,
            stats.destination_pixels,
            stats.submissions,
            stats.readback_bytes,
            stats.look_payload_bytes,
            stats.buffer_allocations,
            stats.generated_initializations
        );
    }
    Ok(stats)
}

#[cfg(all(test, target_os = "macos"))]
mod tests;
