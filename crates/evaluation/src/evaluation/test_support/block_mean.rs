//! An integer-grid operation for testing sampling and source residency, not a reconstruction oracle.

use super::super::*;

pub(in crate::evaluation) fn block_mean(input: Value, output: Domain, size: [u32; 2]) -> Value {
    capture(input, output, size, false)
}

pub(in crate::evaluation) fn owned_block_mean(
    input: Value,
    output: Domain,
    size: [u32; 2],
) -> Value {
    capture(input, output, size, true)
}

fn capture(input: Value, output: Domain, size: [u32; 2], scratch: bool) -> Value {
    let input_origin = input.domain().finite().unwrap();
    let output_origin = output.finite().unwrap();
    Value::from_operation(
        output,
        [input],
        BlockMean {
            mapping: Mapping {
                size,
                input_origin: [input_origin.x, input_origin.y],
                output_origin: [output_origin.x, output_origin.y],
            },
            scratch,
        },
    )
}

struct BlockMean {
    mapping: Mapping,
    scratch: bool,
}

#[derive(Clone, Copy, Hash, PartialEq, Debug)]
struct Mapping {
    size: [u32; 2],
    input_origin: [i32; 2],
    output_origin: [i32; 2],
}

impl Mapping {
    fn input_region(&self, output: CellRegion) -> CellRegion {
        let at = [output.x, output.y];
        CellRegion::new(
            std::array::from_fn(|i| {
                self.input_origin[i] + (at[i] - self.output_origin[i]) * self.size[i] as i32
            }),
            [output.width * self.size[0], output.height * self.size[1]],
        )
    }

    fn operation(self) -> value::Operation {
        value::Operation::new(
            "integer block mean test",
            self,
            include_str!("block_mean.wgsl"),
            "pixel",
            value::Access::Neighborhood,
        )
        .with_sampling_work(u64::from(self.size[0]) * u64::from(self.size[1]))
        .with_uniform(
            "Geometry",
            &[
                [
                    self.input_origin[0],
                    self.input_origin[1],
                    self.output_origin[0],
                    self.output_origin[1],
                ],
                [self.size[0] as i32, self.size[1] as i32, 0, 0],
            ],
        )
    }
}

impl Operation for BlockMean {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(self.mapping))
    }

    fn reads(&self, region: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, self.mapping.input_region(region))])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        region: CellRegion,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, Error> {
        let mapping = self.mapping;
        let source = value::Calculation::input(inputs[0].request(mapping.input_region(region))?);
        let source = if self.scratch {
            source.materialize_in_unit()?
        } else {
            source
        };
        value::Calculation::new(domain, region, vec![source], mapping.operation()).map(Some)
    }
}

/// One output cell with separately materialized contributions from equal strips.
pub(in crate::evaluation) fn striped_mean(input: Value, rows: u32) -> Value {
    let source = input.domain().finite().unwrap();
    assert!(source.height.is_multiple_of(rows));
    let output = Domain {
        bounds: Some([0, 0, 1, 1].into()),
        grid: Grid::axis_aligned([0.; 2], [f64::from(source.width), f64::from(source.height)]),
    };
    Value::from_operation(output, [input], Stripes { source, rows })
}

#[derive(Clone, Copy, Hash, PartialEq, Debug)]
struct Stripes {
    source: CellRegion,
    rows: u32,
}

impl Stripes {
    fn strips(&self) -> Result<WorkUnits, Error> {
        tiled_units(self.source, [self.source.width, self.rows])
    }
}

impl Operation for Stripes {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(*self))
    }

    fn reads(&self, _: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(self.strips()?.map(|region| Read::new(0, region)).collect())
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        region: CellRegion,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, Error> {
        let mut sum = None;
        let count = self.source.height / self.rows;
        for strip in self.strips()? {
            let source = value::Calculation::input(inputs[0].request(strip)?);
            let mapping = Mapping {
                size: [strip.width, strip.height],
                input_origin: [strip.x, strip.y],
                output_origin: [region.x, region.y],
            };
            let contribution =
                value::Calculation::new(domain, region, vec![source], mapping.operation())?
                    .materialize_in_unit()?;
            sum = Some(match sum.take() {
                None => contribution,
                Some(previous) => value::Calculation::new(
                    domain,
                    region,
                    vec![previous, contribution],
                    value::Operation::new(
                        "test stripe combine",
                        (),
                        "fn combine(p:vec2i, position:vec2f, left:vec4f, right:vec4f)->vec4f {
                            return vec4f(left.rgb + right.rgb, f32(u32(left.w) | u32(right.w)));
                        }",
                        "combine",
                        value::Access::Pointwise,
                    ),
                )?,
            });
        }
        value::Calculation::new(
            domain,
            region,
            vec![sum.unwrap()],
            value::Operation::new(
                "test stripe finish",
                count,
                "struct Count { parts: vec4u }
                fn finish(p:vec2i, position:vec2f, total:vec4f, count:Count)->vec4f {
                    return vec4f(total.rgb / f32(count.parts.x), f32(u32(total.w) | 8u));
                }",
                "finish",
                value::Access::Pointwise,
            )
            .with_uniform("Count", &[count, 0, 0, 0]),
        )
        .map(Some)
    }
}
