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
    editor.initialize_viewer(&device, &queue);
    let development = Development {
        mode: crate::project::DevelopmentWhiteBalance::Unity,
        white_balance: [1.; 4],
        layout: crate::source::SourceLayout {
            dimensions: [150, 100],
            active_area: [120, 73, 23, 19],
        },
        camera_to_ap1: glam::DMat3::IDENTITY.to_cols_array_2d(),
    };
    let registration = Source {
        capture_time: None,
        starting_ev: None,

        id: SourceId(0),
        path: "local-fixture.ARW".into(),

        white_balance: Some(crate::project::RecordedWhiteBalance {
            mode: crate::project::DevelopmentWhiteBalance::Unity,
            gains: development.white_balance,
        }),
        adjustment_layers: Some(crate::project::AdjustmentLayers::with_global(
            editor.photo_settings(),
        )),
        repairs: Default::default(),
        orientation: Default::default(),
        crop: None,
    };
    let record = crate::source::ResolvedSource {
        source: registration,
        development,
    };
    let id = editor.document.register_resolved(record.clone()).unwrap();
    editor.document.visit.current_source = Some(id);
    let display = crate::editor::display::DisplayFixture::for_device(&device);
    let pixels = Arc::new(
        crate::scan::CameraPixels::from_cached(
            [7, 5],
            vec![[1100., 900., 750., 0.]; 35],
            glam::DMat3::IDENTITY,
        )
        .unwrap(),
    );
    let proxy = display
        .renderer(&queue)
        .camera_proxy(&pixels, record.development.layout.active_area)
        .unwrap();
    editor.document.visit.canvas.ready = Some(Ready {
        reference: None,
        developed: crate::editor::tests::developed_fixture(),
        file: thumbnails::FileKey::new(&record.source.path),
        thumbnail: None,
        path: record.source.path.clone(),
        area: record.development.layout.active_area.into(),
        analysis_support: None,
        proxy,
        record,
    });
    editor.document.source = false;
    editor.tab = 1;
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
                photo: AdjustmentLayerSettings {
                    contrast: 1.2,
                    saturation: 1.3,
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
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers = Some(layers);
    editor.document.seed_fixture_ids(id);
    editor.document.visit.canvas.last_layout = Some((
        editor.document.visit.canvas.viewport.layout(
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.)),
            editor.document.visit.canvas.ready.as_ref().unwrap().area,
            1.,
        ),
        1.,
    ));
    *editor.photo_settings_mut() = editor
        .selected_adjustment_layer_settings()
        .unwrap_or_default();
    (editor, device, queue)
}

fn local(exposure: f64) -> AdjustmentLayer {
    AdjustmentLayer {
        mask: AdjustmentLayerCoverage::Linear {
            start: SourcePoint([121., 74.]),
            end: SourcePoint([142., 91.]),
        },
        photo: AdjustmentLayerSettings {
            exposure,
            ..Default::default()
        },
        enabled: true,
        invert: false,
        strength: 0.8,
    }
}

fn positive(editor: &Editor) -> ImageRecipe {
    editor
        .positive_recipe(
            &editor.document.project.input,
            editor.document.project.roll,
            editor.photo_settings(),
        )
        .unwrap()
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
        let id = editor.document.visit.current_source.unwrap();
        let proxy = editor
            .document
            .visit
            .canvas
            .ready
            .as_ref()
            .unwrap()
            .proxy
            .clone();
        let first = positive(&editor);
        let unchanged = positive(&editor);
        assert_eq!(first.clone(), unchanged.clone());
        let layers = editor
            .document
            .project
            .source_mut(id)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap();
        layers.layers[0].name = "Renamed".into();
        editor.source_exposure = 2.;
        editor.document.visit.canvas.viewport.zoom = Some(3.);
        editor.document.set_target(OutputTarget::Srgb);
        let renamed = positive(&editor);
        assert_eq!(first.clone(), renamed.clone());
        let old_snapshot = first.grade.clone();
        editor
            .document
            .project
            .source_mut(id)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap()
            .layers
            .reverse();
        let reordered = positive(&editor);
        assert_ne!(first, reordered);
        assert_eq!(first.grade, old_snapshot);
        let adjustment_layers::Target::Layer(selected) = editor.adjustment_layer_target() else {
            panic!("fixture has a selected layer");
        };
        editor.photo_settings_mut().exposure = 1.;
        let graded = positive(&editor);
        for (index, record) in editor
            .document
            .project
            .source(id)
            .unwrap()
            .adjustment_layers
            .as_ref()
            .unwrap()
            .layers
            .iter()
            .enumerate()
        {
            let actual = graded.grade.layers()[index];
            if record.id == selected {
                assert_eq!(actual.photo, editor.photo_settings());
                assert_eq!(actual.photo.exposure, 1.);
            } else {
                assert_eq!(actual, reordered.grade.layers()[index]);
            }
        }
        assert_ne!(reordered.clone(), graded.clone());
        editor.document.project.roll.wb = crate::color::Balance {
            warmth: 0.017,
            tint: -0.013,
        };
        let roll_graded = positive(&editor);
        assert_ne!(graded.clone(), roll_graded.clone());
        assert_eq!(graded.grade, roll_graded.grade);
        assert_eq!(first.grade, old_snapshot);
        assert!(proxy.same_source(&editor.document.visit.canvas.ready.as_ref().unwrap().proxy));
    });
}

#[test]
fn dense_calibration_is_captured_by_editor_and_document_recipes() {
    pollster::block_on(async {
        let (mut editor, device, _) = fixture().await;
        let first = editor.document.visit.current_source.unwrap();
        let mut source = editor.document.project.source(first).unwrap().clone();
        source.id = SourceId(0);
        source.path = "coarser-source.ARW".into();
        source.adjustment_layers = None;
        let development = editor
            .document
            .visit
            .canvas
            .ready
            .as_ref()
            .unwrap()
            .record
            .development
            .clone();
        let second = editor
            .document
            .register_resolved(crate::source::ResolvedSource {
                source,
                development,
            })
            .unwrap();
        let calibration = Calibration {
            dmax: DVec3::splat(0.5 / 65535.),
            ..editor.calibration().unwrap()
        };
        editor.set_dmax(Some(calibration.dmax));
        crate::editor::tests::photograph(&editor.document.capture(), second, &device.limits())
            .unwrap();
        let source = editor.document.project.source(second).unwrap();
        let actual = editor
            .positive_recipe_for_source(
                editor.input(),
                editor.document.project.roll,
                source,
                AdjustmentLayerSettings::default(),
            )
            .unwrap();
        let document_recipe = editor.document.capture().image_recipe(second).unwrap();
        assert_eq!(actual.neutral, document_recipe.neutral);
        assert_eq!(actual.neutral.input.calibration(), Some(calibration));
        assert_eq!(
            actual.neutral.processing_transform().unwrap().1,
            glam::DMat3::IDENTITY
        );
        PhotographRequest::Recipe(Arc::new(actual))
            .validate(&device.limits())
            .unwrap();
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                editor.document.state.fixture_area(source.id),
                [2, 2],
                vec![DVec3::splat(5.235436781787922); 4],
            )
            .unwrap(),
        );
        let field = crate::flat_field::FlatFieldSettings::new(source.path.clone(), map);
        *editor.document.project.input.flat_field_mut().unwrap() = Some(field);
        editor.document.correction =
            Correction::prepare(&device, editor.document.project.input.flat_field(), None)
                .unwrap()
                .into();
        editor.document.visit.current_source = Some(second);
        let recipe = editor.document.state.image_recipe(second).unwrap();
        assert_eq!(recipe.neutral.input.calibration(), Some(calibration));
    });
}

#[test]
fn correction_leaves_inversion_parameters_and_captured_layer_stacks_unchanged() {
    pollster::block_on(async {
        let (mut editor, device, _) = fixture().await;
        let first = positive(&editor);
        let id = editor.document.visit.current_source.unwrap();
        let source = editor.document.project.source(id).unwrap().clone();
        let field = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                editor.document.state.fixture_area(source.id),
                [2, 2],
                vec![DVec3::new(1.1, 0.9, 1.2); 4],
            )
            .unwrap(),
        );
        let settings =
            crate::flat_field::FlatFieldSettings::new(source.path.clone(), field.clone());
        *editor.document.project.input.flat_field_mut().unwrap() = Some(settings);
        editor.document.correction =
            Correction::prepare(&device, editor.document.project.input.flat_field(), None)
                .unwrap()
                .into();
        let accepted_input = editor.input();
        let mut corrected = positive(&editor);
        assert_eq!(corrected.neutral.correction.take(), Some(field.clone()));
        assert_eq!(
            first, corrected,
            "correction acts on source pixels, not on the inversion or layer controls"
        );
        let mut repeated = positive(&editor);
        assert!(repeated.neutral.correction.take().is_some());
        assert_eq!(corrected, repeated);

        let mut digital_development = editor
            .document
            .source_key(id)
            .unwrap()
            .development()
            .clone();
        digital_development.mode = crate::project::DevelopmentWhiteBalance::AsShot;
        editor
            .document
            .state
            .record_development(id, digital_development);
        let digital = editor
            .positive_recipe(
                InputSettings::Digital {},
                editor.document.project.roll,
                editor.photo_settings(),
            )
            .unwrap();
        assert!(digital.neutral.correction.is_none());

        *editor.document.project.input.flat_field_mut().unwrap() = None;
        editor.document.correction = None.into();
        assert_eq!(positive(&editor), first);
        let captured = editor
            .positive_recipe(
                accepted_input,
                editor.document.project.roll,
                editor.photo_settings(),
            )
            .unwrap();
        assert_eq!(captured.neutral.correction, Some(field));
        editor
            .document
            .project
            .source_mut(id)
            .unwrap()
            .adjustment_layers
            .as_mut()
            .unwrap()
            .layers
            .clear();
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
fn offscreen_unrenderable_layer_does_not_veto_reference_edits() {
    pollster::block_on(async {
        let (mut editor, device, _) = fixture().await;
        let id = editor.document.visit.current_source.unwrap();
        let mut other = editor.document.state.project.source(id).unwrap().clone();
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
        other.adjustment_layers = Some(layers.clone());
        let mut disabled = other.clone();
        for record in &mut disabled.adjustment_layers.as_mut().unwrap().layers {
            record.adjustment.enabled = false;
        }
        validate_source(
            Some(&device),
            editor.input(),
            editor.document.project.roll,
            &disabled,
            editor.document.state.fixture_area(disabled.id),
        )
        .unwrap();
        assert!(
            validate_source(
                Some(&device),
                editor.input(),
                editor.document.project.roll,
                &other,
                editor.document.state.fixture_area(disabled.id),
            )
            .is_err()
        );
        let other_id = editor.document.state.project.add_source(other).unwrap();
        let mut expected = editor.document.state.project.clone();
        let dmin = editor.dmin().unwrap() * 1.1;
        let dmax = editor.dmax().unwrap() * 0.9;
        if let InputSettings::Film {
            interpretation:
                crate::processing::FilmInterpretation::Negative {
                    dmin: reference_min,
                    dmax: reference_max,
                    ..
                },
            ..
        } = &mut expected.input
        {
            *reference_min = Some(dmin);
            *reference_max = Some(dmax);
        }
        calibration::set_dmin(&mut editor, dmin).unwrap();
        calibration::set_dmax(&mut editor, dmax).unwrap();
        assert_eq!(editor.document.state.project, expected);
        assert!(
            validate_source(
                Some(&device),
                editor.input(),
                editor.document.project.roll,
                editor.document.state.project.source(other_id).unwrap(),
                editor.document.state.fixture_area(disabled.id),
            )
            .is_err(),
            "the offscreen layer still cannot render"
        );
        editor
            .validated_positive_recipe(
                editor.input(),
                editor.document.project.roll,
                editor.photo_settings(),
            )
            .unwrap();
    });
}

#[test]
fn original_requests_and_scopes_capture_the_same_immutable_stack_and_reject_stale_results() {
    use crate::application::test_support::with_application;
    use std::time::Instant;

    let mut editor = super::super::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.9)));
    editor.set_dmax(Some(DVec3::splat(0.01)));
    editor.document.source = false;
    editor.tab = 1;
    let id = editor.document.visit.current_source.unwrap();
    editor
        .document
        .project
        .source_mut(id)
        .unwrap()
        .adjustment_layers = Some(AdjustmentLayers::with_global(AdjustmentLayerSettings {
        exposure: 0.6,
        ..Default::default()
    }));
    *editor.photo_settings_mut() = editor.selected_adjustment_layer_settings().unwrap();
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
        let request = app.update(|editor| {
            let layout = editor.document.visit.canvas.last_layout.unwrap().0;
            let raster = layout.physical_frame_raster(1.);
            let demand = original_view::Demand {
                capture: accepted.clone(),
                target: editor.document.target(),
                view: Some(ViewRequest {
                    area: raster.bounds().unwrap(),
                    output: raster.output,
                    frame: Some(raster),
                }),
                composition: layout.composition,
                source: editor.source_context().unwrap(),
            };
            editor.document.visit.canvas.original.observe(demand);
            editor.document.visit.canvas.original.last_edit =
                Instant::now() - Duration::from_secs(1);
            editor.document.visit.canvas.original.request().unwrap()
        });
        let retired = request.begin().unwrap();
        let captured = request.demand.capture.clone();
        assert_eq!(request.demand.target, before.target());
        assert_eq!(captured.recipe(), before.capture().recipe());

        app.update(|editor| {
            editor
                .document
                .project
                .source_mut(id)
                .unwrap()
                .adjustment_layers
                .as_mut()
                .unwrap()
                .layers[0]
                .adjustment
                .strength = 0.35;
        });
        let changed = app.read(capture);
        assert!(changed != captured);
        let after = paint(app, &changed);
        app.read(|editor| {
            assert_ne!(
                editor.document.visit.canvas.original.continuation(),
                retired
            );
            assert_eq!(editor.scope_input().unwrap().1.recipe(), changed.recipe());
        });
        let services = app.read(|editor| editor.source_services.clone().unwrap());
        let read =
            |view| crate::preview_readback::frame_pixels(&services.device, &services.queue, view);
        let old_pixels = read(&before);
        let new_pixels = read(&after);
        assert!(old_pixels.iter().any(|pixel| pixel[3] == 1.));
        assert!(new_pixels.iter().any(|pixel| pixel[3] == 1.));
        assert_ne!(old_pixels, new_pixels);

        let late = pollster::block_on(request.prepare(services))
            .unwrap()
            .expect("captured original view renders independently of its retired visit");
        assert_eq!(late.capture().recipe(), accepted.recipe());
        assert!(retired.receive(Ok(Some(late))).is_none());
        app.update(|editor| {
            assert!(editor.document.visit.canvas.original.settled().is_none());
            assert!(!editor.document.visit.canvas.original.refining());
            editor.document.source = true;
            editor.source_exposure = 2.;
            assert!(
                !editor.scope_input().unwrap().1.is_inspection(),
                "before repaint, scopes still describe the painted positive"
            );
        });
        let inspection = app.read(|editor| {
            PhotographRequest::inspection(editor.source_parameters(editor.source_exposure).unwrap())
                .unwrap()
        });
        paint(app, &inspection);
        app.read(|editor| {
            assert!(editor.scope_input().unwrap().1.is_inspection());
            assert!(
                editor.document.visit.canvas.original.wanted.is_none(),
                "ordinary source inspection does not request original tool rendering"
            );
        });
    });
}

#[test]
fn original_recipes_follow_active_consumers_not_ui_history() {
    use std::{sync::Weak, time::Instant};

    pollster::block_on(async {
        let (mut editor, device, queue) = fixture().await;
        let context = egui::Context::default();
        frame(&mut editor, &context);
        let published = editor.scope_request().unwrap().view().clone();
        let before = crate::preview_readback::frame_pixels(&device, &queue, &published);

        let observe = |editor: &mut Editor| {
            let layout = editor.document.visit.canvas.last_layout.unwrap().0;
            let frame = layout.physical_frame_raster(1.);
            let recipe = editor
                .positive_recipe(
                    editor.input(),
                    editor.document.project.roll,
                    editor.photo_settings(),
                )
                .unwrap();
            let target = editor.document.target();
            let source = editor.source_context().unwrap();
            editor
                .document
                .visit
                .canvas
                .original
                .observe(original_view::Demand {
                    capture: PhotographRequest::Recipe(Arc::new(recipe)),
                    target,
                    view: Some(ViewRequest {
                        area: frame.bounds().unwrap(),
                        output: frame.output,
                        frame: Some(frame),
                    }),
                    composition: layout.composition,
                    source,
                });
            editor.document.visit.canvas.original.last_edit =
                Instant::now() - Duration::from_secs(1);
        };
        let track_recipe = |request: &original_view::Request| -> Weak<ImageRecipe> {
            match &request.demand.capture {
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
        observe(&mut editor);
        // Keep a consumer independently of current demand; workflow tests exercise actual jobs.
        let held = editor.document.visit.canvas.original.request().unwrap();
        let held_recipe = track_recipe(&held);
        let mut requested = vec![held_recipe.clone()];
        for i in 1..=40 {
            editor.photo_settings_mut().exposure = f64::from(i) / 100.;
            observe(&mut editor);
            let latest = editor.document.visit.canvas.original.request().unwrap();
            let latest_recipe = track_recipe(&latest);
            let expected = editor
                .positive_recipe(
                    editor.input(),
                    editor.document.project.roll,
                    editor.photo_settings(),
                )
                .unwrap();
            assert_eq!(*latest_recipe.upgrade().unwrap(), expected);
            requested.push(latest_recipe.clone());
            assert!(held_recipe.upgrade().is_some());
            assert!(published.capture() != &latest.demand.capture);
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
        let newest = editor.document.visit.canvas.original.request().unwrap();
        assert_ne!(newest.completion(), held.completion());
        assert!(held.completion().receive(Ok(None)).is_none());
        assert!(editor.document.visit.canvas.original.settled().is_none());
        drop(held);
        assert!(held_recipe.upgrade().is_none());

        editor.document.visit.canvas.original.wanted = None;
        editor.document.visit.canvas.original = Default::default();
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
        let calibration = editor.calibration().unwrap();
        let record = editor
            .document
            .project
            .source(editor.document.visit.current_source.unwrap())
            .unwrap()
            .clone();
        let development = editor
            .document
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
                .state
                .register_resolved(crate::source::ResolvedSource {
                    source,
                    development: development.clone(),
                })
                .unwrap();
            let source = editor.document.project.source(id).unwrap();
            let input = Arc::new(
                editor
                    .positive_recipe_for_source(
                        calibration,
                        editor.document.project.roll,
                        source,
                        editor.photo_settings(),
                    )
                    .unwrap(),
            );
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
    pollster::block_on(async {
        let (mut editor, device, queue) = fixture().await;
        frame(&mut editor, &egui::Context::default());
        let published = editor.scope_request().unwrap().view().clone();
        let PhotographRequest::Recipe(recipe) = published.capture() else {
            panic!("paint must capture the selected recipe");
        };
        let recipe = Arc::downgrade(recipe);
        let pixels = crate::preview_readback::frame_pixels(&device, &queue, &published);
        assert!(pixels.iter().any(|pixel| pixel[3] == 1.));

        let captured = editor.document.capture();
        let id = editor.document.visit.current_source;
        editor.install_project(captured);
        assert!(editor.document.visit.working_view.device().is_some());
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

        editor.document.visit.current_source = id;
        assert!(
            editor
                .positive_recipe(
                    editor.input(),
                    editor.document.project.roll,
                    editor.photo_settings()
                )
                .is_ok()
        );
    });
}
