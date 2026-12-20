use super::*;
use crate::application::test_support::with_application;

fn document() -> Document {
    let mut document = Document::default();
    let path = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/roll-0.dng");
    document.import(&[path]).unwrap();
    document.project.set_dmin(Some([0.8; 3]));
    set_map(&mut document, 1.05);
    document
}

fn set_map(document: &mut Document, gain: f64) {
    let area = document.fixture_area(document.project.sources[0].id);
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(area, [2, 2], vec![DVec3::splat(gain); 4])
            .unwrap(),
    );
    *document.project.input.flat_field_mut().unwrap() =
        Some(FlatFieldSettings::new("reference.dng", map));
}

fn limited_device() -> (wgpu::Device, crate::gpu::submission::Queue) {
    let instance = crate::gpu::instance();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    pollster::block_on(crate::gpu::submission::request_device(
        &adapter,
        &wgpu::DeviceDescriptor {
            required_limits: wgpu::Limits {
                max_storage_buffer_binding_size: 1024,
                ..Default::default()
            },
            ..Default::default()
        },
    ))
    .unwrap()
}

#[test]
fn correction_resources_ignore_lut_capacity_and_unrepresentable_photographic_constants() {
    let (device, queue) = limited_device();
    let mut document = document();
    let asset = Arc::new(crate::colour_treatments::LutAsset::new(
        "Unrelated LUT".into(),
        Arc::new(
            crate::colour_treatments::Lut3D::new(5, [0.; 3], [1.; 3], vec![[0.5; 3]; 125]).unwrap(),
        ),
    ));
    assert!(
        crate::photographic::stages::look::Lut::require_limits(&device.limits(), asset.lut())
            .is_err()
    );
    document.project.rendering.lut = Some(asset);
    let source = &mut document.project.sources[0];
    let mut layers = crate::project::AdjustmentLayers::default();
    for _ in 0..10 {
        layers
            .add(
                "Accepted exposure".into(),
                crate::adjustment_layers::AdjustmentLayer::global(GradeSettings {
                    exposure: 16.,
                    ..Default::default()
                }),
            )
            .unwrap();
    }
    source.adjustment_layers = Some(layers);
    // This valid f64 film base cannot be represented by the photographic shader ABI.
    let dmin = 1e-50_f64;
    document.project.set_dmin(Some([dmin; 3]));
    assert_eq!(dmin as f32, 0.);
    assert!(
        crate::editor::processing::source_stages_with_matrix(
            Some(&device),
            document.project.input.clone(),
            document.project.input.film_baseline(),
            &document.project.sources[0],
            document.fixture_area(document.project.sources[0].id),
            glam::DMat3::IDENTITY,
        )
        .is_err(),
        "the captured photograph must really fail shader-constant admission"
    );
    serde_json::to_value(&document.project).unwrap();
    let before = document.project.clone();
    let cache = Arc::new(correction::Cache::new(&device));
    let resources = cache.prepare(
        document
            .project
            .input
            .flat_field()
            .map(|settings| &settings.map),
    );
    let prepared = pollster::block_on(resources.clone().acquire())
        .unwrap()
        .unwrap();
    assert_eq!(
        prepared.field(),
        &document.project.input.flat_field().unwrap().map
    );
    assert!(Arc::ptr_eq(
        &prepared,
        cache
            .prepare(Some(&document.project.input.flat_field().unwrap().map))
            .prepared()
            .unwrap()
    ));
    *document.project.input.flat_field_mut().unwrap() = None;
    assert!(
        pollster::block_on(cache.prepare(None).acquire())
            .unwrap()
            .is_none()
    );
    assert_eq!(document.project.sources, before.sources);
    assert_eq!(document.project.rendering, before.rendering);

    document.project = before.clone();
    let mut editor = Editor::new(&device, &queue);
    editor.document = document.into();
    editor.document.viewer.preview_mut().working =
        super::super::working_view::WorkingView::new(editor.display.renderer.clone().unwrap());
    editor.document.correction.publisher().publish(resources);
    with_application(editor, |app| {
        app.update(|editor| editor.document.flat.set_bypass(true));
        app.read(|editor| {
            assert!(editor.document.flat.preview_bypassed());
            assert_eq!(editor.document.accepted().project, before);
            assert!(editor.correction().prepared().is_some());
            assert!(
                editor
                    .history_label(super::super::history::Direction::Undo)
                    .is_none()
            );
        });
        app.enter(|editor, cx| editor.document.flat.clear(&editor.context(cx)));
        app.run_until(std::time::Duration::from_secs(15), |editor| {
            !editor.document.flat.applying()
        });
        app.read(|editor| {
            assert!(!editor.dialogs.is_open(), "{}", editor.status);
            assert_eq!(editor.document.accepted().project.sources, before.sources);
            assert_eq!(
                editor.document.accepted().project.rendering,
                before.rendering
            );
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .input
                    .flat_field()
                    .is_none()
            );
            assert!(!editor.document.flat.preview_bypassed());
            assert!(editor.correction().prepared().is_none());
            assert_eq!(
                editor.history_label(super::super::history::Direction::Undo),
                Some("Correction")
            );
        });
    });
}

#[test]
fn map_upload_failure_preserves_the_previous_correction_and_history() {
    let (device, queue) = limited_device();
    let document = document();
    let cache = Arc::new(correction::Cache::new(&device));
    let resources = cache.prepare(
        document
            .project
            .input
            .flat_field()
            .map(|settings| &settings.map),
    );
    let prepared = pollster::block_on(resources.clone().acquire())
        .unwrap()
        .unwrap();
    let mut candidate = document.clone();
    let area = candidate.fixture_area(candidate.project.sources[0].id);
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes(area, [11, 11], vec![DVec3::ONE; 121]).unwrap(),
    );
    assert!(map.nodes().len() as u64 * 12 > device.limits().max_storage_buffer_binding_size);
    *candidate.project.input.flat_field_mut().unwrap() =
        Some(FlatFieldSettings::new("larger.dng", map));
    serde_json::to_value(&candidate.project).unwrap();
    let before = document.project.clone();
    let mut editor = Editor::new(&device, &queue);
    editor.document = document.into();
    editor.document.viewer.preview_mut().working =
        super::super::working_view::WorkingView::new(editor.display.renderer.clone().unwrap());
    editor.document.correction.publisher().publish(resources);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.start_correction(candidate, cx));
        app.run_until(std::time::Duration::from_secs(15), |editor| {
            !editor.document.flat.applying()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, before);
            assert!(Arc::ptr_eq(
                editor.correction().prepared().unwrap(),
                &prepared
            ));
            for direction in [
                super::super::history::Direction::Undo,
                super::super::history::Direction::Redo,
            ] {
                assert!(editor.history_label(direction).is_none());
            }
            assert_eq!(
                editor.dialogs.message().unwrap().title,
                FailureCase::FlatCorrection.title()
            );
        });
    });
}

#[test]
fn preparing_and_reusing_a_map_are_independent_of_photo_camera_descriptors() {
    let editor = crate::editor::tests::authored_fixture(&[]);
    let device = editor
        .display
        .renderer
        .as_ref()
        .unwrap()
        .evaluation()
        .device();
    let mut document = document();
    let cache = editor.correction_cache().unwrap();
    let resources = cache.prepare(Some(&document.project.input.flat_field().unwrap().map));
    let prepared = pollster::block_on(resources.clone().acquire())
        .unwrap()
        .unwrap();
    let mut second = document.project.sources[0].clone();
    second.id = SourceId(0);
    second.path = "second.dng".into();
    let id = document.register(second).unwrap();
    assert!(Arc::ptr_eq(
        &prepared,
        cache
            .prepare(Some(&document.project.input.flat_field().unwrap().map))
            .prepared()
            .unwrap()
    ));
    document.project.source_mut(id).unwrap().path = "other.dng".into();
    serde_json::to_value(&document.project).unwrap();
    let before = document.project.clone();
    let map = &document.project.input.flat_field().unwrap().map;
    let cold = Arc::new(correction::Cache::new(device));
    for owner in [&cold, &cache] {
        let correction = pollster::block_on(owner.prepare(Some(map)).acquire())
            .expect("map preparation does not validate unrelated photographs")
            .unwrap();
        assert_eq!(correction.field(), prepared.field());
        assert_eq!(
            Arc::ptr_eq(&correction, &prepared),
            Arc::ptr_eq(owner, &cache)
        );
    }
    assert_eq!(document.project, before);
}

#[test]
fn correction_acceptance_does_not_preflight_the_photographic_stack() {
    let mut editor = crate::editor::tests::authored_fixture(&["roll-0.dng"]);
    let device = editor
        .document
        .viewer
        .preview()
        .working
        .device()
        .unwrap()
        .clone();
    let mut document = document();
    let source = &document.project.sources[0];
    let development = crate::source::Development::synthetic(
        crate::source::DevelopmentWhiteBalance::Unity,
        [1.; 4],
        document.fixture_area(source.id),
        (glam::DMat3::IDENTITY * 1e15).to_cols_array_2d(),
    );
    document.record_development(source.id, development);

    set_map(&mut document, 1.);
    let cache = Arc::new(correction::Cache::new(&device));
    let resources = cache.prepare(
        document
            .project
            .input
            .flat_field()
            .map(|settings| &settings.map),
    );
    pollster::block_on(resources.clone().wait_until_ready()).unwrap();
    let mut candidate = document.clone();
    set_map(&mut candidate, 1e30);
    serde_json::to_value(&candidate.project).unwrap();
    // Both resources are admissible alone, but their f32 product is not.
    assert!((1e15_f32 * 1e30_f32).is_infinite());
    let expected = candidate.project.clone();
    let before = document.project.clone();
    editor.document = document.into();
    editor.document.viewer.preview_mut().working =
        super::super::working_view::WorkingView::new(editor.display.renderer.clone().unwrap());
    editor.document.correction.publisher().publish(resources);
    with_application(editor, |app| {
        app.enter(|editor, cx| editor.start_correction(candidate, cx));
        app.run_until(std::time::Duration::from_secs(15), |editor| {
            !editor.document.flat.applying()
        });
        app.read(|editor| {
            assert_eq!(editor.document.accepted().project, expected);
            assert_eq!(
                editor.correction().prepared().unwrap().field(),
                &expected.input.flat_field().unwrap().map
            );
            assert!(!editor.dialogs.is_open(), "{}", editor.status);
            assert_eq!(
                editor.history_label(super::super::history::Direction::Undo),
                Some("Correction")
            );
        });
        app.enter(|editor, cx| {
            editor.restore_history(super::super::history::Direction::Undo, cx);
            assert_eq!(editor.document.accepted().project, before);
            assert!(
                editor
                    .history_label(super::super::history::Direction::Undo)
                    .is_none()
            );
            assert_eq!(
                editor.history_label(super::super::history::Direction::Redo),
                Some("Correction")
            );
            editor.restore_history(super::super::history::Direction::Redo, cx);
            assert_eq!(editor.document.accepted().project, expected);
            assert!(
                editor
                    .history_label(super::super::history::Direction::Redo)
                    .is_none()
            );
        });
    });
}
