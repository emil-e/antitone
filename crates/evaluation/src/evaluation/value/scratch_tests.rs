use super::*;
use crate::evaluation::Operation as ImageOperation;

struct ScratchSource(Domain);

impl ScratchSource {
    fn pixel([x, y]: [i32; 2]) -> [f32; 4] {
        [
            x as f32 * 0.25 - 2.,
            y as f32 * 0.5 + 3.,
            x as f32 - y as f32,
            1.,
        ]
    }
}

impl Source for ScratchSource {
    fn domain(&self) -> Domain {
        self.0
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        assert!(self.0.contains_region(region));
        Ok((region.y..region.bottom())
            .flat_map(|y| (region.x..region.right()).map(move |x| Self::pixel([x, y])))
            .collect())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ScratchProbe {
    Shared,
    Terminal,
}

impl ScratchProbe {
    fn expression(input: &Value, output: CellRegion, stage: bool) -> Result<Calculation, Error> {
        let domain = input.domain();
        let range = output.expanded([2, 0], domain.bounds)?;
        let samples = Calculation::input(input.request(range)?);
        let samples = if stage {
            samples.materialize_in_unit()?
        } else {
            samples
        };
        let offset = |x: i32| CellRegion {
            x: output.x + x,
            ..output
        };
        let left = samples.request(offset(-1))?;
        let right = samples.request(offset(1))?;
        let pair = Calculation::new(
            domain,
            output,
            vec![left, right],
            Operation::new(
                "scratch probe pair",
                (),
                r#"fn pixel(p: vec2i, position: vec2f) -> array<vec4f, 2> {
                    return array<vec4f, 2>(input_0(p - vec2i(1, 0)), input_1(p + vec2i(1, 0)));
                }"#,
                "pixel",
                Access::Neighborhood,
            )
            .with_shape(Shape::Pair),
        )?;
        Calculation::new(
            domain,
            output,
            vec![pair],
            Operation::new(
                "scratch probe mean",
                (),
                r#"fn pixel(p: vec2i, position: vec2f, pair: array<vec4f, 2>) -> vec4f {
                    return 0.5 * (pair[0] + pair[1]);
                }"#,
                "pixel",
                Access::Pointwise,
            ),
        )
    }
}

impl ImageOperation for ScratchProbe {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(*self))
    }

    fn reads(&self, output: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(vec![Read::new(0, output.expanded([2, 0], None)?)])
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        _domain: Domain,
        output: CellRegion,
        _tiling: Tiling,
    ) -> Result<Option<Calculation>, Error> {
        match *self {
            Self::Shared => Self::expression(&inputs[0], output, true),
            Self::Terminal => {
                let coverage = self.reads(output)?[0].region;
                Calculation::input(inputs[0].request(coverage)?)
                    .materialize_in_unit()?
                    .request(output)
            }
        }
        .map(Some)
    }
}

#[test]
fn materialized_input_has_one_producer_for_distinct_subregion_reads() {
    check_scratch(ScratchProbe::Shared);
}

#[test]
fn a_narrow_terminal_read_preserves_the_full_scratch_write() {
    check_scratch(ScratchProbe::Terminal);
}

fn check_scratch(probe: ScratchProbe) {
    let (device, queue) = crate::evaluation::test_device();
    let domain = Domain {
        bounds: Some(CellRegion::new([-5, 3], [21, 15])),
        grid: Grid::axis_aligned([2., -1.], [0.5, 2.]),
    };
    let input = pointwise(
        source(Arc::new(ScratchSource(domain))),
        Operation::new(
            "scratch probe source transform",
            (),
            "fn scratch_probe_transform(p: vec2i, position: vec2f, value: vec4f) -> vec4f { return value * value; }",
            "scratch_probe_transform",
            Access::Pointwise,
        ),
    ).unwrap();
    let bounds = CellRegion::new([0, 6], [4, 2]);
    let ordinary = ScratchProbe::expression(&input, bounds, false).unwrap();
    let staged = ScratchProbe::expression(&input, bounds, true).unwrap();
    assert!(
        FunctionGraph::new(&ordinary).unwrap().is_some(),
        "control can fuse"
    );
    assert!(
        FunctionGraph::new(&staged).unwrap().is_none(),
        "callable compilation cannot cross the scratch boundary"
    );

    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let root = Value::from_operation(input.domain(), [input], probe);
    assert!(
        !crate::evaluation::unit::can_inline(&root, bounds, Tiling { tile: [4, 2] }, None,)
            .unwrap()
    );
    let query = context
        .request(
            root,
            Region {
                bounds,
                grid: domain.grid,
            },
            Tiling { tile: [4, 2] },
        )
        .unwrap();
    let plan = query.plans().next().unwrap().unwrap();
    let expected_producer = bounds.expanded([2, 0], None).unwrap();
    let producers = plan
        .tiles
        .iter()
        .flat_map(|tile| {
            tile.fragment.work.iter().filter_map(|work| {
                let Work::Compute { code, bindings, .. } = work else {
                    return None;
                };
                if !code.contains("scratch_probe_transform") {
                    return None;
                }
                let Some((_, Binding::Uniform(region))) =
                    bindings.iter().find(|(slot, _)| *slot == 22)
                else {
                    panic!("the transform should be linked into the scratch raster writer");
                };
                let Storage::Uniform(bytes) = &tile.fragment.resources[region.0] else {
                    unreachable!()
                };
                Some(bytes.to_vec())
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(
        producers,
        vec![bytemuck::bytes_of(&expected_producer.packed()).to_vec()]
    );

    let mut rendered = Vec::new();
    context
        .read(
            &queue,
            &query,
            || false,
            |region, pixels| {
                assert_eq!(region, bounds);
                rendered.extend_from_slice(pixels);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(rendered.len(), 8);
    for (i, actual) in rendered.into_iter().enumerate() {
        let [x, y] = [bounds.x + (i % 4) as i32, bounds.y + (i / 4) as i32];
        let expected = match probe {
            ScratchProbe::Shared => {
                let left = ScratchSource::pixel([x - 1, y]);
                let right = ScratchSource::pixel([x + 1, y]);
                std::array::from_fn(|channel| {
                    (left[channel].powi(2) + right[channel].powi(2)) * 0.5
                })
            }
            ScratchProbe::Terminal => ScratchSource::pixel([x, y]).map(|value| value.powi(2)),
        };
        assert_eq!(actual, expected);
    }
}
