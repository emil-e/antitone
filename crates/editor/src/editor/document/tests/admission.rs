use super::*;
use crate::project_fixtures::ProjectFixture;
use crate::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    geometry::SourcePoint,
    processing::FilmBaseline,
    project::AdjustmentLayers,
};
use glam::DVec3;

async fn device() -> wgpu::Device {
    let instance = crate::gpu::instance();
    let adapter = instance.request_adapter(&Default::default()).await.unwrap();
    crate::gpu::submission::request_device(&adapter, &Default::default())
        .await
        .unwrap()
        .0
}

fn layers() -> AdjustmentLayers {
    let mut layers = AdjustmentLayers::default();
    for (name, mask, photo) in [
        (
            "Linear",
            AdjustmentLayerCoverage::Linear {
                start: SourcePoint([100., 100.]),
                end: SourcePoint([800., 500.]),
            },
            GradeSettings {
                exposure: 0.25,
                contrast: crate::grade::ContrastSettings {
                    amount: 1.01,
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
        (
            "Radial",
            AdjustmentLayerCoverage::Radial {
                center: SourcePoint([450., 300.]),
                radii: [300., 200.],
                angle: 0.3,
                feather: 0.8,
            },
            GradeSettings {
                exposure: -0.125,
                saturation: crate::grade::SaturationSettings {
                    amount: 1.02,
                    ..Default::default()
                },
                ..Default::default()
            },
        ),
    ] {
        layers
            .add(
                name.into(),
                AdjustmentLayer {
                    mask,
                    grade: photo,
                    enabled: true,
                    invert: false,
                    strength: 0.6,
                },
            )
            .unwrap();
    }
    layers
}

fn tiny_mask() -> AdjustmentLayers {
    let mut layers = AdjustmentLayers::default();
    layers
        .add(
            "Unrepresentable mask".into(),
            AdjustmentLayer {
                mask: AdjustmentLayerCoverage::Radial {
                    center: SourcePoint([0., 0.]),
                    radii: [f64::MIN_POSITIVE, 1.],
                    angle: 0.,
                    feather: 0.5,
                },
                grade: GradeSettings {
                    exposure: 1.,
                    ..Default::default()
                },
                enabled: true,
                invert: false,
                strength: 1.,
            },
        )
        .unwrap();
    layers
}

fn calibrated(directory: &Path) -> Document {
    let mut document = fixture(directory);
    *document.project.input.film_baseline_mut().unwrap() = FilmBaseline::default();
    document.project.set_dmin(Some([0.2, 0.15, 0.1]));
    document.project.photos[0].adjustment_layers = Some(layers());
    document
}

#[test]
fn photographic_construction_is_read_only_and_requires_calibration_only_for_positive_work() {
    pollster::block_on(async {
        let device = device().await;
        let directory = tempfile::tempdir().unwrap();
        let document = calibrated(directory.path());
        let before = document.project.clone();
        let id = document.project.photos[0].id;
        for limits in [device.limits(), wgpu::Limits::default()] {
            crate::editor::tests::photograph(&document, id, &limits).unwrap();
            assert_eq!(document.project, before);
        }
        let mut uncalibrated = document.clone();
        uncalibrated.project.set_dmin(None);
        serde_json::to_value(&uncalibrated.project).unwrap();
        assert!(
            crate::editor::tests::photograph(&uncalibrated, id, &device.limits()).is_err(),
            "valid saved layer intent cannot fabricate a calibrated positive"
        );
        uncalibrated.project.photos[0]
            .adjustment_layers
            .as_mut()
            .unwrap()
            .clear();
        serde_json::to_value(&uncalibrated.project).unwrap();
    });
}

#[test]
fn an_unrepresentable_mask_does_not_make_either_photo_unusable() {
    pollster::block_on(async {
        let device = device().await;
        let directory = tempfile::tempdir().unwrap();
        let mut document = calibrated(directory.path());
        let good = document.project.photos[0].id;
        let bad = document.project.photos[1].id;
        document.project.photo_mut(bad).unwrap().adjustment_layers = Some(tiny_mask());
        serde_json::to_value(&document.project).unwrap();
        let before = document.project.clone();
        crate::editor::tests::photograph(&document, good, &device.limits()).unwrap();
        crate::editor::tests::photograph(&document, bad, &device.limits()).unwrap();
        assert_eq!(document.project, before);
        let layers = document
            .project
            .photo_mut(bad)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap();
        let id = layers.records()[0].id;
        layers.edit(id, |layer| layer.enabled = false).unwrap();
        assert!(layers.edit(id, |layer| layer.strength = f64::NAN).is_err());
        crate::editor::tests::photograph(&document, bad, &device.limits()).unwrap();
    });
}

#[test]
fn correction_retains_calibration_on_save() {
    let directory = tempfile::tempdir().unwrap();
    let mut document = calibrated(directory.path());
    let calibration = document.project.calibration().unwrap().unwrap();
    let photo = &document.project.photos[0];
    let field = Arc::new(
        crate::flat_field::FlatField::from_nodes(
            document.fixture_area(photo.id),
            [2, 2],
            vec![DVec3::new(1.1, 0.9, 1.2); 4],
        )
        .unwrap(),
    );
    let settings =
        crate::flat_field::FlatFieldSettings::new(photo.source.file_name().unwrap(), field);
    *document.project.input.flat_field_mut().unwrap() = Some(settings);
    assert_eq!(Some(calibration), document.project.calibration().unwrap());
    let path = directory.path().join("correction.antitone");
    let saved = document.save(&path, Save::New).unwrap();
    assert_eq!(Document::open(&path).unwrap().project, saved.project);
}

#[test]
fn persistence_preserves_mask_intent_independently_of_rendering() {
    pollster::block_on(async {
        let device = device().await;
        let directory = tempfile::tempdir().unwrap();
        let mut document = calibrated(directory.path());
        let reference = document.project.photos[1].clone();
        document
            .project
            .photo_mut(reference.id)
            .unwrap()
            .adjustment_layers = Some(layers());
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes([12, 12, 62, 62], [2, 2], vec![DVec3::ONE; 4])
                .unwrap(),
        );
        *document.project.input.flat_field_mut().unwrap() = Some(
            crate::flat_field::FlatFieldSettings::new(reference.source.file_name().unwrap(), map),
        );
        let ordered = document.project.photos[0].id;
        document.project.remove_from_filmstrip(ordered).unwrap();
        assert_eq!(
            document.project.photo_ids().collect::<Vec<_>>(),
            vec![reference.id]
        );
        assert_eq!(document.project.photos.len(), 1);
        assert_eq!(
            document.project.input.flat_field().unwrap().reference_name,
            "two.ARW"
        );
        let path = directory.path().join("reference.json");
        let saved = document.save(&path, Save::New).unwrap();
        assert!(document.dirty());
        assert!(!saved.dirty());
        for name in ["one.ARW", "two.ARW"] {
            std::fs::remove_file(directory.path().join(name)).unwrap();
        }
        let opened = Document::open(&path).unwrap();
        assert_eq!(opened.project, saved.project);
        assert_eq!(opened.ids.next_layer(&opened.project.photos[0]), 3);
        let mut edited = saved.clone();
        edited.project.photos[0].adjustment_layers = Some(tiny_mask());
        let before = edited.project.clone();
        let bytes = std::fs::read(&path).unwrap();
        crate::editor::tests::photograph(&edited, reference.id, &device.limits()).unwrap();
        let written = edited.save(&path, Save::Replace).unwrap();
        assert_eq!(edited.project, before);
        assert!(edited.dirty());
        assert_ne!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(Document::open(&path).unwrap().project, written.project);
        let complete = std::fs::read(&path).unwrap();
        edited.project.photos[0].source = crate::project::Source::capture(Default::default());
        assert!(edited.save(&path, Save::Replace).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), complete);
        assert_eq!(saved.project, opened.project);
    });
}

#[test]
fn authored_raw_metadata_open_and_duplicate_import_preserve_linear_radial_records_and_ids() {
    let raw = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/patches.dng");
    let mut document = Document::default();
    document
        .import_with_progress(std::slice::from_ref(&raw), &Default::default(), |_, _| {})
        .unwrap();
    document.project.set_dmin(Some([0.2, 0.15, 0.1]));
    document.project.photos[0].adjustment_layers = Some(layers());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("masks.json");
    let saved = document.save(&path, Save::New).unwrap();
    let mut opened = Document::open(&path).unwrap();
    assert_eq!(opened.project, saved.project);
    opened
        .import_with_progress(&[raw.clone(), raw], &Default::default(), |_, _| {})
        .unwrap();
    assert_eq!(opened.project, saved.project);
    assert!(!opened.dirty());
}
