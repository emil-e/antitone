#![cfg(all(feature = "raw", feature = "dng-sdk", feature = "project"))]

#[cfg(all(
    feature = "gpu",
    feature = "export",
    feature = "ocio-reference",
    target_os = "macos"
))]
#[path = "support/ocio.rs"]
mod ocio;
#[cfg(all(
    feature = "gpu",
    feature = "export",
    feature = "ocio-reference",
    target_os = "macos"
))]
#[path = "support/reference_export.rs"]
mod reference_export;

use antitone::{
    processing::InputSettings,
    project::{Project, Save, Source, SourceId},
    raw::{DemosaicBackend, RawFile, Rect},
    scan::DevelopedSource,
    source::Development,
    source::{SourceCache, SourceKey},
};
use glam::DVec3;
use std::{path::Path, sync::Arc};

#[path = "support/dng_fixture.rs"]
mod dng_fixture;
#[path = "support/dng_opcodes.rs"]
mod dng_opcodes;
#[path = "support/fixture_path.rs"]
mod fixture_path;
use dng_fixture::{Fixture, Opcode};
#[cfg(all(feature = "gpu", feature = "export"))]
#[path = "support/output.rs"]
mod authored_export;
#[cfg(all(feature = "gpu", feature = "export"))]
#[path = "dng_integration/highlight_consumers.rs"]
mod highlight_consumers;
#[path = "dng_integration/highlights.rs"]
mod highlights;
#[cfg(all(feature = "gpu", feature = "export"))]
#[path = "support/render_fixture.rs"]
mod render_fixture;

#[cfg(all(
    feature = "gpu",
    feature = "export",
    feature = "ocio-reference",
    target_os = "macos"
))]
#[path = "dng_integration/exports.rs"]
mod exports;

fn record(path: &Path, scan: &DevelopedSource) -> antitone::source::ResolvedSource {
    let development =
        Development::from_developed(scan, antitone::project::DevelopmentWhiteBalance::AsShot)
            .unwrap();
    let registration = Source {
        id: SourceId(0),
        capture_time: None,
        starting_ev: None,

        path: path.into(),

        white_balance: Some(antitone::project::RecordedWhiteBalance {
            mode: antitone::project::DevelopmentWhiteBalance::Unity,
            gains: development.white_balance,
        }),

        repairs: Default::default(),
        adjustment_layers: Some(antitone::project::AdjustmentLayers::with_global(
            Default::default(),
        )),
        orientation: Default::default(),
        crop: None,
    };
    antitone::source::ResolvedSource {
        source: registration,
        development,
    }
}

#[test]
fn sdk_scan_preserves_the_fixed_basis_and_continuous_samples() {
    let mut fixture = Fixture {
        marker: Some((30, 28, 4160)),
        ..Default::default()
    };
    fixture.lists[1].push(Opcode::gain(0.5, 1));
    fixture.lists[2].push(Opcode::warp(&[[1., 0.02, 0., 0., 0., 0.]], [0.5, 0.5]));
    let file = fixture.write();
    let wb = [2., 1., 1.5, 1.];
    let scan = DevelopedSource::open(file.path(), Some(wb)).unwrap();
    assert_eq!(scan.demosaic_backend(), DemosaicBackend::DngSdk);
    assert_eq!(scan.white_balance(), wb);
    assert_eq!(scan.area(), Rect::from([3, 5, 48, 46]));
    assert!(scan.metadata().lens_identity().unwrap().is_none());
    let image = scan.camera_image().unwrap();
    assert!(image.is_continuous());
    let actual = image.pixel(12, 12).unwrap();
    let expected = DVec3::new(0.25, 0.1875, 0.375);
    assert!((actual - expected).abs().max_element() < 1e-7);
    let neutral = scan.camera_to_ap1() * DVec3::ONE;
    assert!((neutral - DVec3::ONE).abs().max_element() < 2e-6);
    let lease = scan.clone();
    drop(scan);
    std::thread::spawn(move || {
        let actual = lease.camera_image().unwrap().pixel(12, 12).unwrap();
        assert!((actual - expected).abs().max_element() < 1e-7);
    })
    .join()
    .unwrap();
}

#[test]
fn lossless_jpeg_14bit_preserves_developed_pixels() {
    let plain = Fixture {
        bits: 14,
        ramp: true,
        marker: Some((30, 28, 65)),
        ..Default::default()
    }
    .write();
    let compressed = Fixture {
        bits: 14,
        lossless_jpeg: true,
        ramp: true,
        marker: Some((30, 28, 65)),
        ..Default::default()
    }
    .write();
    let a = DevelopedSource::open(plain.path(), None).unwrap();
    let b = DevelopedSource::open(compressed.path(), None).unwrap();
    assert_eq!(a.dimensions().unwrap(), b.dimensions().unwrap());
    let (width, height) = a.dimensions().unwrap();
    for y in 0..height {
        for x in 0..width {
            assert_eq!(a.pixel(x, y).unwrap(), b.pixel(x, y).unwrap());
        }
    }
}

#[test]
fn linear_rgb_header_describes_the_admitted_continuous_camera_source() {
    let file = Fixture {
        orientation: 6,
        ..Fixture::lossless_linear_rgb()
    }
    .write();
    let (raw, expected) = Development::read_header(
        file.path(),
        antitone::project::DevelopmentWhiteBalance::AsShot,
        None,
    )
    .unwrap();
    assert!(raw.camera_image().is_err());
    assert!(raw.metadata().uses_sdk());
    assert_eq!(expected.layout.dimensions, [56, 56]);
    assert_eq!(expected.layout.active_area, [3, 5, 48, 46]);
    assert_eq!(
        raw.metadata().photo_orientation().unwrap(),
        antitone::geometry::Orientation {
            turns: antitone::geometry::QuarterTurns::One,
            ..Default::default()
        }
    );

    let developed = DevelopedSource::from_raw(raw, Some(expected.white_balance)).unwrap();
    assert_eq!(
        Development::from_developed(
            &developed,
            antitone::project::DevelopmentWhiteBalance::AsShot
        )
        .unwrap(),
        expected
    );
    let image = developed.camera_image().unwrap();
    assert!(image.is_continuous());
    assert_eq!(
        image.pixel(12, 12).unwrap(),
        DVec3::new(960., 2240., 4032.) / 4096.
    );
}

#[test]
fn shared_sdk_repairs_in_range_bad_pixel_markers_for_measurements() {
    let mut fixture = Fixture {
        marker: Some((30, 28, 1000)),
        ..Default::default()
    };
    fixture.lists[0].push(Opcode::bad_pixels(1000, 2));
    let file = fixture.write();
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    let expected = DVec3::new(0.25, 0.375, 0.5);
    let measured =
        antitone::sampling::camera::reference(&scan, None, Rect::from([24, 24, 1, 1])).unwrap();
    assert!((measured - expected).abs().max_element() < 1e-7);
}

#[test]
fn shared_sdk_measurements_accept_repaired_sensor_black() {
    let mut fixture = Fixture {
        marker: Some((30, 28, 64)),
        ..Default::default()
    };
    fixture.lists[0].push(Opcode::bad_pixels(64, 2));
    let file = fixture.write();
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    let repaired =
        antitone::sampling::camera::reference(&scan, None, Rect::from([24, 24, 1, 1])).unwrap();
    assert!(
        (repaired - DVec3::new(0.25, 0.375, 0.5))
            .abs()
            .max_element()
            < 1e-7
    );
}

fn uniform_source(code: u16) -> fixture_path::FixturePath {
    let file = Fixture::default().write();
    let mut bytes = std::fs::read(file.path()).unwrap();
    let start = bytes.len() - 64 * 64 * 2;
    for site in bytes[start..].as_chunks_mut::<2>().0 {
        site.copy_from_slice(&code.to_le_bytes());
    }
    std::fs::write(file.path(), bytes).unwrap();
    file
}

#[test]
fn developed_white_remains_usable_for_reference_analysis_and_flat_field_estimation() {
    let file = uniform_source(4160);
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    assert_eq!(
        antitone::sampling::camera::reference(&scan, None, scan.area()).unwrap(),
        DVec3::ONE
    );
    let samples =
        antitone::roll_analysis::scalar::samples(&scan, None, scan.area(), 1, |_| true, || false)
            .unwrap()
            .unwrap();
    assert_eq!(samples.attempted, 1);
    assert_eq!(samples.pixels, vec![DVec3::ONE]);

    // A constant reference has no spatial illumination variation, even at sensor white.
    let field = antitone::flat_field::reference::estimate(&scan, scan.area()).unwrap();
    let first = field.nodes()[0];
    assert!(
        field
            .nodes()
            .iter()
            .all(|&gain| (gain - first).abs().max_element() < 1e-12)
    );
    let corrected = scan.camera_to_ap1() * first;
    assert!((corrected - DVec3::splat(corrected.y)).abs().max_element() < 2e-6);
    assert_eq!(
        antitone::sampling::camera::reference(&scan, None, scan.area()).unwrap(),
        DVec3::ONE
    );
}

#[test]
fn zero_signal_is_sampled_but_cannot_define_a_reference_or_flat_field() {
    let file = uniform_source(64);
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    assert!(matches!(
        antitone::sampling::camera::reference(&scan, None, scan.area()),
        Err(antitone::Error::UnusableSample(_))
    ));
    let samples =
        antitone::roll_analysis::scalar::samples(&scan, None, scan.area(), 1, |_| true, || false)
            .unwrap()
            .unwrap();
    assert_eq!(samples.attempted, 1);
    assert_eq!(samples.pixels, vec![DVec3::ZERO]);
    assert!(matches!(
        antitone::flat_field::reference::estimate(&scan, scan.area()),
        Err(antitone::Error::UnusableSample(_))
    ));
}

#[test]
fn sdk_project_roundtrip_restores_accepted_wb_and_cache_keeps_interpretations_distinct() {
    let file = Fixture {
        neutral: [(1, 2), (1, 1), (2, 3)],
        ..Default::default()
    }
    .write();
    let scan = DevelopedSource::open(file.path(), None).unwrap();
    assert_eq!(scan.white_balance(), [2., 1., 1.5, 1.]);
    let source = record(file.path(), &scan);
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Project::default()
    };
    let id = project.add_source(source.source).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("sdk.antitone");
    project.save(&path, Save::New).unwrap();
    let loaded = Project::load(&path).unwrap();
    serde_json::to_value(&loaded).unwrap();
    let reopened = DevelopedSource::open(
        &loaded.source(id).unwrap().path,
        loaded.source(id).unwrap().white_balance.map(|wb| wb.gains),
    )
    .unwrap();
    assert_eq!(reopened.area(), scan.area());
    let observed = Development::from_developed(
        &reopened,
        antitone::project::DevelopmentWhiteBalance::AsShot,
    )
    .unwrap();
    let key = SourceKey::capture(file.path(), &observed).unwrap();
    let store = SourceCache::new(u64::MAX);
    store
        .publish_source(key.clone(), scan.clone())
        .unwrap()
        .unwrap();
    assert!(Arc::ptr_eq(&store.get(&key).unwrap(), &scan));
    let mut old_project = loaded.clone();
    let recipe = loaded.image_recipe(id, reopened.area().into()).unwrap();
    recipe.neutral.require_source(&reopened).unwrap();
    let mut wrong = observed;
    wrong.white_balance[0] *= 2.;
    let stale = SourceKey::capture(file.path(), &wrong).unwrap();
    assert_ne!(stale, key);
    assert!(store.get(&stale).is_none());
    assert!(store.publish_source(stale, scan.clone()).is_err());
    old_project
        .source_mut(id)
        .unwrap()
        .white_balance
        .as_mut()
        .unwrap()
        .gains = wrong.white_balance;
    assert!(
        old_project
            .image_recipe(id, reopened.area().into())
            .unwrap()
            .neutral
            .require_source(&reopened)
            .is_err()
    );
}

#[test]
fn sdk_flat_reference_uses_camera_coordinates_without_saved_opcode_fingerprints() {
    let plain = Fixture::default().write();
    let mut fixture = Fixture::default();
    fixture.lists[1].push(Opcode::gain(0.5, 1));
    let gained = fixture.write();
    let a = DevelopedSource::open(plain.path(), None).unwrap();
    let b = DevelopedSource::open(gained.path(), None).unwrap();
    let reference = record(plain.path(), &a);
    let other = record(gained.path(), &b);
    assert_eq!(
        reference.development.layout.dimensions,
        other.development.layout.dimensions
    );
    assert_eq!(
        reference.development.camera_to_ap1,
        other.development.camera_to_ap1
    );
    let area = a.area();
    let map = antitone::flat_field::FlatField::from_nodes(
        [area.x, area.y, area.width, area.height],
        [2, 2],
        vec![DVec3::ONE; 4],
    )
    .unwrap();
    let settings =
        antitone::flat_field::FlatFieldSettings::new(reference.source.path.clone(), Arc::new(map));
    assert_eq!(
        settings.reference_name,
        plain.path().file_name().unwrap().to_string_lossy()
    );
    assert_eq!(
        settings
            .map
            .gain([f64::from(area.x) + 0.5, f64::from(area.y) + 0.5])
            .unwrap(),
        DVec3::ONE
    );
}

#[test]
fn large_corner_gain_keeps_picture_samples_usable() {
    let mut fixture = Fixture::default();
    let mut gain = Opcode::gain(1., 1);
    // Apply the large gain only at the far corner of the gain map.
    let last = gain.data.len() - 4;
    gain.data[last..].copy_from_slice(&32_f32.to_be_bytes());
    fixture.lists[1].push(gain);
    let file = fixture.write();
    let scan = DevelopedSource::open(file.path(), Some([1.; 4])).unwrap();
    let pixel = scan.pixel(4, 6).unwrap();
    assert!(
        pixel.is_finite()
            && pixel.min_element() > 0.
            && pixel.max_element() < 1.
            && pixel.max_element() - pixel.min_element() > 0.05,
        "{pixel:?}"
    );
    let interpretation = antitone::processing::Inversion::new(antitone::processing::Calibration {
        dmin: DVec3::splat(0.7),
        dmax: DVec3::splat(0.001),
    })
    .unwrap();
    assert!(interpretation.apply(pixel).unwrap().rgb.is_finite());
}

#[test]
fn sdk_runtime_wb_rejects_unequal_greens_and_out_of_range_gains_and_normalizes_valid_requests() {
    let file = Fixture::default().write();
    for wb in [[2., 1., 1.5, 0.75], [512., 1., 1., 1.]] {
        assert!(DevelopedSource::open(file.path(), Some(wb)).is_err());
    }
    let requested = Some([4., 2., 3., 2.]);
    let (raw, expected) = Development::read_header(
        file.path(),
        antitone::project::DevelopmentWhiteBalance::AsShot,
        requested,
    )
    .unwrap();
    assert!(raw.metadata().uses_sdk());
    assert_eq!(expected.white_balance, [2., 1., 1.5, 1.]);

    let (as_shot_raw, as_shot) = Development::read_header(
        file.path(),
        antitone::project::DevelopmentWhiteBalance::AsShot,
        None,
    )
    .unwrap();
    assert_ne!(as_shot.white_balance, expected.white_balance);
    assert_ne!(as_shot.camera_to_ap1, expected.camera_to_ap1);
    let developed = DevelopedSource::from_raw(as_shot_raw, requested).unwrap();
    assert_eq!(
        Development::from_developed(
            &developed,
            antitone::project::DevelopmentWhiteBalance::AsShot
        )
        .unwrap(),
        expected
    );
}

#[test]
fn shared_source_open_rejects_required_instructions_before_any_libraw_fallback() {
    let mut fixture = Fixture::default();
    fixture.lists[1].push(Opcode::unknown(false));
    let file = fixture.write();
    assert!(RawFile::open(file.path()).is_err());
    assert!(DevelopedSource::open(file.path(), None).is_err());
}

#[test]
fn header_open_does_not_accept_missing_sensor_payload_as_a_completed_source() {
    let file = Fixture::default().write();
    let mut bytes = std::fs::read(file.path()).unwrap();
    bytes.truncate(bytes.len() - 64 * 64 * 2);
    std::fs::write(file.path(), bytes).unwrap();
    assert!(RawFile::open(file.path()).is_ok());
    assert!(DevelopedSource::open(file.path(), None).is_err());
}

#[test]
#[ignore = "read-only supplied cameras; set ANTITONE_DNG_SAMPLE_DIR, full-resolution cold development"]
fn supplied_cameras_share_editor_source_and_saved_project_contracts() {
    let directory =
        std::env::var_os("ANTITONE_DNG_SAMPLE_DIR").expect("set ANTITONE_DNG_SAMPLE_DIR");
    for name in [
        "leica-m9.dng",
        "ricoh-gr-iii.dng",
        "ricoh-gr-iiix.dng",
        "leica-q2.dng",
    ] {
        let path = Path::new(&directory).join(name);
        let started = std::time::Instant::now();
        let scan = DevelopedSource::open(&path, None).unwrap();
        let wb = scan.white_balance();
        let dimensions = scan.dimensions().unwrap();
        let area = scan.area();
        let point = (area.x + area.width / 2, area.y + area.height / 2);
        let before = scan
            .camera_image()
            .unwrap()
            .pixel(point.0, point.1)
            .unwrap();
        assert!(before.is_finite());
        assert!(scan.camera_image().unwrap().is_continuous());
        assert_eq!(scan.demosaic_backend(), DemosaicBackend::DngSdk);
        let (w, h, proxy) = scan.preview_source(256).unwrap();
        assert_eq!(proxy.len(), w as usize * h as usize);
        let mut project = Project {
            input: InputSettings::Digital {},
            ..Project::default()
        };
        let id = project.add_source(record(&path, &scan).source).unwrap();
        let temporary = tempfile::tempdir().unwrap();
        let destination = temporary.path().join("camera.antitone");
        project.save(&destination, Save::New).unwrap();
        println!(
            "{name} dimensions={dimensions:?} area={area:?} WB={wb:?} retained_bytes={:?} cold_seconds={:.3}",
            scan.retained_bytes(),
            started.elapsed().as_secs_f64()
        );
        drop(scan);
        let loaded = Project::load(&destination).unwrap();
        serde_json::to_value(&loaded).unwrap();
        let source = loaded.source(id).unwrap();
        let reopened = DevelopedSource::open(&source.path, loaded.acquisition_wb()).unwrap();
        let observed = Development::from_developed(
            &reopened,
            antitone::project::DevelopmentWhiteBalance::AsShot,
        )
        .unwrap();
        assert_eq!(reopened.area(), area);
        assert_eq!(observed.white_balance, source.white_balance.unwrap().gains);
        assert_eq!(
            reopened
                .camera_image()
                .unwrap()
                .pixel(point.0, point.1)
                .unwrap(),
            before
        );
        let key = SourceKey::capture(&source.path, &observed).unwrap();
        let store = SourceCache::new(u64::MAX);
        store
            .publish_source(key.clone(), reopened.clone())
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&store.get(&key).unwrap(), &reopened));
    }
}

#[test]
#[ignore = "read-only supplied M9; full-resolution decode, bounded proxy/measurement outputs"]
fn supplied_m9_shared_source_and_project_roundtrip() {
    let path = std::env::var_os("ANTITONE_M9_SAMPLE").expect("set ANTITONE_M9_SAMPLE");
    let path = Path::new(&path);
    let scan = DevelopedSource::open(path, None).unwrap();
    let dimensions = scan.dimensions().unwrap();
    assert_eq!(dimensions, (5216, 3472));
    assert_eq!(scan.area(), Rect::from([2, 2, 5212, 3468]));
    let wb = scan.white_balance();
    let before = scan.camera_image().unwrap().pixel(1024, 1024).unwrap();
    let (w, h, proxy) = scan.preview_source(256).unwrap();
    assert_eq!(proxy.len(), w as usize * h as usize);
    let mut project = Project {
        input: InputSettings::Digital {},
        ..Project::default()
    };
    let id = project.add_source(record(path, &scan).source).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let destination = directory.path().join("m9.antitone");
    project.save(&destination, Save::New).unwrap();
    drop(scan);
    let loaded = Project::load(&destination).unwrap();
    serde_json::to_value(&loaded).unwrap();
    let source = loaded.source(id).unwrap();
    let scan = DevelopedSource::open(&source.path, loaded.acquisition_wb()).unwrap();
    assert_eq!(scan.area(), Rect::from([2, 2, 5212, 3468]));
    assert_eq!(
        scan.camera_image().unwrap().pixel(1024, 1024).unwrap(),
        before
    );
    println!(
        "M9 shared/project dimensions={dimensions:?} WB={wb:?} retained_bytes={:?} proxy={w}x{h}",
        scan.retained_bytes()
    );
}
