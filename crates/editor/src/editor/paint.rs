//! Connect GPU previews and scopes to the desktop paint callbacks.

#[path = "paint/image.rs"]
mod image;
#[path = "paint/scope.rs"]
mod scope;

pub use image::ImagePaint;
pub use scope::ScopePaint;
