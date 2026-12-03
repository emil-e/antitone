use super::*;

struct DamagedPlate(Arc<Mutex<Vec<CellRegion>>>);
impl Source for DamagedPlate {
    fn domain(&self) -> Domain {
        Plate.domain()
    }
    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("damaged regional ramp"))
    }
    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, crate::evaluation::Error> {
        self.0.lock().unwrap().push(region);
        let mut pixels = Plate.read(region)?;
        for pixel in &mut pixels {
            pixel[3] = 0.;
        }
        for point in [[41, 41], [361, 41]] {
            if region.x <= point[0]
                && point[0] < region.right()
                && region.y <= point[1]
                && point[1] < region.bottom()
            {
                pixels[region.index(point)] = [0.; 4];
            }
        }
        Ok(pixels)
    }
}
struct Grade;
impl Operation for Grade {
    fn key(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("regional retention grade"))
    }
    fn reads(&self, region: CellRegion) -> Result<Vec<Read>, crate::evaluation::Error> {
        Ok(vec![Read::new(0, region)])
    }
    fn calculation(
        self: std::sync::Arc<Self>,
        inputs: &[crate::evaluation::value::Value],
        domain: Domain,
        output: CellRegion,
        _budget: crate::evaluation::Tiling,
    ) -> Result<Option<crate::evaluation::value::Calculation>, crate::evaluation::Error> {
        let inputs = crate::evaluation::value::Calculation::references(inputs);
        let function = Function::new(
            "fn grade(p:vec4f,at:vec2f)->vec4f{return vec4f(p.rgb*2.,p.w);}",
            "grade",
        );
        value::Calculation::new(
            domain,
            output,
            vec![inputs[0].request(output)?],
            value::Operation::pointwise_function("regional retention grade", (), function),
        )
        .map(Some)
    }
}

#[test]
fn complete_frames_and_regional_values_reuse_the_same_optional_cache() {
    regional_retention(4 << 20, true);
}

#[test]
fn a_small_optional_cache_bounds_retention_without_changing_repaired_pixels() {
    regional_retention(768 << 10, false);
}

fn regional_retention(capacity: u64, keeps_regions: bool) {
    let (device, queue, _) = crate::photographic::test_support::render_context();
    let context = Context::new(
        &device,
        CachePolicy {
            generated_bytes: capacity,
        },
    );
    let scope = context.materializations();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let make = |repairs: &[Repair]| {
        let base = source(Arc::new(DamagedPlate(reads.clone())));
        // The detail raster spans two 256-cell units; the reduced raster spans one.
        [[512, 64], [128, 64]].map(|size| {
            let domain = Domain {
                bounds: Some(CellRegion::new([0, 0], size)),
                grid: Grid::axis_aligned([0.; 2], [512. / size[0] as f64, 256. / size[1] as f64]),
            };
            reconstruct(compose(base.clone(), repairs).unwrap(), domain).unwrap()
        })
    };
    let materialize = |roots: &[Value]| {
        let requests = roots
            .iter()
            .map(|root| query(&context, root.clone()))
            .collect();
        let drawables = match context.request_images(requests).unwrap() {
            ImageDelivery::Drawable(drawables) => drawables,
            ImageDelivery::Pending(pending) => {
                pollster::block_on(pending.finish(&queue, &EvaluationRun::default(), || false))
                    .unwrap()
            }
        };
        for drawable in &drawables {
            drawable.submit(&queue, |_| Ok(()), || || {}).unwrap();
        }
        drawables
    };
    let pixels = |root: Value| {
        let bounds = root.domain().finite().unwrap();
        let mut output = vec![[0.; 4]; bounds.width as usize * bounds.height as usize];
        context
            .read(
                &queue,
                &query(&context, root),
                || false,
                |block, values| {
                    for row in 0..block.height {
                        let from = row as usize * block.width as usize;
                        let to = bounds.index([block.x, block.y + row as i32]);
                        output[to..to + block.width as usize]
                            .copy_from_slice(&values[from..from + block.width as usize]);
                    }
                    Ok(())
                },
            )
            .unwrap()
            .unwrap();
        output
    };
    let original = make(&[repair(40, 32)]);
    let footprint: u64 = original
        .iter()
        .map(|root| {
            let r = root.domain().finite().unwrap();
            u64::from(r.width) * u64::from(r.height) * 16
        })
        .sum();
    assert!(footprint < context.cache_policy().generated_bytes);
    assert_eq!(
        2 * footprint < capacity,
        keeps_regions,
        "the cases must distinguish room for complete frames and regional values from a competing working set"
    );
    let neutral = materialize(&original);
    let graded = original.map(|root| Value::from_operation(root.domain(), [root], Grade));
    let finished = materialize(&graded);
    let before = pixels(graded[0].clone());
    let index = 10 * 512 + 361;
    let expected = [2. * (1. + 361. / 512.), 2. * (-0.5 - 41.5 / 256.), 0.5, 0.];
    assert!(
        (before[index][0] - expected[0]).abs() > 0.1,
        "the second defect must visibly remain before accepting its repair"
    );
    assert!(
        reads.lock().unwrap().iter().any(|r| r.x < 256),
        "cold detail acquisition must actually read the left region"
    );
    reads.lock().unwrap().clear();
    let changed = make(&[repair(40, 32), repair(360, 32)]);
    let new_neutral = materialize(&changed);
    let graded = changed.map(|root| Value::from_operation(root.domain(), [root], Grade));
    let new_finished = materialize(&graded);
    let check_plate = |image: &[[f32; 4]]| {
        assert_eq!(image.len(), 512 * 64);
        for y in 0..64 {
            for x in 0..512 {
                // Each output averages a 1×4 block of the authored linear plate.
                let expected = [
                    2. * (1. + x as f32 / 512.),
                    2. * (-0.5 - (4. * y as f32 + 1.5) / 256.),
                    0.5,
                    0.,
                ];
                for (actual, expected) in image[y * 512 + x].into_iter().zip(expected) {
                    assert!(
                        (actual - expected).abs() < 2e-5,
                        "repaired plate differs at [{x}, {y}]: {:?}",
                        image[y * 512 + x]
                    );
                }
            }
        }
    };
    check_plate(&pixels(graded[0].clone()));
    let acquired = reads.lock().unwrap();
    if keeps_regions {
        assert!(
            acquired.iter().all(|r| !(r.x < 256 && r.right() <= 256)),
            "unchanged left-side inputs remain reusable under the fitting budget: {acquired:?}"
        );
    }
    assert!(
        context.retained_bytes() > 0,
        "ordinary requests must select optional ownership for completed calculations"
    );
    assert!(context.retained_bytes() <= capacity);
    drop(acquired);
    let bounds = graded[0].domain().finite().unwrap();
    let output = graded[0].output(bounds).unwrap();
    let key = output.identity().unwrap();
    let ready = scope
        .find_ready::<ImageLayout>(key, |layout| layout.region == bounds)
        .unwrap();
    assert_eq!(ready.as_buffer().unwrap(), new_finished[0].buffer());
    let weak = Arc::downgrade(&ready.image);
    drop(ready);
    drop((neutral, finished, new_neutral, new_finished));
    if keeps_regions {
        assert!(
            weak.upgrade().is_some(),
            "the cache must retain a complete processed frame after its view departs"
        );
        assert!(
            scope
                .find_ready::<ImageLayout>(key, |layout| layout.region == bounds)
                .is_some()
        );
    }
    context.set_retention_limit(0);
    assert!(
        weak.upgrade().is_none(),
        "no frame owner may hide outside the common optional cache"
    );
    assert_eq!(context.retained_bytes(), 0);
    reads.lock().unwrap().clear();
    check_plate(&pixels(graded[0].clone()));
    assert!(
        !reads.lock().unwrap().is_empty(),
        "evicted values must genuinely recompute from source samples"
    );
    assert_eq!(context.retained_bytes(), 0);
}
