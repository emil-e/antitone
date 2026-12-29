use super::{
    Candidate,
    nomination::{self, Nomination},
};
use antitone::{
    evaluation::{Context, Value},
    geometry::SourceRegion,
    gpu::submission::Queue,
    photographic::camera,
    scan::CapturedSource,
};

/// Measure spots using the same uncorrected transmission and camera frame as Find dust.
/// Crop corners are in original source coordinates; returned points are active-relative.
pub fn candidates(
    source: &CapturedSource,
    context: &Context,
    queue: &Queue,
    corners: [[f64; 2]; 4],
    cancelled: impl Fn() -> bool + Sync,
) -> Result<Vec<Candidate>, String> {
    Ok(Photo::new(source, context, queue, &cancelled)?
        .nominate(corners)?
        .candidates)
}

pub(super) struct Photo<'a> {
    source: &'a CapturedSource,
    light: Value,
    context: &'a Context,
    queue: &'a Queue,
    cancelled: &'a (dyn Fn() -> bool + Sync),
}

impl<'a> Photo<'a> {
    pub fn new(
        source: &'a CapturedSource,
        context: &'a Context,
        queue: &'a Queue,
        cancelled: &'a (dyn Fn() -> bool + Sync),
    ) -> Result<Self, String> {
        Ok(Self {
            source,
            light: camera::camera_source(source).map_err(|error| error.to_string())?,
            context,
            queue,
            cancelled,
        })
    }

    pub fn read(&self, area: SourceRegion) -> Result<Vec<[f32; 4]>, String> {
        camera::read(
            self.context,
            self.queue,
            self.light.clone(),
            area,
            [area.width, area.height],
            self.cancelled,
        )
        .map_err(|error| error.to_string())
    }

    pub fn relative(&self, [x, y]: [u32; 2], [w, h]: [u32; 2]) -> Result<Vec<[f32; 4]>, String> {
        let area = self.source.area();
        self.read([area.x + x, area.y + y, w, h].into())
    }

    pub fn nominate(&self, corners: [[f64; 2]; 4]) -> Result<Nomination, String> {
        let area = self.source.area();
        let matrix = self.source.info().transforms.unity;
        nomination::nominate(
            [area.width, area.height],
            corners.map(|[x, y]| [x - f64::from(area.x), y - f64::from(area.y)]),
            |origin, size| self.relative(origin, size),
            |[r, g, b, _]| {
                matrix
                    .mul_vec3([r, g, b].map(f64::from).into())
                    .as_vec3()
                    .to_array()
            },
            self.cancelled,
        )
    }
}
