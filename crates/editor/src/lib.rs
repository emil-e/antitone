// Debug test codegen can exhaust the default budget tracing wgpu's resource types.
#![cfg_attr(test, recursion_limit = "256")]

use antitone::*;

mod acquisition;
pub mod application;
mod canvas;
pub mod editor;
mod inference;
pub mod paint;
pub mod platform;
mod thumbnails;
pub mod viewport;

#[cfg(test)]
mod background;
#[cfg(test)]
#[path = "../../../tests/support/output.rs"]
mod export_fixture;
#[cfg(test)]
#[path = "../../../tests/support/panasonic_fixture.rs"]
mod panasonic_fixture;
#[cfg(test)]
mod preview_readback;
#[cfg(test)]
mod project_fixtures;
#[cfg(test)]
#[path = "../../../tests/support/raw_fixture.rs"]
mod raw_fixture;
#[cfg(test)]
#[path = "../../../tests/support/sony_fixture.rs"]
mod sony_fixture;
#[cfg(test)]
#[path = "../../../tests/support/working_precision.rs"]
mod working_precision;

#[cfg(all(test, target_os = "macos"))]
#[path = "../../../tests/support/cache_observation/mod.rs"]
mod cache_observation;
#[cfg(test)]
#[path = "../../../tests/support/dng_fixture.rs"]
mod dng_fixture;
#[cfg(all(test, target_os = "macos"))]
#[path = "../../../tests/support/exposure_fixture.rs"]
mod exposure_fixture;
#[cfg(test)]
#[path = "../../../tests/support/fixture_path.rs"]
mod fixture_path;
#[cfg(all(test, target_os = "macos"))]
#[path = "../../../tests/support/ocio.rs"]
mod ocio;
#[cfg(test)]
#[path = "../../../tests/support/preview_fixture.rs"]
mod preview_fixture;
#[cfg(all(test, target_os = "macos"))]
#[path = "../../../tests/support/reference_export.rs"]
mod reference_export;
#[cfg(test)]
#[path = "../../../tests/support/render_fixture.rs"]
mod render_fixture;
