#![cfg(all(feature = "raw", feature = "gpu", target_os = "macos"))]

use antitone::{
    evaluation::Context,
    flat_field::{FlatField, reference as reference_field},
    gpu::{submission::Queue, test_device},
    photographic::camera,
    processing::Calibration,
    raw::Rect,
    sampling::camera::reference as measure_reference,
    scan::{CameraReference, CapturedSource},
};
use glam::DVec3;
use std::{fs, path::PathBuf, sync::Arc};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw")
        .join(name)
}

fn correction_fixture(context: &Context, queue: &Queue) -> (Arc<CapturedSource>, Arc<FlatField>) {
    let reference = CapturedSource::open(&fixture("bare-light.dng")).unwrap();
    assert_eq!(reference.capture().header().geometry.raster, [384, 320]);
    assert_eq!(reference.area(), Rect::from([8, 8, 368, 304]));
    let light = camera::camera_source(&reference).unwrap();
    // The full reference is lit. Discarding one boundary cell on the
    // 256 x 211 measurement grid trims 1.44 pixels per side, rounded to one.
    assert_eq!(
        reference_field::suggest_from_light(
            context,
            queue,
            light.clone(),
            reference.info().transforms.unity,
            || false
        )
        .unwrap(),
        Some(Rect::from([9, 9, 366, 302]))
    );
    let map = reference_field::estimate_from_light(
        context,
        queue,
        light,
        [16, 16, 352, 288].into(),
        || false,
    )
    .unwrap();
    let scan = CapturedSource::open(&fixture("illuminated-patches.dng")).unwrap();
    assert_eq!(scan.capture().header().geometry.raster, [384, 320]);
    assert_eq!(scan.area(), reference.area());
    assert_eq!(scan.camera_model(), reference.camera_model());
    assert_eq!(scan.info(), reference.info());
    (scan, Arc::new(map))
}

fn calibration(
    scan: &CapturedSource,
    map: &FlatField,
    context: &Context,
    queue: &Queue,
) -> Calibration {
    Calibration {
        dmin: measure_reference(
            scan,
            Some(map),
            Rect {
                x: 16,
                y: 16,
                width: 32,
                height: 32,
            },
            context,
            queue,
        )
        .unwrap(),
    }
}

#[test]
fn authored_bare_light_corrected_by_itself_matches_its_original_center() {
    let (device, queue) = test_device();
    let context = Context::new(&device, Default::default());
    let reference = CapturedSource::open(&fixture("bare-light.dng")).unwrap();
    let light = camera::camera_source(&reference).unwrap();
    // Offset the rectangle so its midpoint is not the image centre.
    let map = Arc::new(
        reference_field::estimate_from_light(
            &context,
            &queue,
            light,
            [96, 16, 264, 288].into(),
            || false,
        )
        .unwrap(),
    );
    let image = CameraReference::new(&reference, &context, &queue).unwrap();
    let center = image.sample([191, 159]).unwrap();
    let points = [(191, 159), (104, 32), (351, 287)];
    assert!(
        (image.sample([104, 32]).unwrap() - center)
            .abs()
            .max_element()
            > 0.02
    );
    assert!(
        (map.gain([192., 160.]).unwrap() - DVec3::ONE)
            .abs()
            .max_element()
            < 2e-12
    );

    for (x, y) in points {
        // Four sensor codes cover the half-pixel centre offset, quantization and fitting.
        let actual = image.corrected(Some(&map), [x, y]).unwrap();
        assert!(
            (actual - center).abs().max_element() < 4. / 4031.,
            "{x},{y}: {actual:?}"
        );
    }
}

#[test]
fn reference_estimation_bounds_the_support_to_the_developed_image() {
    let (device, queue) = test_device();
    let context = Context::new(&device, Default::default());
    let reference = CapturedSource::open(&fixture("bare-light.dng")).unwrap();
    let light = camera::camera_source(&reference).unwrap();
    let area = reference.area();
    let estimate = |region| {
        reference_field::estimate_from_light(&context, &queue, light.clone(), region, || false)
    };
    assert!(matches!(
        estimate([area.x, area.y, 0, area.height].into()),
        Err(antitone::Error::UnusableSample(_))
    ));
    for region in [
        [area.x, area.y, area.width + 1, area.height],
        [area.x - 1, area.y, area.width, area.height],
        [area.x, area.y - 1, area.width, area.height],
    ] {
        assert!(matches!(
            estimate(region.into()),
            Err(antitone::Error::InvalidParameter(_))
        ));
    }
}

#[test]
fn authored_bare_light_corrects_known_illumination_and_persists_the_measured_map() {
    let originals = ["bare-light.dng", "illuminated-patches.dng"]
        .map(|name| (fixture(name), fs::read(fixture(name)).unwrap()));
    let (device, queue) = test_device();
    let context = Context::new(&device, Default::default());
    let (scan, map) = correction_fixture(&context, &queue);
    let image = CameraReference::new(&scan, &context, &queue).unwrap();
    let plain = CapturedSource::open(&fixture("illuminated-patches.dng")).unwrap();
    let plain = CameraReference::new(&plain, &context, &queue).unwrap();
    let patches = [
        [3000., 3000., 3000.],
        [128., 128., 128.],
        [1000., 1000., 1000.],
        [2400., 1200., 600.],
        [1200., 2400., 600.],
        [600., 1200., 2400.],
        [3200., 3200., 3200.],
        [600., 1000., 1800.],
        [256., 256., 256.],
        [512., 512., 512.],
        [1024., 1024., 1024.],
        [2048., 2048., 2048.],
    ];
    for y in 0..5 {
        for x in 0..6 {
            let point = [64 * x + 32, 64 * y + 32];
            let u = (2. * (point[0] as f64 + 0.5) - 384.) / 384.;
            let v = (2. * (point[1] as f64 + 0.5) - 320.) / 320.;
            let illumination =
                DVec3::ONE + DVec3::new(0.08, -0.05, 0.03) * u + DVec3::new(-0.04, 0.06, 0.08) * v;
            let gain = map
                .gain([point[0] as f64 + 0.5, point[1] as f64 + 0.5])
                .unwrap();
            // Four authored sensor codes allow quantization/demosaicing and local-fit error.
            assert!((gain - illumination.recip()).abs().max_element() < 4. / 2400.);
            let expected = DVec3::from_array(patches[((y * 6 + x) % 12) as usize]) / 4031.;
            let allowance = 4. / 4031. * map.bounds().1.max_element();
            assert!(
                (image.corrected(Some(&map), [point[0], point[1]]).unwrap() - expected)
                    .abs()
                    .max_element()
                    < allowance
            );
        }
    }
    assert!(
        (plain.sample([32, 32]).unwrap() - image.corrected(Some(&map), [32, 32]).unwrap())
            .abs()
            .max_element()
            > 0.02
    );
    // The authored illumination continues beyond the measurement rectangle.
    // Even at the active corner the estimate should remove most of the shading.
    let illumination = DVec3::ONE
        + DVec3::new(0.08, -0.05, 0.03) * ((8.5 - 192.) / 192.)
        + DVec3::new(-0.04, 0.06, 0.08) * ((8.5 - 160.) / 160.);
    let corrected = illumination * map.gain([8.5, 8.5]).unwrap();
    assert!((corrected - DVec3::ONE).abs().max_element() < 0.01);
    let partial = Arc::new(
        FlatField::from_nodes([372, 0, 16, 16], [2, 2], vec![DVec3::splat(3.); 4]).unwrap(),
    );
    let before = image.corrected(Some(&map), [32, 32]).unwrap();
    assert_eq!(
        image.corrected(Some(&partial), [32, 32]).unwrap(),
        plain.sample([32, 32]).unwrap() * 3.,
    );
    assert_eq!(
        image.corrected(Some(&partial), [374, 10]).unwrap(),
        plain.sample([374, 10]).unwrap() * 3.
    );
    assert_eq!(image.corrected(Some(&map), [32, 32]).unwrap(), before);
    let calibration = calibration(&scan, &map, &context, &queue)
        .validate()
        .unwrap();

    assert!(
        (calibration.dmin - DVec3::splat(3000. / 4031.))
            .abs()
            .max_element()
            < 4. / 4031. * map.bounds().1.max_element()
    );

    #[cfg(feature = "project")]
    {
        use antitone::{
            flat_field::FlatFieldSettings,
            processing::InputSettings,
            project::{Project, Save, Source, SourceId},
        };
        let mut project = Project {
            input: InputSettings::negative(calibration),
            ..Project::default()
        };
        let mut reference_id = None;
        for name in ["illuminated-patches.dng", "bare-light.dng"] {
            let is_reference = name == "bare-light.dng";
            let id = project
                .add_source(Source {
                    starting_ev: None,
                    id: SourceId(0),
                    path: fixture(name),
                    adjustment_layers: Some(
                        antitone::project::AdjustmentLayers::with_default_global(),
                    ),
                    repairs: Default::default(),
                    orientation: Some(Default::default()),
                    crop: None,
                })
                .unwrap();
            if is_reference {
                reference_id = Some(id);
            }
        }
        let reference_id = reference_id.unwrap();
        *project.input.flat_field_mut().unwrap() = Some(FlatFieldSettings::new(
            project.source(reference_id).unwrap().path.clone(),
            map.clone(),
        ));
        project.remove_from_filmstrip(reference_id).unwrap();
        assert!(project.source(reference_id).is_err());
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("corrected.antitone.json");
        project.save(&path, Save::New).unwrap();
        let reopened = Project::load(&path).unwrap();
        assert_eq!(reopened, project);
        assert_eq!(reopened.calibration().unwrap().unwrap(), calibration);
        let restored = CapturedSource::open(&fixture("illuminated-patches.dng")).unwrap();
        let restored = CameraReference::new(&restored, &context, &queue).unwrap();
        let restored_map = &reopened.input.flat_field().unwrap().map;
        for y in (8..312).step_by(7) {
            for x in (8..376).step_by(7) {
                assert_eq!(
                    restored.corrected(Some(restored_map), [x, y]).unwrap(),
                    image.corrected(Some(&map), [x, y]).unwrap()
                );
            }
        }
        assert_eq!(
            image.sample([32, 32]).unwrap(),
            plain.sample([32, 32]).unwrap()
        );
    }
    for (path, original) in originals {
        assert_eq!(fs::read(path).unwrap(), original);
    }
}
