use super::*;
use crate::authored_operations::TentConvolution;
use crate::evaluation::numeric_fixture::NumericKey;
use std::sync::Mutex;

#[derive(Clone)]
struct WideRamp(Arc<Mutex<Vec<CellRegion>>>);
impl WideRamp {
    fn pixel(p: [i32; 2]) -> [f32; 4] {
        [
            p[0] as f32 / 1024. - 2.,
            p[1] as f32 / 128. - 0.5,
            2.,
            0.125,
        ]
    }
}
impl Source for WideRamp {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(CellRegion::new([-1024, -32], [2048, 64])),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("demand-independent sampling ramp"))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        self.0.lock().unwrap().push(region);
        Ok((region.y..region.bottom())
            .flat_map(|y| (region.x..region.right()).map(move |x| Self::pixel([x, y])))
            .collect())
    }
}

#[test]
fn captured_pixel_math_can_extend_its_initial_demand_without_authoring_another_value() {
    let (device, queue) = crate::evaluation::test_device();
    let plate = Plate::new();
    let initial = CellRegion::new([-4, 5], [1, 1]);
    let later = CellRegion::new([4, 9], [5, 3]);
    let input = source(Arc::new(plate.clone())).request(initial).unwrap();
    let value = Value::new(
        plate.domain,
        initial,
        vec![input],
        Operation::new(
            "extended affine demand",
            NumericKey([2f64, -1f64]),
            AFFINE,
            "pixel",
            Access::Pointwise,
        )
        .with_uniform("Parameters", &[2f32, -1., 0., 0.]),
    )
    .unwrap();
    let demand = value.request(later).unwrap();
    assert!(value.same_capture(&demand));
    assert_eq!(value.identity(), demand.identity());
    let (calculation, definitions) =
        testing::observe(0, || demand.lower(later, budget(later)).unwrap());
    assert_eq!(definitions, 0);
    assert_eq!(calculation.coverage(), later);
    assert_eq!(plate.reads.load(Ordering::Relaxed), 0);
    for policy in [Policy::Materialized, Policy::Composed] {
        let (pixels, _) = run(&device, &queue, &demand, policy);
        assert_eq!(pixels.len(), (later.width * later.height) as usize);
        for (index, pixel) in pixels.iter().enumerate() {
            let cell = [
                later.x + (index % later.width as usize) as i32,
                later.y + (index / later.width as usize) as i32,
            ];
            let original = plate.pixel(cell);
            let position = plate
                .domain
                .point([f64::from(cell[0]) + 0.5, f64::from(cell[1]) + 0.5]);
            for channel in 0..3 {
                let expected = original[channel] * 2. - 1. + position[0] as f32 * 0.01;
                assert!(
                    (pixel[channel] - expected).abs() < 2e-6,
                    "{cell:?}: {pixel:?} versus {expected}"
                );
            }
            assert_eq!(pixel[3].to_bits(), original[3].to_bits());
        }
    }
    assert!(plate.reads.load(Ordering::Relaxed) > 0);
}

#[test]
fn requested_values_own_their_math_and_redescribe_smaller_neighbourhoods_without_source_io() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Value>();
    let (device, queue) = crate::evaluation::test_device();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let input = source(Arc::new(WideRamp(reads.clone())));
    let group = TentConvolution::new(4.)
        .unwrap()
        .compose(input.clone())
        .unwrap();
    let full = group.domain().finite().unwrap();
    let weak_group = group.downgrade();
    let weak_input = input.downgrade();
    let ((wide, first), descriptions) = testing::observe(0, || {
        let wide = group.request(full).unwrap();
        let first = wide.request(CellRegion::new([-96, -8], [64, 8])).unwrap();
        (wide, first)
    });
    assert_eq!(
        descriptions, 0,
        "requesting a view does not expand its calculations"
    );
    assert!(wide.identity().is_some());
    assert_eq!(wide.identity(), first.identity());
    assert!(
        wide.same_capture(&first),
        "coverage is not a second mathematical definition"
    );
    drop(group);
    drop(input);
    assert!(
        weak_group.upgrade().is_some() && weak_input.upgrade().is_some(),
        "requested values must retain their complete mathematical definitions"
    );
    assert!(reads.lock().unwrap().is_empty());

    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    for region in [first.coverage(), CellRegion::new([40, 5], [48, 6])] {
        let demand = wide.request(region).unwrap();
        let before = reads.lock().unwrap().len();
        let ((calculation, instructions), definitions) = testing::observe(0, || {
            testing::observe_calculations(MAX_UNIT_VALUES, || {
                wide.lower(
                    region,
                    Tiling {
                        tile: [region.width, region.height],
                    },
                )
                .unwrap()
            })
        });
        assert_eq!(
            definitions, 0,
            "lowering cannot author replacement mathematical Values"
        );
        assert!(
            instructions > 0,
            "the control must actually lower the spatial calculation"
        );
        assert!(calculation.primitive().is_some());
        assert_eq!(calculation.coverage(), region);
        assert_eq!(reads.lock().unwrap().len(), before);
        drop(calculation);
        let query = context
            .request(
                demand,
                Region {
                    bounds: region,
                    grid: wide.domain().grid,
                },
                Tiling {
                    tile: [region.width, region.height],
                },
            )
            .unwrap();
        let mut delivered = std::collections::HashSet::new();
        context
            .read(
                &queue,
                &query,
                || false,
                |block, pixels| {
                    assert!(region.contains_region(block));
                    assert_eq!(pixels.len(), (block.width * block.height) as usize);
                    for (i, pixel) in pixels.iter().enumerate() {
                        let p = [
                            block.x + (i % block.width as usize) as i32,
                            block.y + (i / block.width as usize) as i32,
                        ];
                        assert!(delivered.insert(p), "duplicate delivery at {p:?}");
                        let expected = WideRamp::pixel(p);
                        // A symmetric unit-sum stencil preserves an interior affine ramp.
                        for channel in 0..3 {
                            assert!(
                                (pixel[channel] - expected[channel]).abs() < 2e-6,
                                "{p:?}: {pixel:?} versus {expected:?}"
                            );
                        }
                        assert_eq!(pixel[3].to_bits(), expected[3].to_bits());
                    }
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(delivered.len(), (region.width * region.height) as usize);
        let acquired = std::mem::take(&mut *reads.lock().unwrap());
        assert!(
            !acquired.is_empty(),
            "the cold request must actually exercise acquisition"
        );
        let support = CellRegion::new(
            [region.x - 4, region.y - 4],
            [region.width + 8, region.height + 8],
        );
        assert!(
            acquired.iter().all(|read| support.contains_region(*read)),
            "a new demand must not acquire the old full-width neighbourhood: {acquired:?}"
        );
        assert!(
            acquired
                .iter()
                .map(|r| u64::from(r.width) * u64::from(r.height))
                .sum::<u64>()
                < u64::from(full.width) * u64::from(full.height)
        );
    }
    drop((first, wide, context));
    assert!(
        weak_group.upgrade().is_none() && weak_input.upgrade().is_none(),
        "weak provenance must not retain retired calculation definitions"
    );
}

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
fn a_requested_value_reuses_its_description_only_for_the_same_complete_region() {
    struct Count(Arc<AtomicUsize>);

    impl crate::evaluation::Operation for Count {
        fn describe(
            &self,
            output: Output,
            _: &[Value],
            requested: &[CellRegion],
        ) -> Result<Output, Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(output.with_dependencies(Some(RetainedKey::new(requested.to_vec())), []))
        }
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let domain = Constant(0.).domain();
    let full = domain.finite().unwrap();
    let first = CellRegion::new([full.x, full.y], [1, 1]);
    let value = Value::from_operation(domain, [], Count(calls.clone()))
        .request(full)
        .unwrap();
    assert_eq!(value.output(full).unwrap().identity(), value.identity());
    assert_eq!(calls.load(Ordering::Relaxed), 1);

    assert_ne!(value.output(first).unwrap().identity(), value.identity());
    assert_ne!(
        value.output_for(full, &[first]).unwrap().identity(),
        value.identity()
    );
    assert_eq!(calls.load(Ordering::Relaxed), 3);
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
