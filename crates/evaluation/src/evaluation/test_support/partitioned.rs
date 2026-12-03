use super::super::*;

/// Declare natural units without changing the wrapped operation's math.
pub(in crate::evaluation) fn partitioned(value: Value, size: [u32; 2]) -> Value {
    Value::from_operation(
        value.domain(),
        value.inputs().to_vec(),
        Partitioned {
            operation: value.operation().clone(),
            size,
        },
    )
}

struct Partitioned {
    operation: Arc<dyn Operation>,
    size: [u32; 2],
}

impl Operation for Partitioned {
    fn key(&self) -> Option<RetainedKey> {
        self.operation.key()
    }

    fn reads(&self, demand: CellRegion) -> Result<Vec<Read>, Error> {
        self.operation.reads(demand)
    }

    fn work_units(&self, demand: CellRegion, _: Tiling) -> Result<WorkUnits, Error> {
        tiled_units(demand, self.size)
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        region: CellRegion,
        budget: Tiling,
    ) -> Result<Option<value::Calculation>, Error> {
        self.operation
            .clone()
            .calculation(inputs, domain, region, budget)
    }
}
