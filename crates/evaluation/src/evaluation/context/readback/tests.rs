use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

struct Pattern {
    domain: Domain,
    reads: Arc<AtomicUsize>,
}

impl Source for Pattern {
    fn domain(&self) -> Domain {
        self.domain
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        Ok((region.y..region.bottom())
            .flat_map(|y| {
                (region.x..region.right())
                    .map(move |x| [-(x as f32) * 0.125, y as f32 * 0.25, 2., 13.])
            })
            .collect())
    }
}

fn image(reads: Arc<AtomicUsize>) -> Value {
    let domain = Domain {
        bounds: Some([11, 17, 7, 5].into()),
        grid: Grid {
            origin: [3., -5.],
            axes: [[0., 2.], [-3., 0.]],
            pitch: [2., 3.],
            coverage: 1,
        },
    };
    pointwise(
        operators::source(Arc::new(Pattern { domain, reads })),
        Function::new(
            r#"
@group(0) @binding(1)
var<uniform> parameters: vec4f;

fn transform(pixel: vec4f, position: vec2f) -> vec4f {
    let bias = position.x * 0.001 + position.y * 0.002;
    return vec4f(pixel.rgb * parameters.x + vec3f(bias), pixel.w);
}
"#,
            "transform",
        )
        .with_uniform(1, &[2f32, 0., 0., 0.]),
    )
}

#[test]
fn batched_regions_share_readback_only_for_the_same_capture() {
    let (device, queue) = crate::evaluation::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let reads = Arc::new(AtomicUsize::new(0));
    let first = Demand::full(image(reads.clone())).unwrap();
    let other = Demand::full(image(reads.clone())).unwrap();
    let mut visits = [0; 3];
    let work = context
        .read_many(
            &queue,
            &[first.clone(), other, first],
            || false,
            |i, region, pixels| {
                assert_eq!(region, CellRegion::new([11, 17], [7, 5]));
                visits[i] += pixels.len();
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(visits, [35; 3]);
    assert_eq!(reads.load(Ordering::Relaxed), 2);
    assert_eq!(work.submissions, 2);
}

fn request(context: &Context, image: Value) -> Demand {
    context
        .request(
            image.clone(),
            Region {
                bounds: [12, 18, 5, 3].into(),
                grid: image.domain().grid,
            },
            Tiling { tile: [2, 2] },
        )
        .unwrap()
}

#[test]
fn host_delivery_preserves_grid_coordinates_metadata_and_signed_hdr_values_across_blocks() {
    let (device, queue) = crate::evaluation::test_device();
    let context = &Context::new(&device, CachePolicy::default());
    let reads = Arc::new(AtomicUsize::new(0));
    let image = image(reads.clone());
    let grid = image.domain().grid;
    let evaluation = request(context, image);
    let mut locations = std::collections::BTreeSet::new();

    let stats = context
        .read(
            &queue,
            &evaluation,
            || false,
            |region, pixels| {
                assert!(region.width <= 2 && region.height <= 2);
                assert_eq!(pixels.len(), (region.width * region.height) as usize);
                for (index, pixel) in pixels.iter().enumerate() {
                    let x = region.x + (index as u32 % region.width) as i32;
                    let y = region.y + (index as u32 / region.width) as i32;
                    assert!(
                        locations.insert([x, y]),
                        "each requested cell is delivered once"
                    );
                    let position = grid.point([f64::from(x) + 0.5, f64::from(y) + 0.5]);
                    let bias = position[0] * 0.001 + position[1] * 0.002;
                    let expected = [
                        -f64::from(x) * 0.25 + bias,
                        f64::from(y) * 0.5 + bias,
                        4. + bias,
                    ];
                    for channel in 0..3 {
                        assert!((f64::from(pixel[channel]) - expected[channel]).abs() < 2e-5);
                    }
                    assert_eq!(pixel[3], 13.);
                }
                Ok(())
            },
        )
        .unwrap()
        .unwrap();

    assert_eq!(locations.len(), 15);
    assert_eq!(locations.first(), Some(&[12, 18]));
    assert_eq!(locations.last(), Some(&[16, 20]));
    assert_eq!(stats.submissions, 6);
    assert_eq!(stats.source_cells, 15);
    assert_eq!(reads.load(Ordering::Relaxed), 6);
}

#[test]
fn host_delivery_stops_before_acquisition_or_between_blocks_and_can_be_reused_after_errors() {
    let (device, queue) = crate::evaluation::test_device();
    let context = &Context::new(&device, CachePolicy::default());
    let reads = Arc::new(AtomicUsize::new(0));
    let image = image(reads.clone());
    let evaluation = request(context, image.clone());
    let cancelled = AtomicBool::new(true);

    assert!(
        context
            .read(
                &queue,
                &evaluation,
                || cancelled.load(Ordering::Relaxed),
                |_, _| panic!("cancelled delivery")
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(reads.load(Ordering::Relaxed), 0);
    assert!(
        context
            .request(
                image.clone(),
                Region {
                    bounds: [0, 0, 1, 1].into(),
                    grid: image.domain().grid,
                },
                Tiling { tile: [2, 2] }
            )
            .is_err()
    );
    assert_eq!(reads.load(Ordering::Relaxed), 0);

    cancelled.store(false, Ordering::Relaxed);
    assert!(
        context
            .read(
                &queue,
                &evaluation,
                || cancelled.load(Ordering::Relaxed),
                |_, _| {
                    cancelled.store(true, Ordering::Relaxed);
                    Ok(())
                }
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(reads.load(Ordering::Relaxed), 1);

    let failure = context.read(
        &queue,
        &evaluation,
        || false,
        |_, _| Err(Error::InvalidParameter("consumer stopped")),
    );
    assert!(matches!(
        failure,
        Err(Error::InvalidParameter("consumer stopped"))
    ));
    assert_eq!(reads.load(Ordering::Relaxed), 2);

    let mut cells = 0;
    assert!(
        context
            .read(
                &queue,
                &evaluation,
                || false,
                |_, pixels| {
                    cells += pixels.len();
                    Ok(())
                }
            )
            .unwrap()
            .is_some()
    );
    assert_eq!(cells, 15);
    assert_eq!(reads.load(Ordering::Relaxed), 8);
}

#[test]
fn host_float_delivery_rejects_a_packed_result_before_copying() {
    let (device, queue) = crate::evaluation::test_device();
    let context = &Context::new(&device, CachePolicy::default());
    let scope = context.test_materializations(false);
    let gate = queue.clone();
    let submissions = Arc::new(AtomicUsize::new(0));
    let observed = submissions.clone();
    let _submissions_observation = gate.observe_submissions(move || {
        observed.fetch_add(1, Ordering::Relaxed);
    });
    let working = RunWorkingSet::default();
    let worker = Worker {
        context,
        queue: &queue,
        scope: &scope,
        working: &working,
        cancelled: &|| false,
        progress: &|| {},
    };
    let domain = Domain {
        bounds: Some([0, 0, 1, 1].into()),
        grid: Grid::axis_aligned([0.; 2], [1.; 2]),
    };
    let plan = |bytes: Vec<u8>| {
        let mut fragment = Fragment::default();
        let resource = fragment.resource(Storage::Data(bytes.into()));
        Plan::from_work(
            fragment,
            PlannedImage {
                domain,
                region: domain.finite().unwrap(),
                resource,
            },
        )
        .unwrap()
    };
    assert!(matches!(
        Readback::default().deliver(
            worker,
            &mut worker.executor(),
            &plan(vec![0; 8]),
            &mut false,
            |_, _| panic!("packed float delivery")
        ),
        Err(Error::InvalidParameter(
            "host float delivery requires a complete RGBA buffer"
        ))
    ));
    assert_eq!(submissions.load(Ordering::Relaxed), 0);
    let expected = [1f32, -0.5, 2., 0.25];
    let mut delivered = Vec::new();
    assert!(
        Readback::default()
            .deliver(
                worker,
                &mut worker.executor(),
                &plan(bytemuck::cast_slice(&expected).to_vec()),
                &mut false,
                |region, values| {
                    assert_eq!(region, domain.finite().unwrap());
                    delivered.extend_from_slice(values);
                    Ok(())
                }
            )
            .unwrap()
            .is_some()
    );
    assert_eq!(delivered, vec![expected]);
    assert_eq!(submissions.load(Ordering::Relaxed), 1);
}
