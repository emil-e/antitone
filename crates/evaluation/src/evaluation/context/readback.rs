//! Bounded host delivery of image blocks evaluated by the common worker.
use antitone_gpu::allocation::DeviceAllocationExt;

use super::*;
use std::{sync::mpsc, time::Duration};

#[cfg(test)]
mod tests;

impl Context {
    /// Deliver row-major float pixels on the requested image grid, one bounded block at a time.
    /// The callback owns reduction/collection, not publication: discard partial results on error
    /// or cancellation. One readback block is retained in addition to evaluation scratch.
    /// This worker-side operation submits and waits; never call it during paint.
    pub fn read(
        &self,
        queue: &antitone_gpu::submission::Queue,
        evaluation: &Demand,
        cancelled: impl Fn() -> bool,
        mut consume: impl FnMut(CellRegion, &[[f32; 4]]) -> Result<(), Error>,
    ) -> Result<Option<WorkCounts>, Error> {
        self.read_many(
            queue,
            std::slice::from_ref(evaluation),
            cancelled,
            |_, region, values| consume(region, values),
        )
    }

    /// Deliver bounded blocks tagged by demand index. Requests can interleave:
    /// identical regions of one capture share each readback, not a collected
    /// copy of the result. Discard partial results on cancellation or failure.
    pub fn read_many(
        &self,
        queue: &antitone_gpu::submission::Queue,
        demands: &[Demand],
        cancelled: impl Fn() -> bool,
        mut consume: impl FnMut(usize, CellRegion, &[[f32; 4]]) -> Result<(), Error>,
    ) -> Result<Option<WorkCounts>, Error> {
        let working = RunWorkingSet::default();
        let mut total = WorkCounts::default();
        // Keep only a short window of patch indices. A neighbouring patch
        // may share a single transfer, but never read through a sparse gap.
        let mut pending = std::collections::VecDeque::new();
        let mut upcoming = 0..demands.len();
        loop {
            pending.extend(upcoming.by_ref().take(4 - pending.len()));
            let Some(index) = pending.pop_front() else {
                break;
            };
            if cancelled() {
                return Ok(None);
            }
            let demand = &demands[index];
            let pair = pending.iter().enumerate().find_map(|(slot, &other)| {
                let merged = self.combined_patch(demand, &demands[other])?;
                Some((slot, other, merged))
            });
            if let Some((slot, other, merged)) = pair {
                let mut delivered = false;
                let result = self.read_in(
                    queue,
                    &merged,
                    (&cancelled, &|| {}),
                    working.clone(),
                    |region, pixels| {
                        delivered = true;
                        for i in [index, other] {
                            if cancelled() {
                                break;
                            }
                            let bounds = demands[i].bounds();
                            if bounds == region {
                                consume(i, region, pixels)?;
                            } else {
                                let patch = crop(region, pixels, bounds);
                                consume(i, bounds, &patch)?;
                            }
                        }
                        Ok(())
                    },
                );
                match result {
                    Ok(Some(stats)) => {
                        pending.remove(slot);
                        total.include(stats);
                        continue;
                    }
                    Ok(None) => return Ok(None),
                    Err(Error::EvaluationLimit(_) | Error::GpuOutOfMemory(_)) if !delivered => {}
                    Err(error) => return Err(error),
                }
            }
            let evaluation = self.stream_demand(demand)?;
            let Some(stats) = self.read_in(
                queue,
                &evaluation,
                (&cancelled, &|| {}),
                working.clone(),
                |region, pixels| consume(index, region, pixels),
            )?
            else {
                return Ok(None);
            };
            total.include(stats);
        }
        Ok((!cancelled()).then_some(total))
    }

    fn combined_patch(&self, a: &Demand, b: &Demand) -> Option<Demand> {
        if !a.image().same_capture(b.image()) {
            return None;
        }
        let (left, right) = (a.bounds(), b.bounds());
        let overlap = super::unit::intersection(left, right)?;
        let x = left.x.min(right.x);
        let y = left.y.min(right.y);
        let union = CellRegion::new(
            [x, y],
            [
                x.abs_diff(left.right().max(right.right())),
                y.abs_diff(left.bottom().max(right.bottom())),
            ],
        );
        let cells = |r: CellRegion| u64::from(r.width) * u64::from(r.height);
        if cells(union) != cells(left) + cells(right) - cells(overlap) {
            return None;
        }
        let merged = self
            .stream_demand(&Demand::region(a.image().clone(), union).ok()?)
            .ok()?;
        if merged.job.tiling().tile != [union.width, union.height] {
            return None;
        }
        // Don't replace a hit on either patch with a cold larger acquisition.
        if union != overlap {
            for region in [left, right] {
                if Stored::find(Some(&self.products), &[], a.image(), region)
                    .ok()?
                    .is_some()
                {
                    return None;
                }
            }
        }
        Some(merged)
    }

    pub(super) fn read_in(
        &self,
        queue: &antitone_gpu::submission::Queue,
        evaluation: &Demand,
        (cancelled, progress): (&dyn Fn() -> bool, &dyn Fn()),
        working: RunWorkingSet,
        mut consume: impl FnMut(CellRegion, &[[f32; 4]]) -> Result<(), Error>,
    ) -> Result<Option<WorkCounts>, Error> {
        let scope = evaluation
            .job
            .materializations()
            .cloned()
            .unwrap_or_else(|| self.materializations());
        let worker = Worker {
            context: self,
            queue,
            scope: &scope,
            working: &working,
            cancelled,
            progress,
        };
        let mut total = WorkCounts::default();
        let host =
            match worker.host_image(evaluation.job.image(), evaluation.job.region(), &mut total) {
                Err(Error::Cancelled) if cancelled() => return Ok(None),
                value => value?,
            };
        if let Some((region, image)) = host {
            let values = image.as_host().expect("host image delivery");
            for block in tiled_units(evaluation.job.region(), evaluation.job.tiling().tile)? {
                if cancelled() {
                    return Ok(None);
                }
                consume(block, &crop(region, values, block))?;
            }
            return Ok((!cancelled()).then_some(total));
        }
        working.finish_gpu()?;
        let mut stream = worker.readback_stream(evaluation.clone())?;
        let mut readback = Readback::default();
        while stream.next_region().is_some() {
            progress();
            let work = stream.next_block(None, |run, plan, started| {
                super::production::admit_plan(evaluation, plan, &self.device.limits())?;
                readback.deliver(worker, &mut run.executor, plan, started, &mut consume)
            });
            match work {
                Ok(work) => total.include(work),
                Err(Error::Cancelled) if cancelled() => return Ok(None),
                Err(error) => return Err(error),
            }
        }
        Ok((!cancelled()).then_some(total))
    }
}

fn crop(region: CellRegion, pixels: &[[f32; 4]], block: CellRegion) -> Vec<[f32; 4]> {
    let mut result = Vec::with_capacity(block.width as usize * block.height as usize);
    for y in block.y..block.bottom() {
        let start = region.index([block.x, y]);
        result.extend_from_slice(&pixels[start..start + block.width as usize]);
    }
    result
}

#[derive(Default)]
struct Readback {
    buffer: Option<wgpu::Buffer>,
}

impl Readback {
    fn deliver(
        &mut self,
        worker: Worker<'_>,
        executor: &mut Executor,
        plan: &Plan,
        started: &mut bool,
        mut consume: impl FnMut(CellRegion, &[[f32; 4]]) -> Result<(), Error>,
    ) -> Result<Option<WorkCounts>, Error> {
        let mut total = WorkCounts::default();
        if plan.tiles.len() != 1 {
            return Err(Error::InvalidParameter(
                "host delivery requires one bounded evaluation block",
            ));
        }

        let bytes = u64::from(plan.region.width) * u64::from(plan.region.height) * 16;
        let tile = &plan.tiles[0];
        let storage = &tile.fragment.resources[tile.result.resource.0];
        let available = match storage {
            Storage::ResidentBuffer(image) => image.as_buffer().map_or(0, |buffer| buffer.size()),
            storage => storage.bytes(),
        };
        if available < bytes {
            return Err(Error::InvalidParameter(
                "host float delivery requires a complete RGBA buffer",
            ));
        }

        if self
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.size() < bytes)
        {
            self.buffer = Some(worker.context.device.try_create_buffer(
                &wgpu::BufferDescriptor {
                    label: Some("bounded image-query readback"),
                    size: bytes,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                },
            )?);
            diagnostics::work_buffer_created(bytes);
            total.buffers_allocated(1);
        }
        let buffer = self.buffer.as_ref().unwrap();
        let (send, receive) = mpsc::channel();

        let Some(stats) = worker.context.run_sink(
            executor,
            worker.queue,
            plan,
            (worker.cancelled, worker.progress),
            Delivery::to_sink(Sink {
                encode: |encoder: &mut wgpu::CommandEncoder,
                         image: PlannedImage,
                         pixels: &wgpu::Buffer| {
                    if image.region != plan.region {
                        return Err(Error::InvalidParameter(
                            "host delivery differs from its evaluation block",
                        ));
                    }
                    if pixels.size() < bytes
                        || !pixels.usage().contains(wgpu::BufferUsages::COPY_SRC)
                    {
                        return Err(Error::InvalidParameter(
                            "host float delivery requires a readable RGBA buffer",
                        ));
                    }

                    *started = true;
                    encoder.copy_buffer_to_buffer(pixels, 0, buffer, 0, bytes);
                    Ok(())
                },
                submitted: || {
                    let send = send.clone();
                    buffer
                        .slice(..bytes)
                        .map_async(wgpu::MapMode::Read, move |result| {
                            let _ = send.send(result);
                        });
                },
            }),
        )?
        else {
            return Ok(None);
        };

        receive
            .recv_timeout(Duration::from_secs(2))
            .map_err(|_| Error::Gpu("image-query readback callback timed out".into()))?
            .map_err(|error| Error::Gpu(error.to_string()))?;
        let mapped = buffer
            .get_mapped_range(..bytes)
            .map_err(|error| Error::Gpu(error.to_string()))?;
        let result = consume(plan.region, bytemuck::cast_slice(&mapped));
        drop(mapped);
        buffer.unmap();
        result?;

        total.include(stats);
        Ok(Some(total))
    }
}
