use super::*;

fn center_pixel(path: &Path) -> glam::DVec3 {
    let image = exr::prelude::read_first_flat_layer_from_file(path).unwrap();
    let size = image.layer_data.size;
    let index = size.0 * (size.1 / 2) + size.0 / 2;
    glam::DVec3::from_array(["R", "G", "B"].map(|name| {
        let channel = image
            .layer_data
            .channel_data
            .list
            .iter()
            .find(|channel| channel.name.to_string() == name)
            .unwrap();
        let exr::prelude::FlatSamples::F32(values) = &channel.sample_data else {
            panic!("full-float EXR expected");
        };
        values[index] as f64
    }))
}

#[cfg(target_os = "macos")]
#[test]
fn digital_batch_reuses_ready_exposure_and_resolves_an_unvisited_photo_with_frozen_edits() {
    use crate::editor::tests::{authored_fixture, complete_document_operation};
    use crate::processing::InputSettings;

    let files = [
        crate::exposure_fixture::neutral_dng(0.7),
        crate::exposure_fixture::neutral_dng(1.3),
    ];
    let mut editor = authored_fixture(&[]);
    editor.document.fixture().project.input = InputSettings::Digital {};
    editor = complete_document_operation(editor, Duration::from_secs(30), |editor, cx| {
        editor.add_raws(
            files.iter().map(|file| file.path().to_owned()).collect(),
            cx,
        );
    });
    let (ids, [first, second]) = {
        let document = editor.document.accepted();
        let ids = document.project.photo_ids().collect::<Vec<_>>();
        let facts =
            [ids[0], ids[1]].map(|id| document.photo_facts(document.project.photo(id).unwrap()));
        (ids, facts)
    };
    let first_ev = first
        .reference
        .get()
        .expect("selected source has resolved exposure")
        .ev();
    assert!((first_ev - 0.7).abs() < 0.06);
    assert!(
        second.reference.get().is_none(),
        "second photo must require cold acquisition"
    );

    let directory = tempfile::tempdir().unwrap();
    let mut settings = draft(directory.path());
    settings.precision = ExrPrecision::Full;
    let request = editor.capture_export(&settings).unwrap();
    assert!(request.photos[0].input.lease().is_some());
    assert!(request.photos[1].input.lease().is_none());
    let paths: Vec<_> = request
        .photos
        .iter()
        .map(|photo| photo.path.clone())
        .collect();
    for id in &ids {
        editor
            .document
            .fixture()
            .project
            .photo_mut(*id)
            .unwrap()
            .adjustment_layers = Some(
            crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
                exposure: 3.,
                ..Default::default()
            })
            .unwrap(),
        );
    }
    let services = editor.output_services().unwrap();
    drop(editor);
    let summary =
        pollster::block_on(services.export_batch(request, Cancellation::default(), |_, _| {}));
    assert_eq!((summary.exported(), summary.failed()), (2, 0));
    assert_eq!(first.reference.get().unwrap().ev(), first_ev);
    assert!((second.reference.get().unwrap().ev() - 1.3).abs() < 0.06);
    for (path, ev) in paths.iter().zip([0.7_f64, 1.3]) {
        let expected = 6000. / 65535. * ev.exp2();
        assert!((center_pixel(path) / expected - 1.).abs().max_element() < 0.05);
    }
}

#[cfg(target_os = "macos")]
#[test]
fn digital_export_meters_an_existing_film_capture_without_reloading_it() {
    use crate::editor::{source::provider_fixture::ProviderFixture, tests::authored_fixture};

    let file = crate::exposure_fixture::neutral_dng(1.3);
    let editor = authored_fixture(&[]);
    let mut editor = complete_document_operation(editor, Duration::from_secs(30), |editor, cx| {
        editor.add_raws(vec![file.path().to_owned()], cx);
    });
    let visit = editor.document.view().loaded().unwrap();
    let id = editor.document.view().id().unwrap();
    assert!(editor.document.accepted().exposure_slot(id).get().is_none());

    // Capture Digital intent before another visit or thumbnail has performed metering.
    editor.document.fixture().project.input = crate::processing::InputSettings::Digital {};
    let directory = tempfile::tempdir().unwrap();
    let mut settings = draft(directory.path());
    settings.precision = ExrPrecision::Full;
    let request = editor.capture_export(&settings).unwrap();
    let Some(ready) = request.photos[0].input.lease() else {
        panic!("the loaded capture should survive a change of interpretation");
    };
    assert!(Arc::ptr_eq(ready.inputs().first(), visit.inputs().first()));
    let mut services = editor.output_services().unwrap();
    services.captures = ProviderFixture::observing(services.captures, |_, _| {
        panic!("metering should use the existing sensor data");
    });
    drop(editor);
    drop(visit);
    let summary =
        pollster::block_on(services.export_batch(request, Cancellation::default(), |_, _| {}));
    let [Outcome::Exported(path)] = summary.outcomes.as_slice() else {
        panic!("{}", summary.text());
    };
    let expected = 6000. / 65535. * 1.3_f64.exp2();
    assert!((center_pixel(path) / expected - 1.).abs().max_element() < 0.05);
}

#[test]
fn cold_batch_pixels_match_each_sources_accepted_grade_not_active_or_later_settings() {
    check_cold_batch(crate::processing::CaptureSetup::default());
}

#[test]
fn cold_batch_keeps_the_captured_scanner_response_after_a_switch_to_camera() {
    check_cold_batch(crate::processing::CaptureSetup::ScannerWhite {});
}

fn check_cold_batch(setup: crate::processing::CaptureSetup) {
    let mut editor = fixture();
    editor
        .document
        .fixture()
        .project
        .input
        .scan_mut()
        .unwrap()
        .capture_setup = setup;
    let directory = tempfile::tempdir().unwrap();
    let project = editor.document.accepted().project.clone();
    let renderer = editor.display.renderer.as_ref().unwrap();
    let negative = project.input.negative_input().unwrap();
    let mut scans = Vec::new();
    let mut grades = Vec::new();
    for id in project.photo_ids() {
        // Grade an independently loaded camera-light sample, without using
        // the visit, captured export request or rendered output.
        let scan =
            crate::scan::LoadedCapture::open(&editor.document.accepted().capture_path(id).unwrap())
                .unwrap();
        grades.push(project.photo(id).unwrap().grade_snapshot());
        let camera =
            crate::scan::CameraReference::new(&scan, renderer.evaluation(), renderer.queue())
                .unwrap();
        scans.push((
            crate::source_recipe::SourceRecipe::from_pixels(&scan, None).scan_basis(),
            camera.sample([200, 200]).unwrap(),
        ));
    }
    let scalar = |source: usize, grade: usize| {
        let (basis, sample) = scans[source];
        let pipeline = crate::adjustment_layers::AdjustmentLayerPipeline::new(
            negative,
            project.input.film_baseline(),
            grades[grade].clone(),
            basis,
        )
        .unwrap();
        crate::color::ap1_to_ap0() * pipeline.apply(sample, [200, 200]).unwrap().rgb
    };
    let expected = [scalar(0, 0), scalar(1, 1)];
    for wrong in [scalar(0, 1), scalar(1, 0)] {
        assert!(
            (expected[1] - wrong).abs().max_element() > 0.01,
            "fixture must distinguish both wrong-source and wrong-grade leakage"
        );
    }
    let mut settings = draft(directory.path());
    settings.precision = ExrPrecision::Full;
    let request = editor.capture_export(&settings).unwrap();
    {
        let mut document = editor.document.fixture();
        let input = &mut document.project.input;
        input.scan_mut().unwrap().capture_setup = Default::default();
        input.film_baseline_mut().unwrap().exposure += 1.;
    }
    editor.set_test_photo_settings(|photo| photo.exposure += 2.);

    {
        let mut document = editor.document.fixture();
        let layers = document
            .project
            .photo_mut(project.photos[1].id)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap();
        layers
            .edit(layers.records()[0].id, |layer| layer.grade.exposure = -2.)
            .unwrap();
    }
    let services = editor.output_services().unwrap();
    drop(editor);
    let summary =
        pollster::block_on(services.export_batch(request, Cancellation::default(), |_, _| {}));
    assert_eq!((summary.exported(), summary.failed()), (2, 0));
    for (index, name) in ["roll-0.exr", "roll-1.exr"].into_iter().enumerate() {
        let actual = center_pixel(&directory.path().join(name));
        for channel in 0..3 {
            let reference = expected[index][channel];
            assert!(
                (actual[channel] - reference).abs()
                    <= crate::working_precision::allowance(reference),
                "{name} channel={channel} actual={} scalar={reference}",
                actual[channel]
            );
        }
    }
}
