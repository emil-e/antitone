use super::*;
use crate::{evaluation::Context, geometry::SourceRegion, source_recipe::SourceRecipe};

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
        let grid = SourceGrid::from_source(&source, &pixels, &context, &queue, || false)
            .unwrap()
            .unwrap();
        assert_eq!(grid.source_gain(), gain);
        assert_eq!(
            CameraSampler::captured(&context, &queue, Arc::new(grid), Some(field.clone()),).is_ok(),
            admitted
        );
    }
}

fn positions(
    source: SourceRegion,
    area: SourceRegion,
    minimum_x: u32,
    budget: usize,
) -> Vec<[u32; 2]> {
    let columns = ((budget as f64 * f64::from(source.width) / f64::from(source.height)).sqrt()
        as usize)
        .max(1)
        .min(budget)
        .min(source.width as usize);
    let rows = (budget / columns).min(source.height as usize);
    (0..rows)
        .flat_map(|y| {
            (0..columns).map(move |x| {
                [
                    source.x + ((2 * x + 1) * source.width as usize / (2 * columns)) as u32,
                    source.y + ((2 * y + 1) * source.height as usize / (2 * rows)) as u32,
                ]
            })
        })
        .filter(|p| {
            p[0] >= minimum_x
                && area.contains_region(SourceRegion {
                    x: p[0],
                    y: p[1],
                    width: 1,
                    height: 1,
                })
        })
        .collect()
}

fn variable_field(a: SourceRegion) -> Arc<crate::flat_field::FlatField> {
    Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [a.x, a.y, a.width, a.height],
            [2, 2],
            vec![
                DVec3::new(0.8, 1.2, 0.9),
                DVec3::new(1.8, 0.9, 1.4),
                DVec3::new(1.1, 1.6, 1.3),
                DVec3::new(1.5, 1.3, 0.8),
            ],
        )
        .unwrap(),
    )
}

#[test]
fn cached_camera_sampling_preserves_original_correction_coordinates_and_omits_reference_exposure() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([6000, 12000, 9000]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let raw = crate::scan::CameraReference::new(&scan, renderer.evaluation(), &queue).unwrap();
    let a = scan.area();
    let scan_field = Some(variable_field(a));
    let positive = crate::scan::ImageSource::new(
        &scan,
        crate::processing::InputSettings::Digital {},
        Some(8.),
        scan_field.clone(),
        renderer.evaluation(),
        &queue,
    )
    .unwrap();
    let point = [a.x + 24, a.y + 24];
    let unscaled = raw.corrected(scan_field.as_deref(), point).unwrap();
    assert!(
        positive.sample(point).unwrap().abs().max_element()
            > 100.
                * (scan.info().transforms.unity * unscaled)
                    .abs()
                    .max_element(),
        "a Digital baseline would substantially change these camera samples",
    );
    let sampler =
        CameraSampler::new(renderer.evaluation(), &queue, &scan, scan_field.clone()).unwrap();
    let area = SourceRegion::from([a.x + 8, a.y + 8, 48, 48]);
    let actual = sampler
        .sample(area, 16, |p| p.x >= a.x + 20, || false)
        .unwrap()
        .unwrap();
    let expected_points = positions(a, area, a.x + 20, 16);
    assert_eq!(actual.len(), expected_points.len());
    let mut coordinate_control: f64 = 0.;
    for (actual, [x, y]) in actual.iter().zip(expected_points) {
        let expected = raw.corrected(scan_field.as_deref(), [x, y]).unwrap();
        assert!((*actual - expected).abs().max_element() < 2e-6 * expected.abs().max_element());
        coordinate_control = coordinate_control.max(
            (expected
                - raw
                    .corrected(scan_field.as_deref(), [x - 8, y - 8])
                    .unwrap())
            .abs()
            .max_element(),
        );
    }
    assert!(coordinate_control > 1e-3);
    assert!(
        sampler
            .sample(area, 16, |_| true, || true)
            .unwrap()
            .is_none()
    );
}

#[test]
fn rebate_sampling_uses_corrected_original_sites_in_order() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([6000, 12000, 9000]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let raw = crate::scan::CameraReference::new(&scan, renderer.evaluation(), &queue).unwrap();
    let area = scan.area();
    let field = variable_field(area);
    let sampler =
        CameraSampler::new(renderer.evaluation(), &queue, &scan, Some(field.clone())).unwrap();
    let samples = sampler
        .sample_rebate(area, |p| p.y == area.y + 1, || false)
        .unwrap()
        .unwrap();
    assert_eq!(samples.len(), area.width as usize);
    for (column, measured) in samples.into_iter().enumerate() {
        let expected = raw
            .corrected(Some(&field), [area.x + column as u32, area.y + 1])
            .unwrap();
        assert_eq!(measured.grid, [column as u32, 1]);
        assert!(
            (measured.light - expected).abs().max_element() < 2e-6 * expected.abs().max_element()
        );
    }
}

#[test]
fn photo_subset_readback_matches_the_ungraded_scalar_positive() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let path = std::path::Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/raw/roll-0.dng"
    ));
    let capture = LoadedCapture::open(path).unwrap();
    let raw = crate::scan::CameraReference::new(&capture, renderer.evaluation(), &queue).unwrap();
    let source = SourceRecipe::from_capture(&capture, None);
    let grid = SourceGrid::from_source(&source, &capture, renderer.evaluation(), &queue, || false)
        .unwrap()
        .unwrap();
    let grid = Arc::new(grid);
    let (size, sites) = photo_sites(&grid);
    assert_eq!(size.into_iter().max(), Some(384));
    assert_ne!(size, grid.size());
    let field = variable_field(capture.area());
    let matrix = source.transforms().unity;
    let mut negative = NegativeInput::from(crate::processing::Calibration {
        dmin: DVec3::new(0.82, 0.86, 0.85),
    });
    negative.characteristic = crate::processing::Characteristic {
        gamma: 0.84,
        toe: 1.8,
        shoulder: 0.009,
    };
    negative.set_gamma_balance(crate::color::Balance {
        warmth: 0.12,
        tint: -0.07,
    });
    let reference = crate::adjustment_layers::AdjustmentLayerPipeline::new(
        negative,
        Default::default(),
        crate::grade::GradingSnapshot::new(Vec::new()).unwrap(),
        matrix,
    )
    .unwrap();
    let sampler = CameraSampler::retained(
        renderer.evaluation(),
        &queue,
        grid.clone(),
        Some(field.clone()),
    )
    .unwrap();
    let actual = sampler
        .photo_positive(sites.collect(), negative, matrix.into(), &mut || false)
        .unwrap()
        .unwrap();
    let [width, height] = size;
    assert_eq!(actual.len(), (width * height) as usize);
    for (i, &pixel) in photo_sites(&grid).1.zip(&actual).step_by(131) {
        let point = grid.position(i).unwrap();
        let camera = raw.corrected(Some(&field), point).unwrap();
        let expected = reference.apply(camera, point).unwrap().rgb;
        assert!(
            (pixel - expected).abs().max_element() < 4e-5 * expected.abs().max_element().max(1.),
            "site {point:?}: {pixel:?} != {expected:?}"
        );
    }
}

#[test]
fn roll_sampling_rejects_an_oversized_request_even_if_no_sites_would_pass() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([6000, 12000, 9000]);
    let source = LoadedCapture::open(file.path()).unwrap();
    let sampler = CameraSampler::new(renderer.evaluation(), &queue, &source, None).unwrap();
    let area = source.area();
    let limit = crate::roll_analysis::MAX_SAMPLES_PER_FRAME;

    let selected =
        selection::picture_sites(&sampler.input, area, limit + 1, |_| true, &mut || false)
            .unwrap()
            .unwrap();
    assert!(!selected.is_empty());
    let empty = sampler
        .sample(area, limit, |_| false, || false)
        .unwrap()
        .unwrap();
    assert!(empty.is_empty());
    assert!(matches!(
        sampler.sample(area, limit + 1, |_| false, || false),
        Err(Error::InvalidParameter(_))
    ));
}

#[test]
fn gathered_work_reads_only_selected_cached_centres_after_the_original_is_released() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([6000, 12000, 9000]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let weak = Arc::downgrade(&scan);
    let sampler = CameraSampler::new(renderer.evaluation(), &queue, &scan, None).unwrap();
    drop(scan);
    assert!(weak.upgrade().is_none());
    let count = crate::roll_analysis::MAX_SAMPLES_PER_FRAME;
    let image = sampler.gathered(vec![0; count]).unwrap();
    let request = renderer
        .evaluation()
        .request(
            image.clone(),
            evaluation::Region {
                bounds: image.domain().finite().unwrap(),
                grid: image.domain().grid,
            },
            crate::roll_analysis::response::BUDGET,
        )
        .unwrap();
    let mut delivered = 0;
    let stats = renderer
        .evaluation()
        .read(
            &queue,
            &request,
            || false,
            |_, pixels| {
                delivered += pixels.len();
                assert!(pixels.iter().all(|p| p[3] == 0.));
                Ok(())
            },
        )
        .unwrap()
        .unwrap();
    assert_eq!(delivered, count);
    assert_eq!(stats.source_cells, count as u64);
    assert!(stats.submissions <= 8, "{stats:?}");
}

#[test]
fn flat_corrected_camera_samples_are_kept_even_with_very_low_signal() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([2; 3]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let raw = crate::scan::CameraReference::new(&scan, renderer.evaluation(), &queue).unwrap();
    let a = scan.area();
    let scan_field = Some(Arc::new(
        crate::flat_field::FlatField::from_nodes(
            [a.x, a.y, a.width, a.height],
            [2, 2],
            vec![
                DVec3::splat(0.1),
                DVec3::splat(2.),
                DVec3::splat(0.1),
                DVec3::splat(2.),
            ],
        )
        .unwrap(),
    ));
    let sampler =
        CameraSampler::new(renderer.evaluation(), &queue, &scan, scan_field.clone()).unwrap();
    let area = SourceRegion::from([a.x + 8, a.y + 8, 48, 48]);
    let actual = sampler
        .sample(area, 16, |_| true, || false)
        .unwrap()
        .unwrap();
    let points = positions(a, area, area.x, 16);
    let expected: Vec<_> = points
        .iter()
        .map(|&[x, y]| raw.corrected(scan_field.as_deref(), [x, y]).unwrap())
        .collect();
    assert!(expected.iter().any(|p| p.min_element() < 1. / 65535.));
    assert!(expected.iter().any(|p| p.min_element() > 1. / 65535.));
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        assert!((*actual - expected).abs().max_element() < 2e-6 * expected.abs().max_element());
    }
}

#[test]
fn one_cached_payload_supports_changed_regions_and_correction_without_original_pixels() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    for rgb in [[6000, 12000, 9000], [2; 3], [65535; 3]] {
        let file = crate::raw::fixture::bayer_dng_with_rgb(rgb);
        let scan = LoadedCapture::open(file.path()).unwrap();
        let a = scan.area();
        let weak = Arc::downgrade(&scan);
        let input = Arc::new(
            SourceGrid::capture(&scan, renderer.evaluation(), &queue, || false)
                .unwrap()
                .unwrap(),
        );
        let bytes = input.retained_bytes();
        drop(scan);
        assert!(weak.upgrade().is_none());
        let reference = LoadedCapture::open(file.path()).unwrap();
        let raw =
            crate::scan::CameraReference::new(&reference, renderer.evaluation(), &queue).unwrap();
        for field in [None, Some(variable_field(a))] {
            let reference_field = field.clone();
            let sampler =
                CameraSampler::retained(renderer.evaluation(), &queue, input.clone(), field)
                    .unwrap();
            assert!(Arc::ptr_eq(&sampler.input, &input));
            for minimum_x in [a.x, a.x + 12] {
                let actual = sampler
                    .sample(a, 16, |p| p.x >= minimum_x, || false)
                    .unwrap()
                    .unwrap();
                let expected: Vec<_> = positions(a, a, minimum_x, 16)
                    .iter()
                    .map(|&[x, y]| raw.corrected(reference_field.as_deref(), [x, y]).unwrap())
                    .collect();
                assert_eq!(actual.len(), expected.len());
                for (actual, expected) in actual.iter().zip(expected) {
                    assert!(
                        (*actual - expected).abs().max_element()
                            < 2e-6 * expected.abs().max_element()
                    );
                }
            }
            assert_eq!(input.retained_bytes(), bytes);
        }
        let weak = Arc::downgrade(&input);
        drop(input);
        assert!(
            weak.upgrade().is_none(),
            "completed GPU queries must not pin the cached payload"
        );
    }
}

#[test]
fn native_white_remains_usable_evidence() {
    let (_device, queue, renderer) = crate::photographic::test_support::render_context();
    let file = crate::raw::fixture::bayer_dng_with_rgb([65535; 3]);
    let scan = LoadedCapture::open(file.path()).unwrap();
    let sampler = CameraSampler::new(renderer.evaluation(), &queue, &scan, None).unwrap();
    let actual = sampler
        .sample(scan.area(), 1, |_| true, || false)
        .unwrap()
        .unwrap();
    assert_eq!(actual, vec![DVec3::ONE]);
}
