use super::*;

struct Constant(f32);
impl Source for Constant {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(CellRegion::new([0, 0], [4, 2])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new((
            "constant definition witness",
            self.0.to_bits(),
        )))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        Ok(vec![
            [self.0, self.0, self.0, 0.];
            (region.width * region.height) as usize
        ])
    }
}
#[test]
fn a_definition_needs_no_upstream_planning_to_supply_its_own_region() {
    struct Unplanned;
    impl crate::evaluation::Operation for Unplanned {
        fn work_units(&self, _: CellRegion, _: Tiling) -> Result<WorkUnits, Error> {
            panic!("a definition matching itself must not author work")
        }
    }

    let domain = Constant(0.).domain();
    let value = Value::from_operation(domain, [], Unplanned);
    let requested = CellRegion::new([1, 0], [2, 2]);
    assert_eq!(
        value
            .regions_for(&value.clone(), requested, budget(requested))
            .unwrap(),
        [requested]
    );
    assert!(matches!(
        value.regions_for(&value, CellRegion::new([0, 0], [0, 2]), budget(requested)),
        Err(Error::InvalidParameter(_))
    ));
}

/// Each half derives from a different captured input, even if a demand initially shows one half.
#[derive(Debug, Hash, PartialEq)]
struct SplitAt(i32);

impl SplitAt {
    fn selected(&self, region: CellRegion) -> Option<usize> {
        if region.right() <= self.0 {
            Some(0)
        } else if region.x >= self.0 {
            Some(1)
        } else {
            None
        }
    }
}

impl crate::evaluation::Operation for SplitAt {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new(SplitAt(self.0)))
    }

    fn reads(&self, region: CellRegion) -> Result<Vec<Read>, Error> {
        Ok(match self.selected(region) {
            Some(index) => vec![Read::new(index, region)],
            None => vec![Read::new(0, region), Read::new(1, region)],
        })
    }

    fn describe(
        &self,
        output: Output,
        inputs: &[Value],
        _: &[CellRegion],
    ) -> Result<Output, Error> {
        if let Some(index) = self.selected(output.region) {
            inputs[index].output(output.region)
        } else {
            Ok(output)
        }
    }

    fn calculation(
        self: Arc<Self>,
        inputs: &[Value],
        domain: Domain,
        region: CellRegion,
        _: Tiling,
    ) -> Result<Option<Calculation>, Error> {
        let inputs = Calculation::references(inputs);
        if let Some(index) = self.selected(region) {
            return inputs[index].request(region).map(Some);
        }
        Calculation::new(
            domain,
            region,
            vec![inputs[0].request(region)?, inputs[1].request(region)?],
            Operation::new(
                "split operand witness",
                self.0,
                "struct Cut { x: vec4i }
                fn pixel(p:vec2i, position:vec2f, left:vec4f, right:vec4f, cut:Cut)->vec4f {
                    return select(left, right, p.x >= cut.x.x);
                }",
                "pixel",
                Access::Pointwise,
            )
            .with_uniform("Cut", &[self.0, 0, 0, 0]),
        )
        .map(Some)
    }
}

#[test]
fn an_operand_view_cannot_hide_mathematics_needed_by_a_later_demand() {
    let (device, queue) = crate::evaluation::test_device();
    let base = source(Arc::new(Constant(0.1)));
    let initial = CellRegion::new([0, 0], [1, 2]);
    let later = CellRegion::new([2, 0], [1, 2]);
    let capture = |replacement: f32| {
        let image = Value::from_operation(
            base.domain(),
            [base.clone(), source(Arc::new(Constant(replacement)))],
            SplitAt(later.x),
        );
        let view = image.request(initial).unwrap();
        assert_eq!(
            view.identity(),
            base.identity(),
            "the initial view intentionally excludes the replacement"
        );
        Value::new(
            image.domain(),
            initial,
            vec![view],
            Operation::new(
                "partial operand capture witness",
                (),
                "fn pixel(p:vec2i, position:vec2f, a:vec4f)->vec4f{return a;}",
                "pixel",
                Access::Pointwise,
            ),
        )
        .unwrap()
    };
    let first = capture(10.);
    let second = capture(20.);
    for capacity in [0, 1 << 20] {
        let context = Context::new(
            &device,
            CachePolicy {
                generated_bytes: capacity,
            },
        );
        let scope = context.materializations();
        let acquire = |definition: &Value| {
            let demand = definition.request(later).unwrap();
            assert!(definition.same_capture(&demand));
            let query = context
                .request(
                    demand,
                    Region {
                        bounds: later,
                        grid: definition.domain().grid,
                    },
                    budget(later),
                )
                .unwrap();
            pollster::block_on(
                context
                    .materialize(
                        &queue,
                        &scope,
                        query,
                        ImageFormat::Rgba32Float,
                        ImageBacking::Buffer,
                    )
                    .unwrap(),
            )
            .unwrap()
        };
        let held = acquire(&first);
        assert!(
            scope
                .ready::<ImageLayout>(first.request(later).unwrap().identity().unwrap())
                .iter()
                .any(|image| Arc::ptr_eq(&image.image, &held.image)),
            "the contrasting wrapper itself must be discoverable"
        );
        let repeated = acquire(&first);
        assert!(
            Arc::ptr_eq(&held.image, &repeated.image),
            "the positive control must actually reuse the held mathematical result"
        );
        let changed = acquire(&second);
        for (image, expected) in [(&held, 10.), (&changed, 20.)] {
            assert_eq!(image.descriptor.region, later);
            let actual =
                super::super::super::execute::read(&device, &queue, image.as_buffer().unwrap());
            assert_eq!(actual, [[expected, expected, expected, 0.]; 2]);
        }
    }
}
