//! Concrete operation implementations. Geometry and GPU bodies stay out of the planner.

use super::CellRegion as Rect;
use super::*;

pub fn source(source: Arc<dyn Source>) -> Value {
    Value::from_operation(source.domain(), None, SourceOp(source))
}

/// Restrict the result region without resampling or hiding upstream calculations.
pub fn window(input: Value, bounds: CellRegion) -> Result<Value, Error> {
    if !input.domain().contains_region(bounds) {
        return Err(Error::InvalidParameter(
            "image window exceeds its input domain",
        ));
    }
    if input.domain().bounds == Some(bounds) {
        return Ok(input);
    }
    Ok(Value::from_operation(
        Domain {
            bounds: Some(bounds),
            ..input.domain()
        },
        Some(input),
        Window,
    ))
}
struct Window;
impl Operation for Window {
    fn reads(&self, region: CellRegion) -> Result<Vec<crate::evaluation::Read>, Error> {
        Ok(vec![crate::evaluation::Read::new(0, region)])
    }
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("image window"))
    }
    fn calculation(
        self: std::sync::Arc<Self>,
        inputs: &[crate::evaluation::value::Value],
        domain: Domain,
        output: CellRegion,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, Error> {
        let inputs = crate::evaluation::value::Calculation::references(inputs);
        value::Calculation::window(domain, output, inputs[0].request(output)?).map(Some)
    }
}

struct SourceOp(Arc<dyn Source>);

impl Operation for SourceOp {
    fn source(&self) -> Option<Arc<dyn Source>> {
        Some(self.0.clone())
    }

    fn key(&self) -> Option<RetainedKey> {
        self.0.identity()
    }

    fn reads(&self, _: Rect) -> Result<Vec<crate::evaluation::Read>, Error> {
        Ok(Vec::new())
    }

    fn work_units(&self, demand: Rect, _: Tiling) -> Result<WorkUnits, Error> {
        demand.validate()?;
        match self.0.acquisition_tile() {
            Some(tile) => super::unit::aligned_units(self.0.domain().finite()?, demand, tile),
            None => Ok(Box::new(std::iter::once(demand))),
        }
    }

    fn calculation(
        self: std::sync::Arc<Self>,
        _: &[crate::evaluation::value::Value],
        _: Domain,
        output: CellRegion,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, Error> {
        value::Calculation::from_source(self.0.clone(), output).map(Some)
    }
}

pub fn pointwise(input: Value, function: Function) -> Value {
    value::pointwise(input, value::Operation::shader_function(None, function))
        .expect("a pointwise function has pointwise access")
}
