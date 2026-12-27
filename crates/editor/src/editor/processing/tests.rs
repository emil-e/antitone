use super::*;
use crate::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    geometry::SourcePoint,
    image_recipe::ImageRecipe,
    project::AdjustmentLayers,
    rendering::preview::PhotographRequest,
    source::Development,
};

pub(in crate::editor) async fn fixture() -> (Editor, wgpu::Device, crate::gpu::submission::Queue) {
    let instance = crate::gpu::instance();
    let adapter = instance.request_adapter(&Default::default()).await.unwrap();
    let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
        .await
        .unwrap();
    let mut editor = super::super::tests::fixture();

    let development = Development {
        mode: crate::source::DevelopmentWhiteBalance::Unity,
        white_balance: [1.; 4],
        layout: crate::source::SourceLayout {
            dimensions: [150, 100],
            active_area: [120, 73, 23, 19],
        },
        camera_to_ap1: glam::DMat3::IDENTITY.to_cols_array_2d(),
    };
    let registration = Source {
        starting_ev: None,

        id: SourceId(0),
        path: "local-fixture.ARW".into(),

        adjustment_layers: Some(
            crate::project::AdjustmentLayers::with_global(editor.photo_settings()).unwrap(),
        ),
        repairs: Default::default(),
        orientation: Some(Default::default()),
        crop: None,
    };
    let id = editor
        .document
        .fixture()
        .register_resolved(registration, development)
        .unwrap();
    let key = editor.document.accepted().source_key(id).unwrap();
    editor.document.view().set_id(Some(id));
    crate::editor::source::testing::capture_selected_demand(&mut editor);
    let display = crate::editor::display::DisplayFixture::for_device(&device);
    let pixels = Arc::new(
        crate::scan::SourceProxy::from_cached(
            [7, 5],
            vec![[1100., 900., 750., 0.]; 35],
            glam::DMat3::IDENTITY,
        )
        .unwrap(),
    );
    let renderer = display.renderer(&queue);
    editor.initialize_viewer(renderer.clone());
    // The local-layer samples below exist only on the synthetic proxy grid.
    editor.document.view().preview_mut().working.proxy_only = true;
    let proxy = crate::editor::tests::fixture_proxy(&renderer, pixels, &key);
    editor.document.view().set_loaded(Some(NativePhoto {
        reference: None,
        developed: crate::editor::tests::developed_fixture(),
        key,
    }));
    editor.document.view().preview_mut().set_proxy(proxy);
    editor.document.view().set_source(false);
    editor
        .document
        .presentation
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Photo);
    let mut layers = AdjustmentLayers::default();
    for (name, adjustment) in [
        ("Linear", local(0.7)),
        (
            "Radial",
            AdjustmentLayer {
                mask: AdjustmentLayerCoverage::Radial {
                    center: SourcePoint([131., 82.]),
                    radii: [10., 7.],
                    angle: 0.4,
                    feather: 0.65,
                },
                grade: GradeSettings {
                    tone: crate::grade::ToneSettings {
                        contrast: 1.2,
                        ..Default::default()
                    },
                    saturation: crate::grade::SaturationSettings {
                        amount: 1.3,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..local(0.)
            },
        ),
    ] {
        layers.add(name.into(), adjustment).unwrap();
    }
    editor
        .document
        .fixture()
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers = Some(layers);
    editor.document.accepted().seed_fixture_ids(id);
    let area = editor.document.view().loaded().unwrap().area();
    let layout = editor.document.view().viewport_mut().layout(
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.)),
        area,
        1.,
    );
    editor
        .document
        .presentation
        .canvas_frame
        .borrow_mut()
        .layout = Some((layout, 1.));
    let selected = editor
        .selected_adjustment_layer_settings()
        .unwrap_or_default();
    editor.set_test_photo_settings(|photo| *photo = selected);
    (editor, device, queue)
}

fn local(exposure: f64) -> AdjustmentLayer {
    AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([121., 74.]),
            end: SourcePoint([142., 91.]),
        },
        grade: GradeSettings {
            exposure,
            ..Default::default()
        },
        enabled: true,
        invert: false,
        strength: 0.8,
    }
}

fn edit_fixture_layers(
    editor: &mut Editor,
    id: SourceId,
    edit: impl FnOnce(&mut AdjustmentLayers),
) {
    let mut fixture = editor.document.fixture();
    let source = fixture.project.source_mut(id).unwrap();
    edit(source.adjustment_layers.as_mut().unwrap());
}

fn positive(editor: &Editor) -> ImageRecipe {
    editor.document.photograph().unwrap()
}

fn frame(editor: &mut impl crate::editor::tests::UiFixture, context: &egui::Context) {
    editor.before_frame();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            ..Default::default()
        },
        |ui| editor.ui(ui),
    );
    output.textures_delta.clear();
}

#[test]
fn captured_grades_follow_processing_not_names_allocator_or_view_state() {
    pollster::block_on(async {
        let (mut editor, _, _) = fixture().await;
        let id = editor.document.view().id().unwrap();
        let proxy = editor
            .document
            .view()
            .preview()
            .developed_proxy()
            .cloned()
            .unwrap();
        let first = positive(&editor);
        let unchanged = positive(&editor);
        assert_eq!(first.clone(), unchanged.clone());
        edit_fixture_layers(&mut editor, id, |layers| {
            layers
                .rename(layers.records()[0].id, "Renamed".into())
                .unwrap();
        });
        editor.document.view().set_source_exposure(2.);
        editor.document.view().viewport_mut().zoom = Some(3.);
        editor.document.set_target(OutputTarget::Srgb);
        let renamed = positive(&editor);
        assert_eq!(first.clone(), renamed.clone());
        let old_snapshot = first.grade.clone();
        edit_fixture_layers(&mut editor, id, |layers| {
            layers
                .move_relative(layers.records()[1].id, layers.records()[0].id, false)
                .unwrap();
        });
        let reordered = positive(&editor);
        assert_ne!(first, reordered);
        assert_eq!(first.grade, old_snapshot);
        let adjustment_layers::Target::Layer(selected) = editor.adjustment_layer_target() else {
            panic!("fixture has a selected layer");
        };
        editor.set_test_photo_settings(|photo| photo.exposure = 1.);
        let graded = positive(&editor);
        for (index, record) in editor
            .document
            .accepted()
            .project
            .source(id)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .records()
            .iter()
            .enumerate()
        {
            let actual = graded.grade.layers()[index];
            if record.id == selected {
                assert_eq!(actual.grade, editor.photo_settings());
                assert_eq!(actual.grade.exposure, 1.);
            } else {
                assert_eq!(actual, reordered.grade.layers()[index]);
            }
        }
        assert_ne!(reordered.clone(), graded.clone());
        let wb = crate::color::Balance {
            warmth: 0.017,
            tint: -0.013,
        };
        editor
            .document
            .fixture()
            .project
            .input
            .film_baseline_mut()
            .unwrap()
            .wb = wb;
        let roll_graded = positive(&editor);
        assert_ne!(graded.clone(), roll_graded.clone());
        assert_eq!(graded.grade, roll_graded.grade);
        assert_eq!(first.grade, old_snapshot);
        assert!(proxy.same_source(editor.document.view().preview().developed_proxy().unwrap()));
    });
}

#[test]
fn measured_film_base_is_captured_by_editor_and_document_recipes() {
    pollster::block_on(async {
        let (mut editor, device, _) = fixture().await;
        let first = editor.document.view().id().unwrap();
        let mut source = editor
            .document
            .accepted()
            .project
            .source(first)
            .unwrap()
            .clone();
        source.id = SourceId(0);
        source.path = "coarser-source.ARW".into();
        source.adjustment_layers = None;
        let development = editor
            .document
            .view()
            .loaded()
            .unwrap()
            .key
            .development()
            .clone();
        let second = editor
            .document
            .fixture()
            .register_resolved(source, development)
            .unwrap();
        let calibration = Calibration {
            dmin: editor.dmin().unwrap() * 1.1,
        };
        editor.set_dmin(Some(calibration.dmin));
        crate::editor::tests::photograph(&editor.document.capture(), second, &device.limits())
            .unwrap();
        let document = editor.document.accepted();
        let source = document.project.source(second).unwrap();
        let actual = editor.document.photograph_for(second).unwrap();
        let document_recipe = editor.document.capture().image_recipe(second).unwrap();
        assert_eq!(actual.neutral, document_recipe.neutral);
        assert_eq!(actual.neutral.input().calibration(), Some(calibration));
        assert_eq!(
            actual.neutral.processing_transform().unwrap().1,
            glam::DMat3::IDENTITY
        );
        recipe_stages(&actual, &device.limits()).unwrap();
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                document.fixture_area(source.id),
                [2, 2],
                vec![DVec3::splat(5.235436781787922); 4],
            )
            .unwrap(),
        );
        let field = crate::flat_field::FlatFieldSettings::new(source.path.clone(), map);
        *editor
            .document
            .fixture()
            .project
            .input
            .flat_field_mut()
            .unwrap() = Some(field);
        pollster::block_on(editor.correction().wait_until_ready()).unwrap();
        editor.document.view().set_id(Some(second));
        let recipe = editor.document.accepted().image_recipe(second).unwrap();
        assert_eq!(recipe.neutral.input().calibration(), Some(calibration));
    });
}

#[test]
fn correction_leaves_inversion_parameters_and_captured_layer_stacks_unchanged() {
    pollster::block_on(async {
        let (mut editor, _, _) = fixture().await;
        let first = positive(&editor);
        let id = editor.document.view().id().unwrap();
        let document = editor.document.accepted();
        let source = document.project.source(id).unwrap();
        let field = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                document.fixture_area(source.id),
                [2, 2],
                vec![DVec3::new(1.1, 0.9, 1.2); 4],
            )
            .unwrap(),
        );
        let settings =
            crate::flat_field::FlatFieldSettings::new(source.path.clone(), field.clone());
        *editor
            .document
            .fixture()
            .project
            .input
            .flat_field_mut()
            .unwrap() = Some(settings);
        pollster::block_on(editor.correction().wait_until_ready()).unwrap();
        let accepted = editor.document.capture();
        let mut corrected = positive(&editor);
        assert_eq!(corrected.neutral.correction(), Some(&field));
        corrected.neutral.set_correction(None);
        assert_eq!(
            first, corrected,
            "correction acts on source pixels, not on the inversion or layer controls"
        );
        let mut repeated = positive(&editor);
        assert!(repeated.neutral.correction().is_some());
        repeated.neutral.set_correction(None);
        assert_eq!(corrected, repeated);

        let mut digital_development = editor
            .document
            .accepted()
            .source_key(id)
            .unwrap()
            .development()
            .clone();
        digital_development.mode = crate::source::DevelopmentWhiteBalance::AsShot;
        editor
            .document
            .fixture()
            .record_development(id, digital_development);
        let mut digital = editor.document.capture();
        digital.project.input = InputSettings::Digital {};
        let digital = digital.image_recipe(id).unwrap();
        assert!(digital.neutral.correction().is_none());

        *editor
            .document
            .fixture()
            .project
            .input
            .flat_field_mut()
            .unwrap() = None;
        editor
            .document
            .correction
            .publisher()
            .publish(Default::default());
        assert_eq!(positive(&editor), first);
        let captured = accepted.image_recipe(id).unwrap();
        assert_eq!(captured.neutral.correction(), Some(&field));
        edit_fixture_layers(&mut editor, id, |layers| layers.clear());
        let empty = positive(&editor);
        assert!(empty.grade.layers().is_empty());
        assert_eq!(
            first.grade.layers().len(),
            2,
            "captured resources remain immutable after deletion"
        );
    });
}

#[test]
fn offscreen_extreme_mask_does_not_veto_reference_edits() {
    pollster::block_on(async {
        let (mut editor, _, _) = fixture().await;
        let id = editor.document.view().id().unwrap();
        let mut other = editor
            .document
            .accepted()
            .project
            .source(id)
            .unwrap()
            .clone();
        other.path = "offscreen.ARW".into();
        let mut layers = AdjustmentLayers::default();
        let mut adjustment = local(1.);
        adjustment.strength = 1.;
        adjustment.mask = AdjustmentLayerCoverage::Radial {
            center: SourcePoint([121., 74.]),
            radii: [f64::MIN_POSITIVE, 1.],
            angle: 0.,
            feather: 0.5,
        };
        layers
            .add("Unrepresentable mask".into(), adjustment)
            .unwrap();
        other.adjustment_layers = Some(layers);
        editor.document.fixture().project.add_source(other).unwrap();
        let mut expected = editor.document.accepted().project.clone();
        let dmin = editor.dmin().unwrap() * 1.1;
        if let InputSettings::Film {
            interpretation:
                crate::processing::FilmInterpretation::Negative {
                    dmin: reference_min,
                    ..
                },
            ..
        } = &mut expected.input
        {
            *reference_min = Some(dmin);
        }
        calibration::set_dmin(&mut editor, dmin).unwrap();
        assert_eq!(editor.document.accepted().project, expected);
        editor.prepared_positive_recipe().unwrap();
    });
}

#[test]
fn original_requests_and_scopes_capture_the_same_immutable_stack() {
    use crate::application::test_support::with_application;
    use std::time::Instant;

    let mut editor = super::super::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.9)));
    editor.document.view().set_source(false);
    editor
        .document
        .presentation
        .inspector_tab
        .set(crate::editor::ui::InspectorTab::Photo);
    let id = editor.document.view().id().unwrap();
    let layers = AdjustmentLayers::with_global(GradeSettings {
        exposure: 0.6,
        ..Default::default()
    })
    .unwrap();
    editor
        .document
        .fixture()
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers = Some(layers);
    let selected = editor.selected_adjustment_layer_settings().unwrap();
    editor.set_test_photo_settings(|photo| *photo = selected);
    let capture = |editor: &Editor| PhotographRequest::Recipe(Arc::new(positive(editor)));

    with_application(editor, |app| {
        let context = egui::Context::default();
        let paint = |app: &mut crate::application::test_support::TestApplication<'_, Editor>,
                     expected: &PhotographRequest| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                frame(app, &context);
                if let Some(view) =
                    app.read(|editor| editor.scope_request().map(|scope| scope.view().clone()))
                    && view.matches_photograph(expected)
                {
                    return view;
                }
                assert!(
                    Instant::now() < deadline,
                    "did not paint the expected scope input"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let accepted = app.read(capture);
        let before = paint(app, &accepted);
        let request = app.read(|editor| {
            let layout = editor.canvas_layout().unwrap().0;
            let raster = layout.physical_frame_raster(1.);
            Arc::new(original_view::Demand {
                capture: accepted.clone(),
                target: editor.document.target(),
                view: ViewRequest {
                    area: raster.bounds().unwrap(),
                    output: raster.output,
                    frame: Some(raster),
                },
                composition: layout.composition,
                source: editor.source_context().unwrap().source,
            })
        });
        let captured = request.capture.clone();
        assert_eq!(request.target, before.target());
        assert_eq!(captured.recipe(), before.capture().recipe());

        app.update(|editor| {
            edit_fixture_layers(editor, id, |layers| {
                layers
                    .edit(layers.records()[0].id, |layer| layer.strength = 0.35)
                    .unwrap();
            });
        });
        let changed = app.read(capture);
        assert!(changed != captured);
        let after = paint(app, &changed);
        app.read(|editor| {
            assert_eq!(editor.scope_input().unwrap().1.recipe(), changed.recipe());
        });
        let preview = app.read(|editor| editor.display.renderer.clone().unwrap());
        let read = |view| {
            crate::preview_readback::frame_pixels(
                preview.evaluation().device(),
                preview.queue(),
                view,
            )
        };
        let old_pixels = read(&before);
        let new_pixels = read(&after);
        assert!(old_pixels.iter().any(|pixel| pixel[3] == 1.));
        assert!(new_pixels.iter().any(|pixel| pixel[3] == 1.));
        assert_ne!(old_pixels, new_pixels);

        let late = pollster::block_on(original_view::OriginalView::prepare(request, preview))
            .unwrap()
            .expect("the held request must still render the earlier grade");
        assert_eq!(late.capture().recipe(), accepted.recipe());
        app.update(|editor| {
            editor.document.view().set_source(true);
            editor.document.view().set_source_exposure(2.);
            assert!(
                !editor.scope_input().unwrap().1.is_inspection(),
                "before repaint, scopes still describe the painted positive"
            );
        });
        let inspection = app.read(|editor| {
            PhotographRequest::inspection(
                editor
                    .source_parameters(editor.document.view().viewing().exposure)
                    .unwrap(),
            )
            .unwrap()
        });
        paint(app, &inspection);
        app.read(|editor| {
            assert!(editor.scope_input().unwrap().1.is_inspection());
            assert!(
                editor
                    .document
                    .view()
                    .preview()
                    .working
                    .capture()
                    .unwrap()
                    .is_inspection()
            );
        });
    });
}

fn with_painted_proxy(test: impl FnOnce(&mut Editor, wgpu::Device, crate::gpu::submission::Queue)) {
    let (editor, device, queue) = pollster::block_on(fixture());
    crate::application::test_support::with_application(editor, |app| {
        let context = egui::Context::default();
        frame(app, &context);
        app.run_until(Duration::from_secs(10), |e| {
            !e.document.view().preview().fallback.pending()
        });
        frame(app, &context);
        app.update(|editor| test(editor, device, queue));
    });
}

#[test]
fn original_recipes_follow_active_consumers_not_ui_history() {
    use std::{sync::Weak, time::Instant};

    with_painted_proxy(|editor, device, queue| {
        let published = editor.scope_request().unwrap().view().clone();
        let before = crate::preview_readback::frame_pixels(&device, &queue, &published);

        let mut original = original_view::OriginalView::default();
        let observe = |editor: &Editor, original: &mut original_view::OriginalView| {
            let layout = editor.canvas_layout().unwrap().0;
            let frame = layout.physical_frame_raster(1.);
            let recipe = editor.document.photograph().unwrap();
            let target = editor.document.target();
            let source = editor.source_context().unwrap().source;
            original.observe(original_view::Demand {
                capture: PhotographRequest::Recipe(Arc::new(recipe)),
                target,
                view: ViewRequest {
                    area: frame.bounds().unwrap(),
                    output: frame.output,
                    frame: Some(frame),
                },
                composition: layout.composition,
                source,
            });
            original.last_edit = Instant::now() - Duration::from_secs(1);
        };
        let track_recipe = |request: &original_view::Demand| -> Weak<ImageRecipe> {
            match &request.capture {
                PhotographRequest::Recipe(recipe) => Arc::downgrade(recipe),
                _ => panic!("original demand must capture photographic intent"),
            }
        };
        let live_recipes = |recipes: &[Weak<ImageRecipe>]| {
            recipes
                .iter()
                .filter(|recipe| recipe.strong_count() != 0)
                .count()
        };
        observe(editor, &mut original);
        // Keep a consumer independently of current demand; workflow tests exercise actual jobs.
        let held = original.request().unwrap();
        let held_recipe = track_recipe(&held);
        let mut requested = vec![held_recipe.clone()];
        for i in 1..=40 {
            editor.set_test_photo_settings(|photo| photo.exposure = f64::from(i) / 100.);
            observe(editor, &mut original);
            let latest = original.request().unwrap();
            let latest_recipe = track_recipe(&latest);
            let expected = editor.document.photograph().unwrap();
            assert_eq!(*latest_recipe.upgrade().unwrap(), expected);
            requested.push(latest_recipe.clone());
            assert!(held_recipe.upgrade().is_some());
            assert!(published.capture() != &latest.capture);
            drop(latest);
            assert!(
                latest_recipe.upgrade().is_some(),
                "current demand is an independent consumer"
            );
            assert_eq!(
                live_recipes(&requested),
                2,
                "only held work and current demand retain recipe captures"
            );
        }
        let newest = original.request().unwrap();
        assert!(!Arc::ptr_eq(&newest, &held));
        assert!(original.settled().is_none());
        drop(held);
        assert!(held_recipe.upgrade().is_none());

        original.leave();
        assert_eq!(
            live_recipes(&requested),
            1,
            "the outstanding consumer owns its capture after UI retirement"
        );
        drop(newest);
        assert_eq!(live_recipes(&requested), 0);
        assert_eq!(
            crate::preview_readback::frame_pixels(&device, &queue, &published),
            before,
            "edits cannot mutate or withdraw a held rendered frame"
        );
    });
}

#[test]
fn capturing_other_photos_does_not_retain_unreferenced_recipes() {
    pollster::block_on(async {
        let (mut editor, _, _) = fixture().await;
        let document = editor.document.accepted();
        let record = document
            .project
            .source(editor.document.view().id().unwrap())
            .unwrap();
        let development = document
            .source_key(record.id)
            .unwrap()
            .development()
            .clone();
        let mut tracked = Vec::new();
        let mut held = None;
        for i in 0..36 {
            let mut source = record.clone();
            source.path = format!("fixture-{i}.ARW").into();
            let id = editor
                .document
                .fixture()
                .register_resolved(source, development.clone())
                .unwrap();
            let input = Arc::new(editor.document.photograph_for(id).unwrap());
            tracked.push(Arc::downgrade(&input));
            if i == 35 {
                held = Some(input);
            }
        }
        assert_eq!(
            tracked
                .iter()
                .filter(|recipe| recipe.strong_count() != 0)
                .count(),
            1,
            "only the explicitly held photograph owns its capture"
        );
        drop(held);
        assert!(tracked.iter().all(|recipe| recipe.upgrade().is_none()));
    });
}

#[test]
fn document_replacement_leaves_a_held_painted_frame_usable() {
    with_painted_proxy(|editor, device, queue| {
        let published = editor.scope_request().unwrap().view().clone();
        let PhotographRequest::Recipe(recipe) = published.capture() else {
            panic!("paint must capture the selected recipe");
        };
        let recipe = Arc::downgrade(recipe);
        let pixels = crate::preview_readback::frame_pixels(&device, &queue, &published);
        assert!(pixels.iter().any(|pixel| pixel[3] == 1.));

        let captured = editor.document.capture();
        let id = editor.document.view().id();
        editor.install_project(captured);
        assert!(editor.document.view().preview().working.device().is_some());
        assert!(editor.scope_request().is_none());
        assert!(
            recipe.upgrade().is_some(),
            "a held frame owns its photograph independently of the editor document"
        );
        assert_eq!(
            crate::preview_readback::frame_pixels(&device, &queue, &published),
            pixels
        );
        drop(published);
        assert!(
            recipe.upgrade().is_none(),
            "the successor document does not retain a departed painted photograph"
        );

        editor.document.view().set_id(id);
        assert!(editor.document.photograph().is_ok());
    });
}
