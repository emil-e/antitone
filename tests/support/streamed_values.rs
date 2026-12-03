//! Shared authored sources and calculation steps for exercising bounded execution.

use crate::evaluation::*;
use crate::numeric_fixture::NumericKey;
use CellRegion as Rect;
use std::sync::{Arc, Mutex};

struct Pixels {
    domain: Domain,
    values: Arc<Vec<[f32; 4]>>,
    reads: Arc<Mutex<Vec<Rect>>>,
}
impl Source for Pixels {
    fn domain(&self) -> Domain {
        self.domain
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(NumericKey(self.values.clone())))
    }
    fn read(&self, region: Rect) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        self.reads.lock().unwrap().push(region);
        let mut values = Vec::new();
        for y in region.y..region.bottom() {
            let first = self.domain.finite().unwrap().index([region.x, y]);
            values.extend_from_slice(&self.values[first..first + region.width as usize]);
        }
        Ok(values)
    }
}
pub(crate) fn fixture(size: [u32; 2], values: Vec<[f32; 4]>) -> (Value, Arc<Mutex<Vec<Rect>>>) {
    let reads = Arc::new(Mutex::new(Vec::new()));
    (
        source(Arc::new(Pixels {
            domain: Domain {
                bounds: Some(crate::evaluation::CellRegion::new([0, 0], size)),
                grid: Grid::axis_aligned([0.; 2], [1.; 2]),
            },
            values: Arc::new(values),
            reads: reads.clone(),
        })),
        reads,
    )
}
#[derive(Debug, PartialEq, Hash)]
pub(crate) struct Square;
impl Operation for Square {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(Square))
    }
    fn reads(
        &self,
        region: Rect,
    ) -> Result<Vec<crate::evaluation::Read>, crate::evaluation::Error> {
        Ok(vec![crate::evaluation::Read::new(0, region)])
    }
    fn calculation(
        self: std::sync::Arc<Self>,
        inputs: &[crate::evaluation::value::Value],
        domain: Domain,
        output: CellRegion,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, crate::evaluation::Error> {
        let inputs = crate::evaluation::value::Calculation::references(inputs);
        let function = Function {
            code:
                "fn square(p: vec4f, position: vec2f) -> vec4f { return vec4f(p.rgb*p.rgb,p.w); }"
                    .into(),
            symbol: "square",
            bindings: vec![],
        };
        value::Calculation::new(
            domain,
            output,
            vec![inputs[0].request(output)?],
            value::Operation::pointwise_function("square authored samples", (), function),
        )
        .map(Some)
    }
}

// The same square with explicit natural units exercises producer assembly and sharing.
pub(crate) struct TiledSquare;
impl Operation for TiledSquare {
    fn key(&self) -> Option<RetainedKey> {
        Square.key()
    }
    fn work_units(&self, region: Rect, _: Tiling) -> Result<WorkUnits, crate::evaluation::Error> {
        tiled_units(region, [32, 32])
    }
    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        region: Rect,
        tiling: Tiling,
    ) -> Result<Option<value::Calculation>, crate::evaluation::Error> {
        Arc::new(Square).calculation(inputs, domain, region, tiling)
    }
}

struct GpuIdentity;
impl Operation for GpuIdentity {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("test GPU worker boundary"))
    }
    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        region: Rect,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, crate::evaluation::Error> {
        value::Calculation::new(
            domain,
            region,
            vec![value::Calculation::input(inputs[0].request(region)?)],
            value::Operation::new(
                "test GPU worker boundary",
                (),
                "fn pixel(p:vec2i,at:vec2f,value:vec4f)->vec4f { return value; }",
                "pixel",
                value::Access::Pointwise,
            ),
        )
        .map(Some)
    }
}
struct CpuIdentity;
impl Operation for CpuIdentity {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("test CPU worker boundary"))
    }
    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        region: Rect,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, crate::evaluation::Error> {
        value::Calculation::new(
            domain,
            region,
            vec![value::Calculation::input(inputs[0].request(region)?)],
            value::Operation::cpu("test CPU worker boundary", self.key(), self),
        )
        .map(Some)
    }
}
impl CpuKernel for CpuIdentity {
    fn run(
        &self,
        inputs: &[CpuImage],
        _: Rect,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<[f32; 4]>>, crate::evaluation::Error> {
        if cancelled() {
            return Ok(None);
        }
        Ok(Some(inputs[0].pixels.clone()))
    }
}
// GPU -> CPU -> GPU exercises real worker production and readback without changing samples.
pub(crate) fn cpu_boundary(input: Value) -> Value {
    let input = Value::from_operation(input.domain(), [input], GpuIdentity);
    Value::from_operation(input.domain(), [input], CpuIdentity)
}
