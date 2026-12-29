//! Retention estimates follow work that ran, not the graph that could have run.
use super::ImageValue;
use std::{sync::Arc, time::Duration};

/// Cost of producing one result, including any newly materialized inputs.
/// Work on transient storage belongs to its enclosing result.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Cost {
    own: u64,
    total: u64,
    materialized_bytes: u64,
    assembly_work: Option<u64>,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum Estimate {
    Assembled,
    Computed(u64),
}

impl Cost {
    // Rough nanosecond-scale weights, not GPU timings. Account for fixed launch
    // cost and distinguish parallel compute, host transfer and device copies
    // without waiting for the GPU or requiring timestamp support.
    pub fn dispatch(groups: [u32; 3], workgroup_size: [u32; 3], sampling_work: u64) -> u64 {
        let lanes = groups
            .into_iter()
            .chain(workgroup_size)
            .map(u64::from)
            .fold(1, u64::saturating_mul);
        10_000u64.saturating_add(lanes.saturating_mul(sampling_work.max(1)))
    }

    pub fn upload(bytes: u64) -> u64 {
        // Host staging includes filling the transfer buffers. A large upload
        // is substantially slower than a single linear pass over resident data.
        10_000 + bytes / 4
    }

    const COPY_BYTES_PER_UNIT: u64 = 128;

    pub fn copy(bytes: u64) -> u64 {
        bytes / Self::COPY_BYTES_PER_UNIT
    }

    pub fn assemble(&mut self, bytes: u64) {
        let work = Self::copy(bytes);
        self.add(work);
        self.include_assembly(work);
    }

    fn include_assembly(&mut self, work: u64) {
        let assembly = self.assembly_work.get_or_insert(0);
        *assembly = assembly.saturating_add(work);
    }

    pub fn kernel(&mut self, elapsed: Duration) {
        // Input reads, including temporary GPU work, are not kernel time.
        self.own = 0;
        self.assembly_work = None;
        self.add(elapsed.as_nanos().try_into().unwrap_or(u64::MAX));
    }

    pub fn add(&mut self, work: u64) {
        self.own = self.own.saturating_add(work);
        self.total = self.total.saturating_add(work);
    }

    pub fn include(&mut self, other: Self) {
        if let Some(work) = other.assembly_work {
            self.include_assembly(work);
        }
        self.own = self.own.saturating_add(other.own);
        self.total = self.total.saturating_add(other.total);
        self.materialized_bytes = self
            .materialized_bytes
            .saturating_add(other.materialized_bytes);
    }

    /// Close a production boundary. Only total work and the physical storage
    /// it produced roll up to the consumer, never the input's exclusive cost.
    pub fn materialize(&mut self, image: &ImageValue) {
        let bytes = image.bytes().unwrap_or_default();
        let storage = self.materialized_bytes.saturating_add(bytes);
        // A rectangular binding copied from independently reusable units is
        // redundant storage. Its consumer still benefits from all upstream work.
        let estimate = if self.assembly_work == Some(self.own) {
            Estimate::Assembled
        } else if self.total == 0 {
            Estimate::Computed(copy_density())
        } else {
            Estimate::Computed(per_byte(self.own, bytes).max(per_byte(self.total, storage)))
        };
        if image.estimate.set(estimate).is_ok() {
            self.materialized_bytes = storage;
        }
        self.assembly_work = None;
        self.own = 0;
    }
}

impl ImageValue {
    pub(super) fn uploaded(image: Arc<Self>) -> Arc<Self> {
        let mut cost = Cost::default();
        cost.add(Cost::upload(image.bytes().unwrap_or_default()));
        cost.materialize(&image);
        image
    }

    pub(super) fn density(&self) -> u64 {
        match self.estimate.get() {
            Some(Estimate::Computed(density)) => *density,
            _ => copy_density(),
        }
    }
}

// Use the cost of a device copy when there is no separate production
// estimate, including externally supplied pixels.
fn copy_density() -> u64 {
    per_byte(1, Cost::COPY_BYTES_PER_UNIT)
}

// Fixed-point work per byte keeps sub-unit costs distinct even for large images.
fn per_byte(work: u64, bytes: u64) -> u64 {
    let scaled = (u128::from(work) << 16) / u128::from(bytes.max(1));
    u64::try_from(scaled).unwrap_or(u64::MAX).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_charges_new_storage_once_and_keeps_exclusive_work_local() {
        let input = ImageValue::host(vec![[0.; 4]; 12]);
        let result = ImageValue::host(vec![[0.; 4]; 4]);
        let mut production = Cost::default();
        production.add(120);
        production.materialize(&input);
        let original = input.density();
        production.materialize(&input);
        assert_eq!(input.density(), original);

        let mut consumer = Cost::default();
        consumer.include(production);
        consumer.add(8);
        consumer.materialize(&result);
        // 128 units across 256 new bytes, not 128 across the final 64.
        assert_eq!(result.density(), per_byte(1, 2));
        assert!(result.density() < original);

        let compact = ImageValue::host(vec![[0.; 4]; 4]);
        consumer.add(64);
        consumer.materialize(&compact);
        assert_eq!(compact.density(), per_byte(1, 1));
    }

    #[test]
    fn input_acquisition_is_not_charged_as_cpu_kernel_time() {
        let input = ImageValue::host(vec![[0.; 4]; 12]);
        let output = ImageValue::host(vec![[0.; 4]; 4]);
        let mut cost = Cost::default();
        cost.add(1);
        cost.materialize(&input);
        cost.add(40);
        cost.kernel(Duration::from_nanos(64));
        cost.materialize(&output);
        assert_eq!(output.density(), per_byte(1, 1));
    }
}
