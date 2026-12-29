use super::*;
use crate::editor::{
    document::Document, source::provider_fixture::ProviderFixture, source_loading,
    working_view::WorkingView,
};
use std::sync::Mutex;

fn cold_editor(limits: wgpu::Limits) -> (Editor, Arc<Mutex<Vec<PathBuf>>>) {
    let instance = crate::gpu::instance();
    let adapter = pollster::block_on(instance.request_adapter(&Default::default())).unwrap();
    let (device, queue) = pollster::block_on(crate::gpu::submission::request_device(
        &adapter,
        &wgpu::DeviceDescriptor {
            required_limits: limits,
            ..Default::default()
        },
    ))
    .unwrap();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let observed = reads.clone();
    let loader = ProviderFixture::observing(
        Arc::new(source_loading::SourceLoader::new()),
        move |key, _| observed.lock().unwrap().push(key.path().to_owned()),
    );
    let mut document = Document::default();
    document
        .import(&["roll-0.dng", "roll-1.dng"].map(|name| {
            PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
                .join("tests/fixtures/raw")
                .join(name)
        }))
        .unwrap();
    document.project.set_dmin(Some([0.8; 3]));
    for source in document.project.sources.iter_mut() {
        source.crop = Some(crate::crop::Crop {
            center: [200., 200.],
            size: [16, 16],
            angle: 0.,
        });
    }
    let mut editor = Editor::new(&device, &queue);
    editor.document = document.into();
    let document = editor.document.accepted();
    let selected = document.project.sources[1].id;
    editor.document.view().set_id(Some(selected));
    editor
        .document
        .roll_selection
        .reconcile(&document.project, Some(selected));
    let renderers = Arc::new(crate::editor::display::DisplayFixture::for_device(&device));
    editor.set_source_backend(Some(loader), None);
    editor.display.renderer = Some(renderers.renderer(&queue));
    editor.document.view().preview_mut().working = WorkingView::new(renderers.renderer(&queue));
    (editor, reads)
}

fn run_export(
    app: &mut crate::application::test_support::TestApplication<'_, Editor>,
    draft: &Draft,
) {
    app.enter(|editor, cx| {
        let request = editor.capture_export(draft).unwrap();
        assert!(
            request
                .photos
                .iter()
                .all(|photo| matches!(photo.input, Input::Acquire(_))),
            "metadata-only fixture must exercise captured source acquisition"
        );
        editor.export_photos(request, cx);
    });
    app.run_until(Duration::from_secs(30), |editor| {
        editor.document.export.operation.is_none()
    });
}

fn export(
    app: &mut crate::application::test_support::TestApplication<'_, Editor>,
    draft: &Draft,
) -> Summary {
    run_export(app, draft);
    let summary = app.read(|editor| editor.document.export.summary.clone().unwrap());
    app.update(|editor| editor.dialogs.answer_for_test("Done"));
    summary
}

#[test]
fn failed_bayer_acquisition_preserves_the_destination_and_allows_cold_retry() {
    let source = crate::sony_fixture::source_with_pixels(|_, _| 1024);
    let mut editor = crate::editor::tests::authored_fixture(&[]);
    editor
        .document
        .fixture()
        .import(&[source.path().to_owned()])
        .unwrap();
    editor.document.fixture().project.set_dmin(Some([0.8; 3]));
    let directory = tempfile::tempdir().unwrap();
    let mut settings = draft(directory.path());
    settings.collision = Collision::Replace;
    let request = editor.capture_export(&settings).unwrap();
    assert!(matches!(request.photos[0].input, Input::Acquire(_)));
    let destination = request.photos[0].path.clone();
    std::fs::write(&destination, b"original").unwrap();

    let mut constrained = editor.output_services().unwrap();
    let stopped = source_loading::SourceLoader::new();
    stopped.close();
    constrained.sources = stopped.provider(None);
    let failed =
        pollster::block_on(constrained.export_batch(request, Cancellation::default(), |_, _| {}));
    assert!(matches!(&failed.outcomes[..],
        [Outcome::Failed { path, error }] if path == &destination && error.contains("worker stopped")
    ));
    assert_eq!(std::fs::read(&destination).unwrap(), b"original");

    let retry = editor.capture_export(&settings).unwrap();
    let result = pollster::block_on(editor.output_services().unwrap().export_batch(
        retry,
        Cancellation::default(),
        |_, _| {},
    ));
    assert_eq!(result.exported(), 1);
    assert_eq!(exr_size(&destination), [64, 64]);
}

#[test]
fn cold_export_renders_finite_out_of_range_roll_and_effect_amounts() {
    use crate::{
        color::Balance,
        processing::{FilmNoiseReduction, InputSettings},
    };

    let (mut editor, _) = cold_editor(Default::default());
    let directory = tempfile::tempdir().unwrap();
    {
        let project = &mut editor.document.fixture().project;
        project.input.film_baseline_mut().unwrap().exposure = -17.;
        project.input.film_baseline_mut().unwrap().wb = Balance {
            warmth: 2.,
            tint: -2.,
        };
        let InputSettings::Film {
            noise_reduction, ..
        } = &mut project.input
        else {
            unreachable!("film fixture");
        };
        *noise_reduction = FilmNoiseReduction {
            luminance: 1.25,
            chroma: -0.5,
            ..Default::default()
        };
        project.rendering.halation.enabled = true;
        project.rendering.halation.strength = 1.25;
    }

    let options = draft(directory.path());
    with_application(editor, |app| {
        let summary = export(app, &options);
        assert!(matches!(
            summary.outcomes.as_slice(),
            [Outcome::Exported(first), Outcome::Exported(second)]
                if first == &directory.path().join("roll-0.exr")
                    && second == &directory.path().join("roll-1.exr")
        ));
        assert!(!summary.stopped);
        for file in ["roll-0.exr", "roll-1.exr"] {
            assert_eq!(exr_size(&directory.path().join(file)), [16, 16]);
        }
    });
}

#[test]
fn unavailable_reproduction_blocks_display_but_not_scene_linear_export() {
    use crate::colour_treatments::reproduction::Reproduction;

    let (mut editor, reads) = cold_editor(Default::default());
    let directory = tempfile::tempdir().unwrap();
    let mut options = draft(directory.path());
    options.kind = Kind::Tiff;
    let selection = Some(Reproduction::ColourPrint {
        negative: None,
        paper: "retired_paper".into(),
    });
    editor.document.fixture().project.rendering.reproduction = selection.clone();

    let error = editor.capture_export(&options).err().unwrap().to_string();
    assert!(error.contains("retired_paper") && error.contains("reset"));
    assert!(reads.lock().unwrap().is_empty());

    options.kind = Kind::Exr;
    let scene = editor.capture_export(&options).unwrap();
    assert_eq!(scene.photos.len(), 2);
    assert!(
        scene
            .photos
            .iter()
            .all(|photo| { photo.test_recipe().unwrap().treatments.reproduction == selection })
    );

    editor.document.fixture().project.rendering.reproduction = None;
    options.kind = Kind::Tiff;
    assert_eq!(editor.capture_export(&options).unwrap().photos.len(), 2);
}

#[test]
fn cold_export_binds_captured_framing_and_flat_field_after_acquisition() {
    use crate::{
        color::ap1_to_ap0,
        flat_field::{FlatField, FlatFieldSettings},
        geometry::{Composition, SourcePoint},
        processing::Pipeline,
    };
    use exr::prelude::{FlatSamples, read_first_flat_layer_from_file};
    use glam::DVec3;

    let (mut editor, reads) = cold_editor(Default::default());
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("roll.antitone");
    let id = editor.document.view().id().unwrap();
    let crop = [200, 200, 24, 16];
    let mut document = editor.document.fixture();
    let project = &mut document.project;
    let input = project.input.interpretation();
    let roll = project.input.film_baseline();
    let roll_orientation = project.input.scan_orientation();
    let source = project.source_mut(id).unwrap();
    source.crop = Some(crate::crop::Crop::from_region(crop.into()));
    let orientation = source.orientation.get_or_insert_default();
    orientation.turn_clockwise();
    let photo_orientation = *orientation;

    // A horizontal gain ramp has a closed-form value at each source cell.
    let left = DVec3::splat(0.75);
    let right = DVec3::splat(1.25);
    let map =
        Arc::new(FlatField::from_nodes(crop, [2, 2], vec![left, right, left, right]).unwrap());
    *project.input.flat_field_mut().unwrap() = Some(FlatFieldSettings::new("reference.dng", map));
    document.save(&path, crate::project::Save::New).unwrap();
    drop(document);
    editor.document = editor.replacement(Document::open(&path).unwrap());
    editor.document.view().set_id(Some(id));
    let source_path = {
        let document = editor.document.accepted();
        editor
            .document
            .roll_selection
            .reconcile(&document.project, Some(id));
        document.source_path(id).unwrap()
    };

    let mut options = draft(directory.path());
    options.scope = Scope::Selected;
    options.precision = ExrPrecision::Full;
    let request = editor.capture_export(&options).unwrap();
    assert!(matches!(request.photos[0].input, Input::Acquire(_)));
    assert!(editor.document.accepted().known_info(id).is_err());
    assert!(reads.lock().unwrap().is_empty());

    {
        let project = &mut editor.document.fixture().project;
        project.source_mut(id).unwrap().crop = None;
        *project.input.flat_field_mut().unwrap() = None;
    }
    let services = editor.output_services().unwrap();
    let renderer = editor.display.renderer.clone().unwrap();
    drop(editor);
    let summary =
        pollster::block_on(services.export_batch(request, Cancellation::default(), |_, _| {}));
    let output = match summary.outcomes.as_slice() {
        [Outcome::Exported(path)] => path,
        [Outcome::Failed { error, .. }] => panic!("cold export failed: {error}"),
        _ => panic!("{}", summary.text()),
    };
    assert_eq!(reads.lock().unwrap().len(), 1);

    let image = read_first_flat_layer_from_file(output).unwrap();
    let (width, height) = (image.layer_data.size.0, image.layer_data.size.1);
    assert_eq!([width, height], [16, 24]);
    let scan = crate::scan::CapturedSource::open(&source_path).unwrap();
    let light =
        crate::scan::CameraReference::new(&scan, renderer.evaluation(), renderer.queue()).unwrap();
    let pipeline = Pipeline::new(input, roll, scan.info().transforms.unity).unwrap();
    let composition = Composition::with_crop(
        scan.area(),
        roll_orientation,
        photo_orientation,
        Some(crate::crop::Crop::from_region(crop.into())),
    )
    .unwrap();
    let to_ap0 = |camera| ap1_to_ap0() * pipeline.apply(camera).unwrap().rgb;
    let witnesses = [[201, 202], [222, 213]].map(|[x, y]| {
        let centre = [f64::from(x) + 0.5, f64::from(y) + 0.5];
        let t = (centre[0] - f64::from(crop[0])) / f64::from(crop[2]);
        let camera = light.sample([x, y]).unwrap();
        let corrected = to_ap0(camera * left.lerp(right, t));
        let uncorrected = to_ap0(camera);
        assert!(
            (0..3).any(|c| (corrected[c] - uncorrected[c]).abs()
                > 10. * crate::working_precision::allowance(corrected[c])),
            "the witness at ({x}, {y}) must distinguish a dropped field"
        );
        let [column, row] = composition.source_to_frame(SourcePoint(centre)).0;
        (row as usize * width + column as usize, corrected)
    });
    for channel in &image.layer_data.channel_data.list {
        let c = match channel.name.to_string().as_str() {
            "R" => 0,
            "G" => 1,
            "B" => 2,
            name => panic!("unexpected EXR channel {name}"),
        };
        let FlatSamples::F32(samples) = &channel.sample_data else {
            panic!("expected full-float EXR");
        };
        for (index, expected) in witnesses {
            let actual = f64::from(samples[index]);
            assert!(
                (actual - expected[c]).abs() <= crate::working_precision::allowance(expected[c]),
                "EXR pixel {index}, channel {c}: {actual} vs corrected {}",
                expected[c]
            );
        }
    }
}

#[test]
fn selected_cold_export_ignores_unselected_render_failure_and_all_scope_reports_it_locally() {
    for missing in [false, true] {
        let (mut editor, reads) = cold_editor(Default::default());
        let directory = tempfile::tempdir().unwrap();
        let good = {
            let mut document = editor.document.fixture();
            let bad = document.project.sources[0].id;
            let unavailable = document.project.source_mut(bad).unwrap();
            if missing {
                unavailable.path = directory.path().join("unavailable.dng");
            } else {
                // A saved crop can outlive the source geometry it was authored against.
                unavailable.crop = Some(crate::crop::Crop::from_region(
                    [100_000, 100_000, 16, 16].into(),
                ));
            }
            document.project.sources[1].id
        };
        let expected_read = editor.document.accepted().source_path(good).unwrap();
        let before = editor.document.accepted().project.clone();
        let selected = editor.document.view().id();
        let mut selected_draft = draft(directory.path());
        selected_draft.scope = Scope::Selected;
        let all_folder = directory.path().join("all");
        std::fs::create_dir(&all_folder).unwrap();
        let bad_path = all_folder.join(if missing {
            "unavailable.exr"
        } else {
            "roll-0.exr"
        });
        std::fs::write(&bad_path, b"existing failed-photo output").unwrap();
        with_application(editor, |app| {
            let summary = export(app, &selected_draft);
            assert_eq!(
                (summary.exported(), summary.failed(), summary.total),
                (1, 0, 1)
            );
            assert!(!summary.stopped);
            assert_eq!(*reads.lock().unwrap(), vec![expected_read]);
            assert_eq!(exr_size(&directory.path().join("roll-1.exr")), [16, 16]);
            let mut all_draft = draft(&all_folder);
            all_draft.collision = Collision::Replace;
            let all = export(app, &all_draft);
            assert_eq!((all.exported(), all.failed(), all.unattempted()), (1, 1, 0));
            assert!(
                !all.stopped,
                "a photo error must not become a shared-infrastructure failure"
            );
            assert!(matches!(&all.outcomes[0], Outcome::Failed { path, .. } if path == &bad_path));
            assert_eq!(
                std::fs::read(&bad_path).unwrap(),
                b"existing failed-photo output"
            );
            assert_eq!(exr_size(&all_folder.join("roll-1.exr")), [16, 16]);
            app.read(|editor| {
                assert_eq!(editor.document.accepted().project, before);
                assert_eq!(editor.document.view().id(), selected);
                assert!(editor.document.view().loaded().is_none());
            });
        });
    }
}

#[test]
fn cold_digital_export_reports_a_bad_recorded_baseline_and_continues() {
    let (mut editor, _) = cold_editor(Default::default());
    let directory = tempfile::tempdir().unwrap();
    {
        let project = &mut editor.document.fixture().project;
        project.input = crate::processing::InputSettings::Digital {};
        project.sources[0].starting_ev = Some(1000.);
        project.sources[1].starting_ev = Some(0.);
    }

    let bad = directory.path().join("roll-0.exr");
    std::fs::write(&bad, b"existing output").unwrap();
    let mut options = draft(directory.path());
    options.collision = Collision::Replace;
    with_application(editor, |app| {
        let summary = export(app, &options);
        assert!(matches!(
            summary.outcomes.as_slice(),
            [Outcome::Failed { path, error }, Outcome::Exported(good)]
                if path == &bad && error.contains("Digital starting exposure")
                    && good == &directory.path().join("roll-1.exr")
        ));
        assert!(!summary.stopped);
        assert_eq!(std::fs::read(&bad).unwrap(), b"existing output");
        assert_eq!(exr_size(&directory.path().join("roll-1.exr")), [16, 16]);
    });
}

fn look(size: u32) -> Arc<crate::colour_treatments::LutAsset> {
    Arc::new(crate::colour_treatments::LutAsset::new(
        "Capacity witness".into(),
        Arc::new(
            crate::colour_treatments::Lut3D::new(
                size,
                [0.; 3],
                [1.; 3],
                vec![[0.5; 3]; (size as usize).pow(3)],
            )
            .unwrap(),
        ),
    ))
}

#[test]
fn exr_bypasses_actual_lut_capacity_while_tiff_preserves_failed_destination_and_can_retry() {
    let (editor, _) = cold_editor(wgpu::Limits {
        max_storage_buffer_binding_size: 8 * 1024 * 1024,
        ..Default::default()
    });
    let directory = tempfile::tempdir().unwrap();
    let large = look(81);
    let preview = editor.display.renderer.as_ref().unwrap();
    assert!(
        crate::photographic::stages::look::Lut::new(preview.evaluation().device(), large.lut())
            .is_err(),
        "the LUT must actually exceed this device's resource capacity"
    );
    with_application(editor, |app| {
        for precision in [ExrPrecision::Half, ExrPrecision::Full] {
            let mut outputs = Vec::new();
            for with_look in [false, true] {
                let folder = directory.path().join(format!("{precision:?}-{with_look}"));
                std::fs::create_dir(&folder).unwrap();
                app.update(|editor| {
                    editor.document.fixture().project.rendering.lut =
                        with_look.then(|| large.clone())
                });
                let mut settings = draft(&folder);
                settings.scope = Scope::Selected;
                settings.precision = precision;
                let summary = export(app, &settings);
                assert_eq!((summary.exported(), summary.failed()), (1, 0));
                outputs.push(
                    exr::prelude::read_first_flat_layer_from_file(folder.join("roll-1.exr"))
                        .unwrap(),
                );
            }
            let [without, with]: [_; 2] = outputs.try_into().ok().unwrap();
            assert_eq!(with.layer_data.size, without.layer_data.size);
            assert_eq!(with.attributes, without.attributes);
            assert!(with.layer_data.attributes == without.layer_data.attributes);
            assert!(
                with.layer_data.channel_data == without.layer_data.channel_data,
                "EXR bypass must preserve decoded samples exactly, {precision:?}"
            );
        }
        app.update(|editor| editor.document.fixture().project.rendering.lut = Some(large));
        let folder = directory.path().join("tiff");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("roll-1.tif");
        std::fs::write(&path, b"preserve failed TIFF destination").unwrap();
        let mut settings = draft(&folder);
        settings.scope = Scope::Selected;
        settings.kind = Kind::Tiff;
        settings.collision = Collision::Replace;
        run_export(app, &settings);
        app.update(|editor| {
            let failure = editor.dialogs.message().unwrap();
            assert_eq!(failure.title, FailureCase::Export.title());
            assert!(failure.details.contains("limits"), "{}", failure.details);
            assert!(
                editor.document.export.summary.is_none(),
                "a single-photo failure uses its acknowledged notice"
            );
            editor.dialogs.answer_for_test("OK");
        });
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"preserve failed TIFF destination"
        );
        assert_eq!(
            std::fs::read_dir(&folder).unwrap().count(),
            1,
            "no leftover temporary output"
        );
        app.update(|editor| editor.document.fixture().project.rendering.lut = Some(look(3)));
        let retried = export(app, &settings);
        assert_eq!((retried.exported(), retried.failed()), (1, 0));
        let mut decoder = tiff::decoder::Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!(decoder.dimensions().unwrap(), (16, 16));
        assert!(matches!(
            decoder.read_image().unwrap(),
            tiff::decoder::DecodingResult::U16(_)
        ));
    });
}
