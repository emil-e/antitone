use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Samples(AtomicUsize);

impl Source for Samples {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some([7, 3, 2, 1].into()),
            grid: Grid::axis_aligned([0.25, -2.], [0.5, 1.25]),
        }
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new("graded supplied capture fixture"))
    }

    fn read(&self, region: CellRegion) -> Result<Vec<[f32; 4]>, Error> {
        let bounds = self.domain().finite().unwrap();
        assert!(bounds.contains_region(region));
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok([[1., 0.5, -1., 1.], [2., 1., -2., 2.]]
            [(region.x - bounds.x) as usize..(region.right() - bounds.x) as usize]
            .to_vec())
    }
}

#[test]
fn produced_photographic_values_can_supply_their_captured_group_and_resolve_stage_dependencies() {
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, CachePolicy { generated_bytes: 0 });
    let scope = context.materializations();
    let data = Arc::new(Samples(AtomicUsize::new(0)));
    let input = source(data.clone());
    let make = |exposure| {
        let grading = Grading::new(
            &device.limits(),
            RollSettings {
                exposure,
                ..Default::default()
            },
            AdjustmentLayerSnapshot::new(vec![]).unwrap(),
            SourceRegion::try_from(data.domain().finite().unwrap()).unwrap(),
        )
        .unwrap();
        let grade = grading.compose(input.clone()).unwrap();
        let root = window(
            crate::gaussian::operation::blur(grade.clone(), 0.9).unwrap(),
            [8, 3, 1, 1].into(),
        )
        .unwrap();
        (grade, root)
    };
    let (grade, root) = make(1.0);
    let region = root.domain().finite().unwrap();
    assert_eq!(
        root.region_for(&grade, region).unwrap(),
        Some(data.domain().finite().unwrap())
    );
    assert_eq!(data.0.load(Ordering::Relaxed), 0);
    let request = |context: &Context| {
        context
            .request(
                root.clone(),
                Region {
                    bounds: region,
                    grid: root.domain().grid,
                },
                Tiling {
                    tile: [region.width, region.height],
                },
            )
            .unwrap()
    };
    let value = pollster::block_on(
        context
            .materialize(
                &queue,
                &scope,
                request(&context),
                ImageFormat::Rgba32Float,
                ImageBacking::Buffer,
            )
            .unwrap(),
    )
    .unwrap();
    let before = data.0.load(Ordering::Relaxed);
    assert!(before > 0);
    let supplied = SuppliedImage::produced(root.clone(), region, value.clone()).unwrap();
    let cold = Context::new(&device, CachePolicy { generated_bytes: 0 });
    assert!(
        cold.record(request(&cold), cold.materializations(), vec![])
            .is_err()
    );
    let execution = cold
        .record(request(&cold), cold.materializations(), vec![supplied])
        .unwrap();
    let output = buffer(&device, &[[0.; 4]]);
    let mut encoder = device.create_command_encoder(&Default::default());
    execution
        .encode_result(&device, &mut encoder, &output)
        .unwrap();
    queue.submit([encoder.finish()]);
    assert_eq!(
        crate::evaluation_gpu::read_rgba32f(&device, &queue, &output),
        crate::evaluation_gpu::read_rgba32f(&device, &queue, value.as_buffer().unwrap())
    );
    assert_eq!(
        root.output(region).unwrap().identity(),
        Some(&value.identity)
    );
    let (_, changed) = make(2.0);
    assert!(matches!(
        SuppliedImage::produced(changed, region, value),
        Err(Error::InvalidParameter(
            "supplied storage belongs to a different image value"
        ))
    ));
    assert_eq!(data.0.load(Ordering::Relaxed), before);
}
