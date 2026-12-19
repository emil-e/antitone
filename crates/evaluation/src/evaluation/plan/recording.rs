//! Compile the region before resolving stored pixels. A hit can replace a complete
//! raster producer, but cannot split a shader or change which composition fits.
use super::*;
use std::ops::Range;

#[derive(Clone)]
pub(super) struct Recording {
    pub gpu: Fragment,
    pub boundaries: Boundaries,
}

#[derive(Clone, Default)]
pub(super) struct Boundaries(Vec<Boundary>);

#[derive(Clone)]
struct Boundary {
    value: Value,
    result: PlannedImage,
    work: Range<usize>,
}

#[derive(Clone, Copy)]
pub(super) struct Checkpoint {
    pub work: usize,
    resources: usize,
    boundaries: usize,
}

impl Recording {
    pub fn new(gpu: Fragment) -> Self {
        Self {
            gpu,
            boundaries: Boundaries::default(),
        }
    }

    pub fn checkpoint(&self) -> Checkpoint {
        Checkpoint {
            work: self.gpu.work.len(),
            resources: self.gpu.resources.len(),
            boundaries: self.boundaries.0.len(),
        }
    }

    pub fn rollback(&mut self, checkpoint: Checkpoint) {
        self.gpu.work.truncate(checkpoint.work);
        self.gpu.resources.truncate(checkpoint.resources);
        self.boundaries.0.truncate(checkpoint.boundaries);
    }

    pub fn boundary(&mut self, value: &Value, start: usize, result: PlannedImage) {
        if start < self.gpu.work.len() {
            self.boundaries.0.push(Boundary {
                value: value.clone(),
                result,
                work: start..self.gpu.work.len(),
            });
        }
    }

    pub fn finish(mut self, mut result: PlannedImage, job: &Job) -> Result<Plan, Error> {
        if let Some(scope) = &job.materializations {
            self.boundaries
                .resolve(&mut self.gpu, &mut result, scope, job)?;
        }
        Plan::from_work(self.gpu, result)
    }
}

impl Boundaries {
    pub fn append(&mut self, other: Self, offset: usize, resources: &[Resource]) {
        self.0.extend(other.0.into_iter().map(|mut boundary| {
            boundary.work.start += offset;
            boundary.work.end += offset;
            let resource = &mut boundary.result.resource;
            *resource = resources[resource.0];
            boundary
        }));
    }

    fn resolve(
        self,
        fragment: &mut Fragment,
        result: &mut PlannedImage,
        scope: &Materializations,
        job: &Job,
    ) -> Result<(), Error> {
        // Boundaries close in producer order. Walk back from consumers so a hit
        // skips all nested inputs. Shared reads live outside those ranges and
        // remain necessary only if a surviving consumer still names them.
        let mut live = vec![false; fragment.resources.len()];
        live[result.resource.0] = true;
        let mut cursor = fragment.work.len();
        let mut changed = false;
        for boundary in self.0.into_iter().rev() {
            if boundary.work.end > cursor {
                continue;
            }
            for work in &fragment.work[boundary.work.end..cursor] {
                for resource in work.resources() {
                    live[resource.0] = true;
                }
            }
            cursor = boundary.work.end;
            let replace = live[boundary.result.resource.0];
            let end = fragment.work.len();
            if replace && !boundary.bind(fragment, scope, job)? {
                continue;
            }
            let replacement = fragment.work.split_off(end);
            cursor = boundary.work.start;
            fragment.work.splice(boundary.work, replacement);
            changed = true;
        }
        if changed {
            compact(fragment, result)?;
        }
        Ok(())
    }
}

impl Boundary {
    fn bind(
        &self,
        fragment: &mut Fragment,
        scope: &Materializations,
        job: &Job,
    ) -> Result<bool, Error> {
        let region = self.result.region;
        let Some(stored) = Stored::find(Some(scope), &job.supplied, &self.value, region)? else {
            return Ok(false);
        };
        let output = self.value.output(region)?;
        if let Some(storage) = stored.buffer_storage(region, output.identity()) {
            fragment.resources[self.result.resource.0] = storage;
            return Ok(true);
        }

        // A texture, crop or multi-piece cover must present the same single
        // buffer argument as a freshly computed dependency.
        // Gathering is a layout conversion, not another cacheable result.
        // In particular, retaining expanded f32 crops duplicates a resident
        // integer camera texture at twice its size.
        let resources = fragment.resources.len();
        let start = fragment.work.len();
        let target = &mut fragment.resources[self.result.resource.0];
        let previous =
            std::mem::replace(target, Storage::Buffer(u64::from(self.result.cells()) * 16));
        stored.sample(fragment).materialize(fragment, self.result)?;
        if let Some(limits) = &job.limits
            && !fragment.work[start..]
                .iter()
                .all(|work| bindings_fit(work, limits))
        {
            fragment.resources[self.result.resource.0] = previous;
            fragment.resources.truncate(resources);
            fragment.work.truncate(start);
            return Ok(false);
        }
        Ok(true)
    }
}

// Removed producers can leave scratch, constants and image owners behind.
// Only surviving references should participate in physical slot allocation.
fn compact(fragment: &mut Fragment, result: &mut PlannedImage) -> Result<(), Error> {
    let mut used = vec![false; fragment.resources.len()];
    used[result.resource.0] = true;
    for work in &fragment.work {
        for resource in work.resources() {
            used[resource.0] = true;
        }
    }
    let mut mapping = Vec::with_capacity(used.len());
    let mut next = 0;
    fragment.resources.retain(|_| {
        let keep = used[mapping.len()];
        mapping.push(Resource(next));
        next += usize::from(keep);
        keep
    });
    result.resource = mapping[result.resource.0];
    let work = std::mem::take(&mut fragment.work);
    values::append_mapped(fragment, work, mapping)
}
