//! Connect GPU previews and scopes to the desktop paint callbacks.

mod image;
mod trace;

pub use image::ImagePaint;
pub(crate) use trace::{TraceDisplay, TracePaint};
