//! Captured image nodes, operation planning and bounded GPU evaluation.

#[cfg(all(
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub(crate) mod acquire;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod acquire_tests;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod authoring_tests;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod boundary_tests;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod execution_integration_tests;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod reconstruction_integration_tests;

mod allocations;
pub(crate) use allocations::Allocations;

mod cache;
mod cell_region;
pub use cell_region::CellRegion;

mod context;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod context_tests;

mod contract;
mod unit;
pub mod value;
mod working;
pub use unit::*;
pub use working::RunWorkingSet;

pub(crate) use crate::float_hash::f64 as hash_f64;
pub(crate) use cache::RetainedBuffer;
pub use cache::RetainedKey;
#[cfg(test)]
pub(crate) mod numeric_fixture;
pub use context::{CachePolicy, Context, Evaluation, Production, Region, Worker};
#[cfg(all(feature = "render", feature = "raw", feature = "project"))]
pub(crate) use context::{EvaluationRun, ImageDelivery, PendingImages, RecordedImage};
pub use execute::{Sink, WorkCounts};
pub use plan::Tiling;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod contract_tests;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod dependency_tests;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod unit_runtime_tests;

mod execute;

#[cfg(test)]
pub(crate) use execute::read as read_buffer;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod fusion_tests;

mod materializations;
mod materialized;
mod supplied;
use materialized::Stored;
pub(crate) use supplied::SuppliedImage;

pub(crate) use materializations::BufferImage;
pub use materializations::{
    Image, ImageBacking, ImageFormat, ImageFuture, ImageLayout, ImageValue, Materializations,
};

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod native_tests;

mod operators;

mod plan;

mod external_input;
#[cfg(any(
    all(
        feature = "gpu",
        feature = "raw",
        feature = "project",
        feature = "render"
    ),
    all(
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
    )
))]
pub(crate) mod recorded_image;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
pub(crate) mod test_support;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod resident_camera_tests;

pub(crate) use external_input::borrowed_input;
#[cfg(test)]
pub(crate) use external_input::raster_input;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod production_tests;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod resource_tests;

mod sampling;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod tests;

#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
mod validation_tests;

use crate::Error;
pub use contract::*;
pub(crate) use execute::{Executor, Programs, Recorded};
pub(crate) use operators::window;
#[cfg(all(
    test,
    feature = "gpu",
    feature = "raw",
    feature = "project",
    feature = "render"
))]
use operators::{grade, interpret};
pub use operators::{pointwise, source};
pub(crate) use plan::{Job, Plan, Policy, Tile};
pub(crate) use sampling::{Access, SampleInput, Sampled};
use std::sync::Arc;
pub use value::Value;
