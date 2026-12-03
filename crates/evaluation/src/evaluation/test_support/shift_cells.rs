use super::super::*;

/// Test callable that translates integer cells and extends the input's actual edge.
pub(in crate::evaluation) fn shift_cells(input: Value, output: Domain, delta: [i32; 2]) -> Value {
    let source = input.domain().finite().unwrap();
    Value::from_operation(output, [input], Shift { source, delta })
}

#[derive(Clone, Copy, Hash, PartialEq, Debug)]
struct Shift {
    source: CellRegion,
    delta: [i32; 2],
}

impl Shift {
    fn input_region(&self, output: CellRegion) -> CellRegion {
        let axis = |min, max, offset, low, high| {
            (
                i32::clamp(min + offset, low, high),
                i32::clamp(max + offset, low, high),
            )
        };
        let (left, right) = axis(
            output.x,
            output.right() - 1,
            self.delta[0],
            self.source.x,
            self.source.right() - 1,
        );
        let (top, bottom) = axis(
            output.y,
            output.bottom() - 1,
            self.delta[1],
            self.source.y,
            self.source.bottom() - 1,
        );
        CellRegion::new(
            [left, top],
            [(right - left + 1) as u32, (bottom - top + 1) as u32],
        )
    }
}

impl Operation for Shift {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(*self))
    }

    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, self.input_region(output))])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        output: CellRegion,
        _: Tiling,
    ) -> Result<Option<value::Calculation>, Error> {
        let input = value::Calculation::input(inputs[0].request(self.input_region(output))?);
        let op = value::Operation::new(
            "translated test samples",
            *self,
            "struct Shift { edges: vec4i, delta: vec4i }
            fn pixel(p:vec2i, position:vec2f, shift:Shift)->vec4f {
                return input_0(clamp(p + shift.delta.xy, shift.edges.xy, shift.edges.zw));
            }",
            "pixel",
            value::Access::Neighborhood,
        )
        .with_uniform(
            "Shift",
            &[
                [
                    self.source.x,
                    self.source.y,
                    self.source.right() - 1,
                    self.source.bottom() - 1,
                ],
                [self.delta[0], self.delta[1], 0, 0],
            ],
        );
        value::Calculation::new(domain, output, vec![input], op).map(Some)
    }
}
