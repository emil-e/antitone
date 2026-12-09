use super::streaming::{fixture, output};
use super::{request, test_context};
use crate::evaluation::{CellRegion as Rect, *};
use crate::reconstruction::{Mapping, SOURCE_TILE, reconstruct_complete, reconstruct_mapped};
use std::sync::{Arc, Mutex};

struct Original {
    size: [u32; 2],
    attempts: Arc<Mutex<Vec<Rect>>>,
}

const END_OF_PROBE: &str = "first source read reached after admission";

impl Source for Original {
    fn domain(&self) -> Domain {
        Domain {
            bounds: Some(Rect::new([0; 2], self.size)),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        }
    }

    fn identity(&self) -> Option<RetainedKey> {
        Some(RetainedKey::new((
            "reconstruction admission source",
            self.size,
        )))
    }

    fn read(&self, region: Rect) -> Result<Vec<[f32; 4]>, Error> {
        self.attempts.lock().unwrap().push(region);
        Err(Error::InvalidParameter(END_OF_PROBE))
    }
}

fn attempt(size: [u32; 2], map: Mapping, tile: [u32; 2]) -> (Error, Vec<Rect>) {
    let (context, queue) = test_context();
    let attempts = Arc::new(Mutex::new(Vec::new()));
    let input = source(Arc::new(Original {
        size,
        attempts: attempts.clone(),
    }));
    let bounds = Rect::new([0; 2], tile);
    let root = reconstruct_mapped(input, output(map, bounds), map).unwrap();
    let evaluation = request(&context, root, tile);
    assert!(
        attempts.lock().unwrap().is_empty(),
        "request capture does not acquire pixels"
    );
    let error = context
        .evaluate(
            &queue,
            &evaluation,
            || false,
            |_, _, _| panic!("a failed calculation must not deliver pixels"),
        )
        .unwrap_err();
    let attempts = std::mem::take(&mut *attempts.lock().unwrap());
    (error, attempts)
}

#[test]
fn large_reduction_uses_representable_contributions_on_portable_bindings() {
    let size = [4096; 2];
    let limit = wgpu::Limits::default().max_storage_buffer_binding_size;
    assert!(u64::from(size[0]) * u64::from(size[1]) * 16 > limit);
    let mapping = Mapping {
        start: [0.; 2],
        axes: [[16., 0.], [0., 16.]],
    };
    let (error, attempts) = attempt(size, mapping, [256; 2]);
    assert!(
        matches!(error, Error::InvalidParameter(END_OF_PROBE)),
        "{error:?}"
    );
    assert_eq!(attempts.len(), 1);
    let first = attempts[0];
    assert!(u64::from(first.width) * u64::from(first.height) * 16 <= limit);
    assert!(first.width <= SOURCE_TILE[0] && first.height <= SOURCE_TILE[1]);
}

#[test]
fn a_large_aperture_admits_bounded_production_without_a_working_byte_allowance() {
    let size = [8192, 6144];
    let map = Mapping {
        start: [0.; 2],
        axes: [[f64::from(size[0]), 0.], [0., f64::from(size[1])]],
    };
    let (error, attempts) = attempt(size, map, [1; 2]);
    assert!(
        matches!(error, Error::InvalidParameter(END_OF_PROBE)),
        "{error:?}"
    );
    assert_eq!(attempts, [Rect::new([0; 2], SOURCE_TILE)]);
}

#[test]
fn oversized_and_thin_rotated_apertures_stop_description_before_source_io() {
    for (axes, witness) in [
        (
            [[131_072., 0.], [0., 131_072.]],
            "many contributing partitions",
        ),
        (
            [[131_072., 100_000.], [131_072., 100_001.]],
            "mostly empty partitions",
        ),
    ] {
        let map = Mapping {
            start: [0.; 2],
            axes,
        };
        let (error, attempts) = attempt([1_000_000; 2], map, [1; 2]);
        assert!(
            matches!(
                error,
                Error::EvaluationLimit("calculation exceeds the unit graph capacity")
            ),
            "{witness}: {error:?}"
        );
        assert!(attempts.is_empty(), "{witness}");
    }
}

#[test]
fn a_full_source_partition_uses_complete_affine_support_on_portable_bindings() {
    let size = [SOURCE_TILE[0], SOURCE_TILE[1] + 1];
    let mut pixels = vec![[1., -2., 4., 1.]; (size[0] * size[1]) as usize];
    // Outside the diamond but inside the conservatively acquired source block.
    pixels[0] = [1000., 2000., -4000., 2.];
    let (input, reads) = fixture(size, pixels);
    let mapping = Mapping {
        start: [256., 0.],
        axes: [[256., 64.5], [-256., 64.5]],
    };
    let (context, queue) = test_context();
    let root = reconstruct_complete(input, output(mapping, [0, 0, 1, 1].into())).unwrap();
    let evaluation = request(&context, root, [1, 1]);
    let mut actual = Vec::new();
    context
        .read(
            &queue,
            &evaluation,
            || false,
            |_, pixels| {
                actual.extend_from_slice(pixels);
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert!(
        reads
            .lock()
            .unwrap()
            .contains(&Rect::new([0; 2], SOURCE_TILE))
    );
    assert_eq!(actual, [[1., -2., 4., 9.]]);
}
