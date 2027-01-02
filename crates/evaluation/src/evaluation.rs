//! Captured image nodes, operation planning and bounded GPU evaluation.

#[cfg(test)]
mod authoring_tests;

#[cfg(test)]
mod boundary_tests;

#[cfg(test)]
mod execution_integration_tests;
#[cfg(test)]
mod planner_contract_tests;

mod allocations;
pub use allocations::Allocations;

mod cache;
mod cell_region;
pub use cell_region::CellRegion;

mod compilation;
use compilation::Compilation;
mod context;
mod cost;
use cost::Cost;

#[cfg(test)]
mod context_tests;

mod contract;
pub mod diagnostics;
mod error;
mod unit;
pub mod value;
mod worker;
mod working;
pub use unit::*;
pub(crate) use working::RunWorkingSet;

#[cfg(test)]
pub(crate) use crate::numeric_fixture;
pub(crate) use cache::RetainedBuffer;
pub use cache::RetainedKey;
#[cfg(any(test, feature = "test-fixtures"))]
pub use context::RecordedImage;
pub use context::{BlockProbe, InputLayoutChanges, Scanlines};
pub use context::{CachePolicy, Context, Demand};
pub use context::{Completion, GpuImage};
#[cfg(test)]
pub(crate) use context::{Production, Worker};
#[cfg(any(test, feature = "test-fixtures"))]
pub use context::{Region, Traversal};
pub use execute::{Sink, WorkCounts};
pub use plan::Tiling;

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod dependency_tests;
#[cfg(test)]
mod unit_runtime_tests;

mod execute;

#[cfg(test)]
pub(crate) use execute::read as read_buffer;

#[cfg(test)]
mod fusion_tests;

mod materializations;
mod materialized;
mod supplied;
use materialized::Stored;
pub use supplied::SuppliedImage;

pub(crate) use materializations::BufferImage;
pub use materializations::{
    Image, ImageBacking, ImageFormat, ImageFuture, ImageLayout, ImageValue, Materializations,
};

mod operators;

mod plan;

mod external_input;
#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
pub(crate) use external_input::writable_input as raster_input;
pub use external_input::{borrowed_input, writable_input};

mod sampling;

#[cfg(test)]
mod tests;

pub use contract::*;
pub use error::{DependencyFailure, Error};
use execute::Delivery;
pub use execute::{ComputeTimestamps, Recorded};
pub(crate) use execute::{Executor, Programs};
pub use operators::window;
pub use operators::{pointwise, source};
pub(crate) use plan::{Job, Plan, Policy, Tile};
pub(crate) use sampling::{Access, SampleInput, Sampled};
use std::sync::Arc;
pub use value::Value;

#[cfg(test)]
fn test_device() -> (wgpu::Device, antitone_gpu::submission::Queue) {
    pollster::block_on(async {
        let adapter = antitone_gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        antitone_gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    })
}
