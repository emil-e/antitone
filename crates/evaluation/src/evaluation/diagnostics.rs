//! Opt-in observations of synchronous evaluation on the current thread.

use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug)]
pub enum Phase {
    Plan,
    Compile,
    SourceRead,
    SourceUpload,
    Submit,
    DeviceWait,
}

impl Phase {
    const ALL: [Self; 6] = [
        Self::Plan,
        Self::Compile,
        Self::SourceRead,
        Self::SourceUpload,
        Self::Submit,
        Self::DeviceWait,
    ];
}

#[derive(Clone, Copy, Default)]
pub struct Timing {
    pub elapsed: Duration,
    pub calls: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BufferAllocations {
    pub count: u64,
    pub bytes: u64,
}

/// Evaluator passes encoded and intermediate texture allocations made on this thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EncodedWork {
    pub compute_passes: u64,
    pub render_passes: u64,
    pub intermediate_textures: u64,
}

#[derive(Default)]
pub struct Measurements {
    timings: [Timing; Phase::ALL.len()],
    work_buffers: BufferAllocations,
    encoded: EncodedWork,
}

impl Measurements {
    pub fn phases(self) -> impl Iterator<Item = (Phase, Timing)> {
        Phase::ALL.into_iter().zip(self.timings)
    }

    /// Created evaluation work buffers and their requested sizes, not driver memory usage.
    /// Includes execution slots, unit state/results and query readback, not source uploads
    /// or consumer-owned storage.
    pub fn buffer_allocations(&self) -> BufferAllocations {
        self.work_buffers
    }

    pub fn encoded_work(&self) -> EncodedWork {
        self.encoded
    }
}

thread_local! {
    static ACTIVE: RefCell<Option<Measurements>> = const { RefCell::new(None) };
}

/// Record only work on this thread, without installing hooks on the device or queue.
pub fn record<T>(run: impl FnOnce() -> T) -> (T, Measurements) {
    ACTIVE.with_borrow_mut(|active| {
        assert!(active.is_none(), "evaluation diagnostics already active");
        *active = Some(Measurements::default());
    });

    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            ACTIVE.with_borrow_mut(Option::take);
        }
    }
    let _reset = Reset;
    let result = run();
    let measurements = ACTIVE.with_borrow_mut(Option::take).unwrap();
    (result, measurements)
}

fn observe(record: impl FnOnce(&mut Measurements)) {
    ACTIVE.with_borrow_mut(|active| {
        if let Some(measurements) = active {
            record(measurements);
        }
    });
}

pub(super) fn work_buffer_created(bytes: u64) {
    observe(|m| {
        m.work_buffers.count += 1;
        m.work_buffers.bytes += bytes;
    });
}

pub(super) fn compute_encoded() {
    observe(|m| m.encoded.compute_passes += 1);
}

pub(super) fn render_encoded() {
    observe(|m| m.encoded.render_passes += 1);
}

pub(super) fn intermediate_texture_created() {
    observe(|m| m.encoded.intermediate_textures += 1);
}

pub(super) fn measure<T>(phase: Phase, run: impl FnOnce() -> T) -> T {
    if !ACTIVE.with_borrow(Option::is_some) {
        return run();
    }
    let start = Instant::now();
    let result = run();
    let elapsed = start.elapsed();
    ACTIVE.with_borrow_mut(|active| {
        let timing = &mut active.as_mut().unwrap().timings[phase as usize];
        timing.elapsed += elapsed;
        timing.calls += 1;
    });
    result
}

/// Lower and validate the generated compute shaders without a device or source reads.
/// Returns the number of compute dispatch descriptions validated across the requested tiles.
pub fn validate_compute_shaders(
    image: super::Value,
    region: super::CellRegion,
    tiling: super::Tiling,
) -> Result<usize, super::Error> {
    use super::{Error, Job, Policy, Work};

    let job = Job::new(image, region, tiling)?.with_policy(Policy::Composed);
    let mut validated = 0;
    for plan in job.plans() {
        for tile in plan?.tiles {
            for work in tile.fragment.work {
                let Work::Compute { code, entry, .. } = work else {
                    continue;
                };
                let shader = naga::front::wgsl::parse_str(&code)
                    .map_err(|error| Error::Gpu(error.emit_to_string(&code)))?;
                naga::valid::Validator::new(
                    naga::valid::ValidationFlags::all(),
                    naga::valid::Capabilities::all(),
                )
                .validate(&shader)
                .map_err(|error| Error::Gpu(error.to_string()))?;
                if !shader
                    .entry_points
                    .iter()
                    .any(|point| point.name == entry && point.stage == naga::ShaderStage::Compute)
                {
                    return Err(Error::Gpu(format!("missing compute entry point {entry}")));
                }
                validated += 1;
            }
        }
    }
    Ok(validated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_is_scoped_and_unwinds_without_repeating_work() {
        let mut calls = 0;
        work_buffer_created(8);
        let (result, measurements) = record(|| {
            measure(Phase::Submit, || {
                calls += 1;
                work_buffer_created(16);
                work_buffer_created(64);
                Err::<(), _>("stop")
            })
        });
        assert_eq!(result, Err("stop"));
        assert_eq!(calls, 1);
        assert_eq!(measurements.timings[Phase::Submit as usize].calls, 1);
        assert_eq!(
            measurements.buffer_allocations(),
            BufferAllocations {
                count: 2,
                bytes: 80
            }
        );
        assert!(
            std::panic::catch_unwind(|| record(|| {
                work_buffer_created(4);
                panic!("interrupted diagnostic");
            }))
            .is_err()
        );
        let (_, empty) = record(|| measure(Phase::DeviceWait, || ()));
        assert_eq!(empty.buffer_allocations(), BufferAllocations::default());
        assert_eq!(empty.timings[Phase::Submit as usize].calls, 0);
        assert_eq!(empty.timings[Phase::DeviceWait as usize].calls, 1);
    }
}
