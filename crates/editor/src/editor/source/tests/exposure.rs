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
        .register(crate::project::Source::new(raw.path().to_owned()))
        .unwrap();
    let mut scope: DocumentScope = document.into();
    let candidate = scope.capture();
    assert!(candidate.image_recipe(id).is_err());
    let loader = source_loading::SourceLoader::new();
    let acquired = pollster::block_on(
        scope
            .source_input(id)
            .unwrap()
            .source(&loader, source_loading::Priority::Foreground),
    )
    .unwrap();
    drop(acquired);
    loader.close();
    let recipe = candidate.image_recipe(id).unwrap();
    assert!((recipe.neutral.reference.as_ref().unwrap().ev() - 1.3).abs() < 0.03);
    scope.install(candidate);
    assert_eq!(scope.image_recipe(id).unwrap(), recipe);
    assert_eq!(scope.project.source(id).unwrap().orientation, None);
    assert_eq!(scope.project.source(id).unwrap().starting_ev, None);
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
    let before = document.project.clone();
    let first_id = document.project.sources[0].id;
    let requests = Arc::new(AtomicUsize::new(0));
    let observed = requests.clone();
    let scheduler = source_loading::SourceLoader::new();
    let provider = ProviderFixture::observing(scheduler.provider(None), move |_, _| {
        observed.fetch_add(1, Ordering::SeqCst);
    });
    let request = |document: &DocumentScope| Request {
        source: document.source_input(first_id).unwrap(),
        sources: Some(document.cache.provider(provider.clone())),
        correction: Default::default(),
    };
    let developed = request(&document).load(&scheduler, &|| false).unwrap();
    let source = developed.context.source;
    let reference = developed
        .context
        .reference
        .as_ref()
        .expect("acquisition must resolve before publication")
        .clone();
    assert!(
        matches!(reference, ReferenceExposure::Matched(_)),
        "{reference:?}"
    );
    assert!((reference.ev() - 1.3).abs() < 0.03, "{reference:?}");
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert_eq!(document.project, before);
    let second_record = document
        .project
        .source(document.project.sources[1].id)
        .unwrap();
    let key = document.source_key(second_record.id).unwrap();
    assert!(document.cache.get(&key).is_none());
    let again = request(&document).load(&scheduler, &|| false).unwrap();
    assert!(Arc::ptr_eq(&source, &again.context.source));
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    document
        .project
        .source_mut(first_id)
        .unwrap()
        .adjustment_layers = Some(
        crate::project::AdjustmentLayers::with_global(crate::grade::GradeSettings {
            exposure: -0.3,
            ..Default::default()
        })
        .unwrap(),
    );
    let edited = request(&document).load(&scheduler, &|| false).unwrap();
    assert_eq!(edited.context.reference.as_ref(), Some(&reference));
    assert_eq!(
        document
            .project
            .source(first_id)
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
            .sources
            .iter()
            .all(|source| source.starting_ev.is_none())
    );
    let file_project = crate::project::Project::load(&path).unwrap();
    assert_eq!(
        file_project.source(first_id).unwrap().starting_ev,
        Some(reference.ev())
    );
    assert_eq!(
        file_project.sources[1].starting_ev, None,
        "saving must not meter the unvisited photo"
    );
    let reopened: DocumentScope = Document::open(&path).unwrap().into();
    assert!(!reopened.dirty());
    assert!(
        reopened
            .project
            .sources
            .iter()
            .all(|source| source.starting_ev.is_none())
    );
    let reacquired = request(&reopened).load(&scheduler, &|| false).unwrap();
    assert_eq!(
        reacquired.context.reference,
        Some(ReferenceExposure::Recorded(reference.ev()))
    );
    assert!(
        reacquired.camera_proxy.is_none(),
        "saved exposure should not re-sample the RAW"
    );
}

#[test]
fn offscreen_known_reference_is_captured_without_rejecting_extreme_grades_or_reading_pixels() {
    let first = preview_fixture::neutral_dng(0.3);
    let second = preview_fixture::neutral_dng(2.25);
    let mut editor = Editor::state();
    editor.document.project.input = InputSettings::Digital {};
    editor
        .document
        .import(&[first.path().to_owned(), second.path().to_owned()])
        .unwrap();
    editor.document.visit.current_source = Some(editor.document.state.project.sources[0].id);
    let id = editor.document.state.project.sources[1].id;
    let loader = source_loading::SourceLoader::new();
    let native = Request {
        source: editor.document.source_input(id).unwrap(),
        sources: Some(loader.provider(Some(editor.document.cache.clone()))),
        correction: Default::default(),
    }
    .load(&loader, &|| false)
    .unwrap()
    .context
    .source
    .camera_to_ap1();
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
    editor.initialize_viewer(&device, &queue);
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
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers = Some(locals);
    crate::editor::tests::photograph(&editor.document.capture(), id, &device.limits())
        .expect("accepted controls must fit with the known baseline");
    let mut offscreen = editor.document.state.project.source(id).unwrap().clone();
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
        editor.document.project.input.film_baseline(),
        &offscreen,
        editor.document.state.fixture_area(offscreen.id),
    )
    .unwrap();
    let normalized = editor
        .positive_recipe_for_source(
            InputSettings::Digital {},
            &offscreen,
            editor.photo_settings(),
        )
        .unwrap()
        .neutral
        .processing_transform()
        .unwrap()
        .1;
    assert!(((normalized.x_axis.length() / native.x_axis.length()).log2() - 2.25).abs() < 0.03);
    let before = editor.document.state.project.clone();
    let mut candidate = editor.document.capture();
    candidate.project.source_mut(id).unwrap().adjustment_layers = offscreen.adjustment_layers;
    crate::editor::tests::photograph(&candidate, id, &device.limits()).unwrap();
    assert_eq!(editor.document.state.project, before);
    assert!(editor.document.visit.canvas.ready.is_none());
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
        let id = document.project.sources[0].id;

        document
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
        let source = document.project.source_mut(id).unwrap();
        source.adjustment_layers = Some(layers);

        assert!((1e38_f64 as f32).is_finite());
        assert!(!((1e38_f64 * 3_f64.exp2()) as f32).is_finite());
        let record = document.project.source(id).unwrap();
        let zero_start = crate::editor::processing::source_stages(
            None,
            InputSettings::Digital {},
            document.project.input.film_baseline(),
            record,
            document.state.fixture_area(record.id),
        );
        zero_start.unwrap();
        let path = directory.path().join(format!("{name}.antitone"));
        document.capture().save(&path, Save::New).unwrap();
        if reference_ev < 0. {
            let mut opened = Document::open(&path).unwrap();
            let development = crate::source::Development::synthetic(
                crate::source::DevelopmentWhiteBalance::AsShot,
                [1.; 4],
                document.state.fixture_area(id),
                (glam::DMat3::IDENTITY * 1e38).to_cols_array_2d(),
            );
            opened.record_development(id, development);
            crate::editor::tests::photograph(&opened, id, &Default::default())
                .expect("attenuation must remain available to rendering admission");
            assert_eq!(
                opened.project.input.film_baseline(),
                document.project.input.film_baseline()
            );
            assert_eq!(opened.project.sources, document.project.sources);
            assert!(!opened.dirty());
        } else {
            let mut saved = Project::load(&path).unwrap();
            saved.source_mut(id).unwrap().starting_ev = Some(3.);
            saved.save(&path, Save::Replace).unwrap();
            let mut opened =
                Document::open(&path).expect("rendering range must not restrict metadata Open");
            let development = crate::source::Development::synthetic(
                crate::source::DevelopmentWhiteBalance::AsShot,
                [1.; 4],
                document.state.fixture_area(id),
                (glam::DMat3::IDENTITY * 1e38).to_cols_array_2d(),
            );
            opened.record_development(id, development);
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
