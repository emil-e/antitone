//! Immutable image graphs, bounded evaluation and GPU result ownership.

// Test codegen can exhaust the default budget tracing wgpu's recursive resource types.
#![cfg_attr(test, recursion_limit = "256")]

pub mod evaluation;
pub use evaluation::*;

#[cfg(test)]
#[path = "../../../tests/support/authored_operations.rs"]
mod authored_operations;
#[cfg(test)]
#[path = "../../../tests/support/evaluation_gpu.rs"]
mod evaluation_gpu;
#[cfg(test)]
#[path = "../../../tests/support/numeric_key.rs"]
mod numeric_fixture;
#[cfg(test)]
#[path = "../../../tests/support/streamed_values.rs"]
mod streamed_values;
#[cfg(test)]
#[path = "../../../tests/support/value_plate.rs"]
mod value_plate;
