use super::*;
use std::sync::Arc;

#[test]
fn capture_owns_one_original_rgb_raster_without_a_native_lease() {
    let file = crate::raw::fixture::bayer_dng_with_rgb([6000, 12000, 9000]);
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let scan = LoadedCapture::open(file.path()).unwrap();
    assert!(
        SourceGrid::capture(&scan, &context, &queue, || true)
            .unwrap()
            .is_none()
    );
    let native = Arc::downgrade(&scan);
    let source = SourceRecipe::from_capture(&scan, None);
    let input = SourceGrid::from_source(&source, &scan, &context, &queue, || false)
        .unwrap()
        .unwrap();
    let area = scan.area();
    assert_eq!(input.size(), [area.width, area.height]);
    assert_eq!(input.source_gain(), crate::capture::MAX_SOURCE_GAIN);
    assert_eq!(
        input.retained_bytes(),
        (size_of::<SourceGrid>() + area.width as usize * area.height as usize * 12) as u64
    );
    let image = crate::scan::CameraReference::new(&scan, &context, &queue).unwrap();
    for (index, &pixel) in input.rgb.iter().enumerate() {
        let x = area.x + index as u32 % area.width;
        let y = area.y + index as u32 / area.width;
        let expected = image.sample([x, y]).unwrap().as_vec3().to_array();
        assert_eq!(pixel, [expected[0], expected[1], expected[2]]);
        assert_eq!(input.position(index).unwrap(), [x, y]);
        assert_eq!(
            input.source_light(index).unwrap(),
            image.sample([x, y]).unwrap()
        );
    }
    drop(image);
    drop(scan);
    assert!(
        native.upgrade().is_none(),
        "camera evidence must not pin the original"
    );
}

#[test]
fn original_measurements_require_matching_camera_properties() {
    let file = crate::raw::fixture::bayer_dng();
    let scan = LoadedCapture::open(file.path()).unwrap();
    let mut info = scan.info().clone();
    info.transforms.unity *= 2.;
    let source = SourceRecipe::capture(info.into(), None);
    assert!(matches!(source.original(&scan, None), Err(Error::Raw(_))));
}

#[test]
fn analysis_gathers_signed_sites_across_tiles_in_the_original_coordinate_system() {
    use crate::{
        evaluation::{self, CellRegion, Domain, Grid, Source},
        geometry::cell_region,
    };

    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Ramp {
        domain: Domain,
        reads: AtomicUsize,
    }

    impl Source for Ramp {
        fn domain(&self) -> Domain {
            self.domain
        }

        fn read(
            &self,
            region: CellRegion,
        ) -> std::result::Result<Vec<[f32; 4]>, evaluation::Error> {
            assert!(region.width < self.domain.bounds.unwrap().width);
            self.reads.fetch_add(1, Ordering::Relaxed);
            Ok((region.y..region.bottom())
                .flat_map(|y| {
                    (region.x..region.right()).map(move |x| [x as f32, y as f32, -0.5, 0.])
                })
                .collect())
        }
    }

    let area = Rect::from([41, 77, 6144, 192]);
    let ramp = Arc::new(Ramp {
        domain: Domain {
            bounds: Some(cell_region(area).unwrap()),
            grid: Grid::axis_aligned([0.; 2], [1.; 2]),
        },
        reads: AtomicUsize::new(0),
    });
    let light = evaluation::source(ramp.clone());
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default()).with_source_texture_limit(0);
    let info = crate::capture::CaptureInfo::synthetic(
        [area.x, area.y, area.width, area.height],
        glam::DMat3::IDENTITY.to_cols_array_2d(),
    );
    let source = SourceRecipe::capture(info.into(), None);
    let stopped = SourceGrid::gather(&source, light.clone(), &context, &queue, || {
        ramp.reads.load(Ordering::Relaxed) != 0
    })
    .unwrap();
    assert!(stopped.is_none(), "never publish a partially captured grid");
    let interrupted = ramp.reads.swap(0, Ordering::Relaxed);
    let input = SourceGrid::gather(&source, light, &context, &queue, || false)
        .unwrap()
        .unwrap();
    assert!(interrupted > 0 && interrupted < ramp.reads.load(Ordering::Relaxed));
    // Exactly six source pixels across: on a tie the centre selects the later pixel.
    assert_eq!(input.size(), [1024, 32]);
    for i in 0..1024 * 32 {
        let x = 44 + 6 * (i % 1024);
        let y = 80 + 6 * (i / 1024);
        assert_eq!(input.position(i).unwrap(), [x as u32, y as u32]);
        assert_eq!(
            input.source_light(i).unwrap(),
            DVec3::new(x as f64, y as f64, -0.5)
        );
    }
}

#[test]
fn grid_keeps_original_source_positions() {
    let file = crate::dng_fixture::Fixture {
        side: 2048,
        ramp: true,
        ..Default::default()
    }
    .write();
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let scan = LoadedCapture::open(file.path()).unwrap();
    let source = SourceRecipe::from_capture(&scan, None);
    let input = SourceGrid::from_source(&source, &scan, &context, &queue, || false)
        .unwrap()
        .unwrap();
    let active = scan.area();
    let extent = [active.width, active.height].map(u64::from);
    let maximum = extent[0].max(extent[1]);
    let image = crate::scan::CameraReference::new(&scan, &context, &queue).unwrap();
    assert!(input.retained_bytes() <= (12 * 1024 * 1024 + size_of::<SourceGrid>()) as u64);
    let edge = 1024;
    let size = extent.map(|length| ((2 * length * edge + maximum) / (2 * maximum)) as u32);
    assert_eq!(input.area(), active);
    assert_eq!(input.size(), size);
    let [width, height] = size;
    for site in [[0, 0], [width - 1, 0], [391, 515], [width - 1, height - 1]] {
        let index = (site[1] * width + site[0]) as usize;
        let [x, y] = std::array::from_fn(|axis| {
            [active.x, active.y][axis]
                + ((2 * u64::from(site[axis]) + 1) * extent[axis] / (2 * u64::from(size[axis])))
                    as u32
        });
        assert_eq!(input.position(index).unwrap(), [x, y]);
        let [r, g, b] = image.sample([x, y]).unwrap().as_vec3().to_array();
        assert_eq!(input.pixel(index).unwrap(), [r, g, b]);
    }
}

#[cfg(all(feature = "project", feature = "render"))]
impl SourceGrid {
    pub(crate) fn fixture(area: Rect, pixel: impl Fn(usize) -> [f32; 3]) -> Self {
        let raster = Self::raster(area).unwrap();
        let size = raster.size();
        Self {
            raster,
            rgb: (0..(size[0] * size[1]) as usize).map(pixel).collect(),
            source_gain: crate::capture::MAX_SOURCE_GAIN,
        }
    }
}
