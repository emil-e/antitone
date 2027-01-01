use super::*;
use crate::{exposure_reference::ReferenceExposure, processing::InputSettings};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crate::exposure_fixture as preview_fixture;

#[test]
fn an_edit_in_progress_observes_discovery_without_republishing_or_copying_facts() {
    let raw = preview_fixture::neutral_dng(1.3);
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    let id = document
        .register(crate::project::Photo::from_capture(raw.path().to_owned()))
        .unwrap();
    let mut scope: DocumentScope = document.into();
    let candidate = scope.capture();
    assert!(candidate.image_recipe(id).is_err());
    let loader = capture_loading::CaptureLoader::new();
    pollster::block_on(acquire(&scope.accepted(), id, loader.provider(None)).unwrap()).unwrap();
    loader.close();
    let recipe = candidate.image_recipe(id).unwrap();
    assert!((recipe.neutral.starting_exposure().unwrap().ev() - 1.3).abs() < 0.03);
    scope.install(candidate);
    let accepted = scope.accepted();
    assert_eq!(accepted.image_recipe(id).unwrap(), recipe);
    let photo = accepted.project.photo(id).unwrap();
    assert_eq!(photo.orientation, None);
    assert_eq!(photo.source.starting_ev(), None);
}

#[test]
fn digital_acquisition_resolves_before_ready_reuses_cached_source_and_leaves_other_photos_lazy() {
    let first = preview_fixture::neutral_dng(1.3);
    let second = preview_fixture::neutral_dng(0.6);
    let mut document = Document::default();
    document.project.input = InputSettings::Digital {};
    document
        .import(&[first.path().to_owned(), second.path().to_owned()])
        .unwrap();
    let mut document: DocumentScope = document.into();
    document.cache.set_budget(64 << 20);
    let before = document.accepted().project.clone();
    let first_id = before.photos[0].id;
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let scheduler = capture_loading::CaptureLoader::new();
    let provider = ProviderFixture::observing(scheduler.provider(None), move |_, _| {
        observed.fetch_add(1, Ordering::SeqCst);
    });
    let load = |document: &DocumentScope| {
        pollster::block_on(
            acquire(
                &document.accepted(),
                first_id,
                document.cache.provider(provider.clone()),
            )
            .unwrap(),
        )
        .unwrap()
    };
    let source = load(&document);
    assert!(document.cache.get_preview(source.key().file()).is_some());
    let reference = document
        .accepted()
        .exposure_slot(first_id)
        .get()
        .expect("acquisition must resolve before publication")
        .clone();
    assert!(
        matches!(reference, ReferenceExposure::Matched(_)),
        "{reference:?}"
    );
    assert!((reference.ev() - 1.3).abs() < 0.03, "{reference:?}");
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(document.accepted().project, before);
    let key = document
        .accepted()
        .capture_key(before.photos[1].id)
        .unwrap();
    assert!(document.cache.get(&key).is_none());
    let again = load(&document);
    assert!(Arc::ptr_eq(source.inputs().first(), again.inputs().first()));
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    document
        .fixture()
        .project
        .photo_mut(first_id)
        .unwrap()
        .adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
            exposure: -0.3,
            ..Default::default()
        })
        .unwrap(),
    );
    let edited = load(&document);
    assert!(Arc::ptr_eq(
        source.inputs().first(),
        edited.inputs().first()
    ));
    assert_eq!(
        document.accepted().exposure_slot(first_id).get(),
        Some(&reference)
    );
    assert_eq!(
        document
            .accepted()
            .project
            .photo(first_id)
            .unwrap()
            .grade_snapshot()
            .layers()[0]
            .grade
            .exposure,
        -0.3
    );
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("grade.antitone");
    let saved = document
        .capture()
        .save(&path, crate::project::Save::New)
        .unwrap();
    assert!(!saved.dirty());
    assert!(
        saved
            .project
            .captures()
            .all(|capture| capture.starting_ev.is_none())
    );
    let file_project = crate::project::Project::load(&path).unwrap();
    assert_eq!(
        file_project.photo(first_id).unwrap().source.starting_ev(),
        Some(reference.ev())
    );
    assert_eq!(
        file_project.photos[1].source.starting_ev(),
        None,
        "saving must not meter the unvisited photo"
    );
    let reopened: DocumentScope = Document::open(&path).unwrap().into();
    assert!(!reopened.dirty());
    assert!(
        reopened
            .accepted()
            .project
            .captures()
            .all(|capture| capture.starting_ev.is_none())
    );
    reopened.cache.set_budget(64 << 20);
    let reacquired = load(&reopened);
    assert_eq!(
        reopened.accepted().exposure_slot(first_id).get(),
        Some(&ReferenceExposure::Recorded(reference.ev()))
    );
    assert!(
        reopened
            .cache
            .get_preview(reacquired.key().file())
            .is_none(),
        "saved exposure should not require the embedded metering preview"
    );
}

#[test]
fn offscreen_known_reference_is_captured_without_rejecting_extreme_grades_or_reading_pixels() {
    let first = preview_fixture::neutral_dng(0.3);
    let second = preview_fixture::neutral_dng(2.25);
    let mut editor = Editor::state();
    editor.document.fixture().project.input = InputSettings::Digital {};
    editor
        .document
        .fixture()
        .import(&[first.path().to_owned(), second.path().to_owned()])
        .unwrap();
    editor
        .document
        .viewer
        .reset(Some(editor.document.accepted().project.photos[0].id));
    let id = editor.document.accepted().project.photos[1].id;
    let loader = capture_loading::CaptureLoader::new();
    let native = crate::editor::prepare_photo(
        &editor.document.accepted(),
        id,
        &loader,
        Some(editor.document.cache.clone()),
    )
    .info()
    .transforms
    .as_shot
    .unwrap();
    loader.close();
    // Completed derived metadata must suffice even with no offscreen pixels or readable file.
    editor.document.cache.set_budget(0);
    std::fs::rename(second.path(), second.path().with_extension("unavailable")).unwrap();
    let (device, queue) = pollster::block_on(async {
        let adapter = crate::gpu::instance()
            .request_adapter(&Default::default())
            .await
            .unwrap();
        crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap()
    });
    editor.initialize_viewer(
        crate::editor::display::DisplayFixture::for_device(&device).renderer(&queue),
    );
    let mut locals = crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
        exposure: 16.,
        ..Default::default()
    })
    .unwrap();
    for exposure in [16., 16., 16., 16., 16., 4.] {
        locals
            .add(
                "Range control".into(),
                crate::adjustment_layers::AdjustmentLayer {
                    mask: crate::adjustment_layers::AdjustmentLayerCoverage::Linear {
                        start: crate::geometry::SourcePoint([0., 0.]),
                        end: crate::geometry::SourcePoint([64., 64.]),
                    },
                    grade: crate::grade::GradeSettings {
                        exposure,
                        ..Default::default()
                    },
                    enabled: true,
                    invert: false,
                    strength: 1.,
                },
            )
            .unwrap();
    }
    editor
        .document
        .fixture()
        .project
        .photo_mut(id)
        .unwrap()
        .adjustment_layers = Some(locals);
    crate::editor::tests::photograph(&editor.document.capture(), id, &device.limits())
        .expect("accepted controls must fit with the known baseline");
    let mut offscreen = editor
        .document
        .accepted()
        .project
        .photo(id)
        .unwrap()
        .clone();
    offscreen
        .adjustment_layers
        .as_mut()
        .unwrap()
        .add(
            "Range candidate".into(),
            crate::adjustment_layers::AdjustmentLayer::global(crate::grade::GradeSettings {
                exposure: 16.,
                ..Default::default()
            }),
        )
        .unwrap();
    crate::editor::processing::source_stages(
        Some(&device),
        InputSettings::Digital {},
        editor.document.accepted().project.input.film_baseline(),
        &offscreen,
        editor.document.accepted().fixture_area(offscreen.id),
    )
    .unwrap();
    let before = editor.document.accepted().project.clone();
    let mut candidate = editor.document.capture();
    candidate.project.photo_mut(id).unwrap().adjustment_layers = offscreen.adjustment_layers;
    let normalized = candidate
        .image_recipe(id)
        .unwrap()
        .neutral
        .processing_transform()
        .unwrap()
        .1
        .matrix();
    assert!(((normalized.x_axis.length() / native.x_axis.length()).log2() - 2.25).abs() < 0.03);

    crate::editor::tests::photograph(&candidate, id, &device.limits()).unwrap();
    assert_eq!(editor.document.accepted().project, before);
    assert!(editor.document.view().loaded().is_none());
}

#[test]
fn save_and_open_preserve_restored_normalization_without_admitting_rendering() {
    use crate::{
        adjustment_layers::AdjustmentLayer,
        exposure_reference::StartingExposure,
        grade::GradeSettings,
        project::{AdjustmentLayers, Project, Save},
    };
    let raw = preview_fixture::neutral_dng(1.3);
    let directory = tempfile::tempdir().unwrap();
    for (name, reference_ev, last_layer) in [("attenuated", -3., 8.), ("amplified", 0., 4.)] {
        let mut document = Document::default();
        document.project.input = InputSettings::Digital {};
        document.import(&[raw.path().to_owned()]).unwrap();
        let mut document: DocumentScope = document.into();
        let id = document.accepted().project.photos[0].id;

        document
            .accepted()
            .exposure_slot(id)
            .set(ReferenceExposure::Matched(StartingExposure {
                ev: reference_ev,
                samples: 1024,
                spread: 0.,
            }))
            .unwrap();
        let mut layers = AdjustmentLayers::default();
        for exposure in [16., 16., 16., 16., 16., 16., 16., last_layer] {
            layers
                .add(
                    "Range control".into(),
                    AdjustmentLayer::global(GradeSettings {
                        exposure,
                        ..Default::default()
                    }),
                )
                .unwrap();
        }
        document
            .fixture()
            .project
            .photo_mut(id)
            .unwrap()
            .adjustment_layers = Some(layers);

        assert!((1e38_f64 as f32).is_finite());
        assert!(!((1e38_f64 * 3_f64.exp2()) as f32).is_finite());
        let accepted = document.accepted();
        let record = accepted.project.photo(id).unwrap();
        let zero_start = crate::editor::processing::source_stages(
            None,
            InputSettings::Digital {},
            accepted.project.input.film_baseline(),
            record,
            accepted.fixture_area(record.id),
        );
        zero_start.unwrap();
        let path = directory.path().join(format!("{name}.antitone"));
        document.capture().save(&path, Save::New).unwrap();
        if reference_ev < 0. {
            let mut opened = Document::open(&path).unwrap();
            let info = crate::capture::CaptureInfo::synthetic(
                accepted.fixture_area(id),
                (glam::DMat3::IDENTITY * 1e38).to_cols_array_2d(),
            );
            opened.record_info(id, info);
            crate::editor::tests::photograph(&opened, id, &Default::default())
                .expect("attenuation must remain available to rendering admission");
            assert_eq!(
                opened.project.input.film_baseline(),
                accepted.project.input.film_baseline()
            );
            assert_eq!(opened.project.photos, accepted.project.photos);
            assert!(!opened.dirty());
        } else {
            let mut saved = Project::load(&path).unwrap();
            saved
                .photo_mut(id)
                .unwrap()
                .source
                .set_starting_ev(Some(3.));
            saved.save(&path, Save::Replace).unwrap();
            let mut opened =
                Document::open(&path).expect("rendering range must not restrict metadata Open");
            let info = crate::capture::CaptureInfo::synthetic(
                accepted.fixture_area(id),
                (glam::DMat3::IDENTITY * 1e38).to_cols_array_2d(),
            );
            opened.record_info(id, info);
            assert!(
                crate::editor::tests::photograph(&opened, id, &Default::default()).is_err(),
                "restored amplification must still reject unsafe rendering"
            );
            let second = directory.path().join("amplified-roundtrip.antitone");
            opened.save(&second, Save::New).unwrap();
            assert_eq!(Project::load(&second).unwrap(), saved);
        }
    }
}
