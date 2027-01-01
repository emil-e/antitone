use super::*;
use std::sync::Arc;

#[test]
fn capture_owns_one_original_rgb_raster_without_a_native_lease() {
    let file = crate::raw::fixture::bayer_dng_with_rgb([6000, 12000, 9000]);
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let scan = LoadedCapture::open(file.path()).unwrap();
    let native = Arc::downgrade(&scan);
    let source = SourceRecipe::from_capture(&scan, None);
    let input = AnalysisInput::from_source(&source, &scan, &context, &queue, || false)
        .unwrap()
        .unwrap();
    let (size, sites) = input.photo_sites();
    assert_eq!(size, input.size(), "no upscaling for tiny RAWs");
    assert!(sites.eq(0..input.rgb.len()));
    let area = scan.area();
    assert_eq!(input.size(), [area.width, area.height]);
    assert_eq!(input.source_gain(), crate::capture::MAX_SOURCE_GAIN);
    assert_eq!(
        input.retained_bytes(),
        (size_of::<AnalysisInput>() + area.width as usize * area.height as usize * 12) as u64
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
    let selected = input
        .select(area, 16, |_| true, &mut || false)
        .unwrap()
        .unwrap();
    assert_eq!(selected.len(), 16);
    let expected: Vec<_> = (0..4)
        .flat_map(|y| {
            (0..4).map(move |x| {
                ((2 * y + 1) * area.height as usize / 8) * area.width as usize
                    + (2 * x + 1) * area.width as usize / 8
            })
        })
        .collect();
    assert_eq!(selected, expected);
}

#[cfg(all(feature = "project", feature = "render"))]
#[test]
fn analysis_grid_preserves_constructed_source_range_for_correction_admission() {
    use crate::{
        capture::{CaptureKey, CaptureLoader, Priority},
        source_recipe::{Inputs, SourceKey},
    };

    let file = crate::raw::fixture::bayer_dng_with_rgb([6000, 12000, 9000]);
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let scan = LoadedCapture::open(file.path()).unwrap();
    let physical = SourceRecipe::from_capture(&scan, None);
    let key = CaptureKey::new(scan.path(), scan.info());
    let key = SourceKey::new(Inputs::Rgb(Box::new(std::array::from_fn(|_| {
        Inputs::Capture(key.clone())
    }))))
    .unwrap();
    let loader = CaptureLoader::new();
    let loaded = pollster::block_on(key.load(&loader, Priority::Foreground)).unwrap();
    let rgb = SourceRecipe::from_pixels(&loaded, None);
    let field = Arc::new(
        crate::photographic::stages::flat_field::GpuFlatField::new(
            &device,
            Arc::new(
                crate::flat_field::FlatField::from_nodes(
                    scan.info().area,
                    [2, 2],
                    vec![DVec3::splat(5e34); 4],
                )
                .unwrap(),
            ),
        )
        .unwrap(),
    );
    let single = crate::source_recipe::LoadedSource::capture(scan);
    for (source, pixels, gain, admitted) in [
        (physical, single, crate::capture::MAX_SOURCE_GAIN, true),
        (rgb, loaded, 3. * crate::capture::MAX_SOURCE_GAIN, false),
    ] {
        let grid = AnalysisInput::from_source(&source, &pixels, &context, &queue, || false)
            .unwrap()
            .unwrap();
        assert_eq!(grid.source_gain(), gain);
        assert_eq!(
            crate::roll_analysis::gpu::CameraSampler::captured(
                &context,
                &queue,
                Arc::new(grid),
                Some(field.clone()),
            )
            .is_ok(),
            admitted
        );
    }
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
    let stopped = AnalysisInput::gather(&source, light.clone(), &context, &queue, || {
        ramp.reads.load(Ordering::Relaxed) != 0
    })
    .unwrap();
    assert!(stopped.is_none(), "never publish a partially captured grid");
    let interrupted = ramp.reads.swap(0, Ordering::Relaxed);
    let input = AnalysisInput::gather(&source, light, &context, &queue, || false)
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

    // Three photo cells span eight retained sites. The middle cell lands on a tie.
    let (size, sites) = input.photo_sites();
    assert_eq!(size, [384, 12]);
    let sites: Vec<_> = sites.collect();
    assert_eq!(sites.len(), 384 * 12);
    assert_eq!(&sites[..3], &[1024 + 1, 1024 + 4, 1024 + 6]);
    assert_eq!(input.position(sites[0]).unwrap(), [50, 86]);
    assert_eq!(input.position(sites[384]).unwrap(), [50, 104]);
    assert_eq!(input.position(*sites.last().unwrap()).unwrap(), [6176, 260]);
}

#[test]
fn grid_and_regional_selection_keep_original_source_positions() {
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
    let input = AnalysisInput::from_source(&source, &scan, &context, &queue, || false)
        .unwrap()
        .unwrap();
    let active = scan.area();
    let extent = [active.width, active.height].map(u64::from);
    let maximum = extent[0].max(extent[1]);
    let image = crate::scan::CameraReference::new(&scan, &context, &queue).unwrap();
    assert!(input.retained_bytes() <= (12 * 1024 * 1024 + size_of::<AnalysisInput>()) as u64);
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
        assert_eq!(input.pixel(index).unwrap(), [r, g, b, 0.]);
    }

    let area = Rect {
        x: scan.area().x + 37,
        y: scan.area().y + 51,
        width: 1501,
        height: 1037,
    };
    let whole = input
        .select(active, 128, |_| true, &mut || false)
        .unwrap()
        .unwrap();
    let expected: Vec<_> = whole
        .into_iter()
        .filter(|&i| {
            let [x, y] = input.position(i).unwrap();
            (area.x + 400..area.x + area.width).contains(&x)
                && (area.y..area.y + area.height).contains(&y)
        })
        .collect();
    let indices = input
        .select(area, 128, |p| p.x >= area.x + 400, &mut || false)
        .unwrap()
        .unwrap();
    assert!(!indices.is_empty() && indices.len() <= 128);
    assert_eq!(indices, expected);
}

#[cfg(all(feature = "project", feature = "render", feature = "photo-inference"))]
#[test]
fn photo_support_and_pixels_turn_together_at_the_selected_native_site() {
    use crate::{
        geometry::{Orientation, QuarterTurns},
        photo_inference::PhotoAnalysis,
        processing::{Calibration, NegativeInput},
        roll_analysis::gpu::film_photo::{PhotoEvidence, predict_photo},
    };

    // The first photo cell selects grid site (1, 1), at (50, 86) in the source.
    // Direct 384-wide sampling would instead land at (49, 85), outside this window.
    let mut rgb = vec![[0.5; 3]; 1024 * 32];
    rgb[1024 + 1] = [0.2; 3];
    let grid = Arc::new(AnalysisInput {
        grid: SourceRaster::new([41, 77, 6144, 192].into(), [1024, 32]).unwrap(),
        rgb: rgb.into_boxed_slice(),
        source_gain: crate::capture::MAX_SOURCE_GAIN,
    });
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let evidence = PhotoEvidence {
        grid: &grid,
        scan_basis: glam::DMat3::IDENTITY.into(),
        scan: Orientation::default(),
        capture_pose: Some(Orientation {
            turns: QuarterTurns::One,
            ..Default::default()
        }),
        picture: [[50., 86.], [51., 86.], [51., 87.], [50., 87.]],
        negative: NegativeInput::from(Calibration { dmin: DVec3::ONE }),
    };
    let prediction = predict_photo(
        &context,
        &queue,
        None,
        evidence,
        &|| false,
        |size, picture, support, _| {
            assert_eq!(size, [12, 384]);
            assert_eq!(support.iter().filter(|&&inside| inside).count(), 1);
            assert!(support[11]);
            assert_ne!(picture[11], picture[10]);
            Ok(Some(PhotoAnalysis {
                vote: None,
                turn: None,
            }))
        },
    )
    .unwrap()
    .unwrap()
    .unwrap();
    assert!(
        prediction.is_some(),
        "the one supported site must reach inference"
    );
}

#[test]
fn eligible_ranks_cover_thin_strips_without_locking_to_periodic_columns() {
    let file = crate::raw::fixture::bayer_dng_with_rgb([2; 3]);
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let scan = LoadedCapture::open(file.path()).unwrap();
    let input = AnalysisInput::capture(&scan, &context, &queue, || false)
        .unwrap()
        .unwrap();
    let area = input.area();
    assert_eq!(input.size(), [64, 64]);
    let strip = Rect::from([area.x + 5, area.y + 2, 8, 60]);
    let select = |budget| {
        input
            .select_eligible(
                strip,
                budget,
                |p| !(p.y - area.y).is_multiple_of(3),
                &mut || false,
            )
            .unwrap()
            .unwrap()
    };
    let expected: Vec<_> = (2..62)
        .filter(|y| y % 3 != 0)
        .flat_map(|y| (5..13).map(move |x| y * 64 + x))
        .collect();
    assert_eq!(select(512), expected);

    let one_per_row = select(40);
    assert_eq!(one_per_row.len(), 40);
    assert_eq!(one_per_row, select(40));
    let mut columns = [false; 8];
    for (&index, row) in one_per_row.iter().zip(expected.as_chunks::<8>().0) {
        assert!(row.contains(&index));
        columns[index % 64 - 5] = true;
    }
    assert!(columns.into_iter().all(|sampled| sampled));

    let sparse = select(137);
    assert_eq!(sparse.len(), 137);
    assert!(sparse.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(sparse.iter().all(|index| expected.contains(index)));
    assert!(
        input
            .select_eligible(area, 16, |_| false, &mut || false)
            .unwrap()
            .unwrap()
            .is_empty()
    );
    let mut rows = 0;
    assert!(
        input
            .select_eligible(area, 16, |_| true, &mut || {
                rows += 1;
                rows == 3
            })
            .unwrap()
            .is_none()
    );
}

#[test]
fn selection_does_not_read_excluded_pixels() {
    let file = crate::raw::fixture::bayer_dng_with_rgb([2; 3]);
    let (device, queue) = crate::gpu::test_device();
    let context = Context::new(&device, Default::default());
    let scan = LoadedCapture::open(file.path()).unwrap();
    let mut input = AnalysisInput::capture(&scan, &context, &queue, || false)
        .unwrap()
        .unwrap();
    input.rgb[0][0] = f32::NAN;
    let indices = input
        .select(
            input.area(),
            8192,
            |p| p.x != input.area().x || p.y != input.area().y,
            &mut || false,
        )
        .unwrap()
        .unwrap();
    assert!(!indices.contains(&0));
    assert!(
        AnalysisInput::capture(&scan, &context, &queue, || true)
            .unwrap()
            .is_none()
    );
    assert!(
        input
            .select(input.area(), 16, |_| true, &mut || true)
            .unwrap()
            .is_none()
    );
}
