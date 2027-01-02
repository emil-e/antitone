//! Plan common raster producers without combining the deliveries themselves.
use super::*;
use std::collections::{HashMap, VecDeque};

// Bound extra outputs held across deliveries separately from scheduled producer
// slots. Neither limit estimates the total live memory of a run.
const SHARED_BYTES: u64 = 96 << 20;
const PRODUCER_BYTES: u64 = 1 << 30;

pub(in crate::evaluation) enum Window {
    Independent(Plan),
    Shared {
        producers: Vec<(Plan, SuppliedImage)>,
        deliveries: VecDeque<Plan>,
    },
}

fn cells(region: Rect) -> u64 {
    u64::from(region.width) * u64::from(region.height)
}

impl Job {
    pub(in crate::evaluation) fn consider_groups(&self) -> bool {
        // Extra submissions and longer first deliveries aren't worthwhile on
        // small outputs. Explicit caller inputs already establish raster cuts.
        cells(self.region) >= 2 * 1024 * 1024 && self.supplied.is_empty()
    }

    fn producer(&self, value: &Value, region: Rect) -> Option<Plan> {
        let tiling = Tiling {
            tile: [region.width, region.height],
        };
        if value.shape() != value::Shape::Pixel
            || value.source().is_some()
            || cells(region) > SHARED_BYTES / 16
            || !unit::single_unit(value, region, tiling).ok()?
        {
            return None;
        }
        let job = Job {
            root: value.clone(),
            region,
            tiling,
            ..self.clone()
        };
        let plan = job.admitted(region)?;
        if plan.scheduled_bytes() > PRODUCER_BYTES || plan.requires_production(value).ok()? {
            return None;
        }
        Some(plan)
    }

    fn admitted(&self, region: Rect) -> Option<Plan> {
        let plan = self.probe(region).ok()?;
        Executor::admit(self.limits.as_ref()?, &plan).ok()?;
        Some(plan)
    }

    pub(in crate::evaluation) fn plan_window(
        &self,
        regions: &[Rect],
        combined: Rect,
        mut reserve: impl FnMut(&Value, Rect) -> Option<SuppliedImage>,
    ) -> Option<Window> {
        let input = self.root.unary_input()?;
        if cells(combined) < 512 * 512 || input.source().is_some() {
            return None;
        }
        let demands = self.overlap(regions, combined)?;
        // Leave already-served deliveries alone, even if several stored
        // pieces could be gathered into a larger raster. A deeper hit can
        // still leave expensive deferred work. Only group that case if the
        // same operand is available for the combined demand too.
        let mut probed = std::collections::HashSet::new();
        for demand in demands.values().filter(|d| d.value.source().is_none()) {
            let stored = |r| {
                Stored::find(self.materializations(), &[], &demand.value, r)
                    .ok()
                    .map(|result| result.is_some())
            };
            for &(region, read) in &demand.separate {
                if !stored(read)? {
                    continue;
                }
                if demand.value.same_capture(&self.root) || !stored(demand.region)? {
                    return None;
                }
                if probed.insert(region) {
                    let plan = self.probe(region).ok()?;
                    if plan.deferred_work()? != Deferred::IncludesSingleUnit {
                        // Only the next delivery can use this probe immediately.
                        // Don't pin later cache entries across independent blocks.
                        return (region == regions[0]).then_some(Window::Independent(plan));
                    }
                }
            }
        }

        let coverage = |v: &Value| demands.get(&v.pointer()).map(|d| d.region);
        let region = coverage(input)?;
        let plan = self.producer(input, region)?;

        // If combining would defer an otherwise single-unit calculation, try
        // moving the cut before a join. Its two inputs can share the same operand
        // over different extents, e.g. a neighbourhood and the original pixels.
        let mut producers = Vec::new();
        let deferred = plan.deferred_work()?;
        if deferred == Deferred::IncludesSingleUnit {
            let (field, operand) = input.inputs().iter().find_map(|field| {
                let operand = field.unary_input()?;
                input
                    .inputs()
                    .iter()
                    .any(|v| v.same_capture(operand))
                    .then_some((field, operand))
            })?;
            let result = coverage(field)?;
            let support = coverage(operand)?;
            if !support.contains_region(result)
                || support == result
                || cells(support) + cells(result) > SHARED_BYTES / 16
            {
                return None;
            }
            let first = self.producer(operand, support)?;
            let pixels = reserve(operand, support)?;
            let shared = self.clone().with_supplied(Arc::from([pixels.clone()]));
            let second = shared.producer(field, result)?;
            if !second.uses(&pixels.image) {
                return None;
            }
            producers.push((first, pixels));
            producers.push((second, reserve(field, result)?));
        } else {
            // Acquire partitioned inputs incrementally for the first window
            // instead of front-loading all their submissions. Only try this
            // when the cache could hold those pixels between deliveries;
            // otherwise the overlap would have to be recomputed.
            if let Deferred::Partitioned(bytes) = deferred
                && combined.x == self.region.x
                && combined.y == self.region.y
                && self.materializations()?.allows_retention(bytes)
            {
                return None;
            }
            producers.push((plan, reserve(input, region)?));
        }

        // Supplying a raster can change fusion. Check the actual bindings and
        // device limits for every consumer before executing any extra work.
        let images = producers.iter().map(|(_, image)| image.clone()).collect();
        let shared = self.clone().with_supplied(images);
        let mut deliveries = VecDeque::new();
        for &region in regions {
            let plan = shared.admitted(region)?;
            if !shared.supplied.iter().all(|image| plan.uses(&image.image)) {
                return None;
            }
            deliveries.push_back(plan);
        }
        Some(Window::Shared {
            producers,
            deliveries,
        })
    }

    fn overlap(
        &self,
        regions: &[Rect],
        combined: Rect,
    ) -> Option<HashMap<value::CaptureId, Coverage>> {
        // Ask the graph about the combined output, rather than inventing a
        // bounding box for sparse reads. Require a declared covering read for
        // each operand, including those reached through more than one branch.
        let mut demands = HashMap::new();
        for demand in sharing::demands(&self.root, combined)? {
            let region = demand.containing()?;
            demands.insert(
                demand.value.pointer(),
                Coverage {
                    value: demand.value,
                    region,
                    separate: Vec::new(),
                },
            );
        }
        for &region in regions {
            for demand in sharing::demands(&self.root, region)? {
                let rect = demand.containing()?;
                let whole = demands.get_mut(&demand.value.pointer())?;
                if !whole.region.contains_region(rect) {
                    return None;
                }
                whole.separate.push((region, rect));
            }
        }

        // Count each operand once per delivery. Require at least 30% less
        // coverage somewhere upstream to repay the extra work and lost fusion.
        let mut saving = false;
        for demand in demands.values() {
            let separate = demand.separate.iter().map(|&(_, r)| cells(r)).sum::<u64>();
            if separate < cells(demand.region) {
                return None;
            }
            saving |= 10 * u128::from(cells(demand.region)) <= 7 * u128::from(separate);
        }
        if !saving {
            return None;
        }

        Some(demands)
    }
}

struct Coverage {
    value: Value,
    region: Rect,
    separate: Vec<(Rect, Rect)>,
}

#[derive(PartialEq)]
enum Deferred {
    None,
    Partitioned(u64),
    IncludesSingleUnit,
}

impl Plan {
    fn deferred_work(&self) -> Option<Deferred> {
        let mut bytes = 0u64;
        for work in self.tiles.iter().flat_map(|t| &t.fragment.work) {
            if let Work::Produce { image, output } = work
                && image.source().is_none()
            {
                if unit::single_unit(image, output.region, Tiling::for_input(output.region)).ok()? {
                    return Some(Deferred::IncludesSingleUnit);
                }
                bytes = bytes.checked_add(cells(output.region).checked_mul(16)?)?;
            }
        }
        Some(if bytes == 0 {
            Deferred::None
        } else {
            Deferred::Partitioned(bytes)
        })
    }

    fn uses(&self, supplied: &Arc<ImageValue>) -> bool {
        for tile in &self.tiles {
            for slot in &tile.slots {
                if let Storage::ResidentBuffer(image)
                | Storage::Image {
                    pixels: Some(image),
                    ..
                } = slot
                    && Arc::ptr_eq(image, supplied)
                {
                    return true;
                }
            }
            for work in &tile.fragment.work {
                let (Work::Compute { bindings, .. } | Work::Render { bindings, .. }) = work else {
                    continue;
                };
                for (_, binding) in bindings {
                    if let Binding::Shared(Shared::Image { image, .. }) = binding
                        && Arc::ptr_eq(image, supplied)
                    {
                        return true;
                    }
                }
            }
        }
        false
    }
}
