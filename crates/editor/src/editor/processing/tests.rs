use super::*;
use crate::{
    adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
    capture::CaptureInfo,
    geometry::SourcePoint,
    image_recipe::ImageRecipe,
    project::AdjustmentLayers,
    rendering::preview::PhotographRequest,
};

pub(in crate::editor) async fn fixture() -> (Editor, wgpu::Device, crate::gpu::submission::Queue) {
    let instance = crate::gpu::instance();
    let adapter = instance.request_adapter(&Default::default()).await.unwrap();
    let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
        .await
        .unwrap();
    let mut editor = super::super::tests::fixture();

    let info = CaptureInfo::synthetic([120, 73, 23, 19], glam::DMat3::IDENTITY.to_cols_array_2d());
    let registration = Photo {
        adjustment_layers: Some(
            crate::project::AdjustmentLayers::with_global(editor.photo_settings()).unwrap(),
        ),
        orientation: Some(Default::default()),
        ..Photo::from_capture("local-fixture.ARW".into())
    };
    let id = editor
        .document
        .fixture()
        .register_resolved(registration, info)
        .unwrap();
    let key = editor.document.accepted().source_key(id).unwrap();
    editor.document.viewer.reset(Some(id));
    crate::editor::source::testing::capture_selected_demand(&mut editor);
    let display = crate::editor::display::DisplayFixture::for_device(&device);
    let pixels = Arc::new(
        crate::scan::CaptureProxy::from_cached(
            [7, 5],
            vec![[1100. / 65535., 900. / 65535., 750. / 65535., 0.]; 35],
            glam::DMat3::IDENTITY,
        )
        .unwrap(),
    );
    let renderer = display.renderer(&queue);
    editor.initialize_viewer(renderer.clone());
    // The local-layer samples below exist only on the synthetic proxy grid.
    editor.document.view().preview_mut().working.proxy_only = true;
    let proxy = crate::editor::tests::fixture_proxy(&renderer, pixels, &key);
    editor.document.view().set_loaded(Some(
        crate::source_recipe::LoadedSource::capture(crate::editor::tests::captured_fixture())
            .fixture_with_key(key),
    ));
    editor.document.view().preview_mut().set_proxy(proxy);
    editor.document.view().set_source(false);
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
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
                    contrast: crate::grade::ContrastSettings {
                        amount: 1.2,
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
        .photo_mut(id)
        .unwrap()
        .adjustment_layers = Some(layers);
    editor.document.accepted().seed_fixture_ids(id);
    let area = editor.document.view().loaded().unwrap().area();
    let layout = editor.document.view().viewport_mut().layout(
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800., 600.)),
        area,
        1.,
    );
    editor.document.viewer.visit.canvas_frame.layout = Some((layout, 1.));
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

fn edit_fixture_layers(editor: &mut Editor, id: PhotoId, edit: impl FnOnce(&mut AdjustmentLayers)) {
    let mut fixture = editor.document.fixture();
    let photo = fixture.project.photo_mut(id).unwrap();
    edit(photo.adjustment_layers.as_mut().unwrap());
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
            .photo(id)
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
        let mut photo = editor
            .document
            .accepted()
            .project
            .photo(first)
            .unwrap()
            .clone();
        photo.id = PhotoId(0);
        photo.source = crate::project::Source::capture("coarser-source.ARW".into());
        photo.adjustment_layers = None;
        let info = editor
            .document
            .view()
            .loaded()
            .unwrap()
            .key()
            .capture_info()
            .unwrap()
            .clone();
        let second = editor
            .document
            .fixture()
            .register_resolved(photo, info)
            .unwrap();
        let calibration = Calibration {
            dmin: editor.dmin().unwrap() * 1.1,
        };
        editor.set_dmin(Some(calibration.dmin));
        crate::editor::tests::photograph(&editor.document.capture(), second, &device.limits())
            .unwrap();
        let document = editor.document.accepted();
        let photo = document.project.photo(second).unwrap();
        let actual = editor.document.photograph_for(second).unwrap();
        let document_recipe = editor.document.capture().image_recipe(second).unwrap();
        assert_eq!(actual.neutral, document_recipe.neutral);
        assert_eq!(actual.neutral.input().calibration(), Some(calibration));
        assert_eq!(
            actual.neutral.processing_transform().unwrap().1.matrix(),
            glam::DMat3::IDENTITY
        );
        recipe_stages(&actual, &device.limits()).unwrap();
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                document.fixture_area(photo.id),
                [2, 2],
                vec![DVec3::splat(5.235436781787922); 4],
            )
            .unwrap(),
        );
        let field =
            crate::flat_field::FlatFieldSettings::new(photo.source.file_name().unwrap(), map);
        *editor
            .document
            .fixture()
            .project
            .input
            .flat_field_mut()
            .unwrap() = Some(field);
        pollster::block_on(editor.correction().wait_until_ready()).unwrap();
        editor.document.viewer.reset(Some(second));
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
        let photo = document.project.photo(id).unwrap();
        let field = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                document.fixture_area(photo.id),
                [2, 2],
                vec![DVec3::new(1.1, 0.9, 1.2); 4],
            )
            .unwrap(),
        );
        let settings = crate::flat_field::FlatFieldSettings::new(
            photo.source.file_name().unwrap(),
            field.clone(),
        );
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
        assert_eq!(corrected.neutral.source.correction(), Some(&field));
        corrected.neutral.source.set_correction(None);
        assert_eq!(
            first, corrected,
            "correction acts on source pixels, not on the inversion or layer controls"
        );
        let mut repeated = positive(&editor);
        assert!(repeated.neutral.source.correction().is_some());
        repeated.neutral.source.set_correction(None);
        assert_eq!(corrected, repeated);

        let mut digital = editor.document.capture();
        digital.project.input = InputSettings::Digital {};
        let digital = digital.image_recipe(id).unwrap();
        assert_eq!(digital.neutral.source, first.neutral.source);
        assert!(digital.neutral.source.correction().is_none());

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
        assert_eq!(captured.neutral.source.correction(), Some(&field));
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
            .photo(id)
            .unwrap()
            .clone();
        other.source = crate::project::Source::capture("offscreen.ARW".into());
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
        editor.document.fixture().project.add_photo(other).unwrap();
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
fn canvas_requests_and_scopes_capture_the_same_immutable_stack() {
    use crate::application::test_support::with_application;
    use std::time::Instant;

    let mut editor = super::super::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.9)));
    editor.document.view().set_source(false);
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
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
        .photo_mut(id)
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
                    app.read(|editor| editor.displayed_frame().map(|paint| paint.view().clone()))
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
        let request = app.read(|editor| editor.scope_request().unwrap());
        let captured = request.capture().clone();
        assert_eq!(request.target(), before.target());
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
            assert_eq!(
                editor.scope_request().unwrap().capture().recipe(),
                changed.recipe()
            );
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

        assert_eq!(request.capture().recipe(), accepted.recipe());
        let endpoint = crate::rendering::preview::PreviewEndpoint::Display(request.target());
        let late = pollster::block_on(request.resolve(&preview, endpoint)).unwrap();
        let evaluation = preview.evaluation();
        let job = evaluation.request_full(late).unwrap();
        let images = pollster::block_on(evaluation.request_images(preview.queue(), vec![job]))
            .expect("the held request must still render the earlier grade");
        assert_eq!(images.len(), 1);
        app.update(|editor| {
            editor.document.view().set_source(true);
            editor.document.view().set_source_exposure(2.);
            assert!(
                !editor.scope_request().unwrap().capture().is_inspection(),
                "before repaint, the last canvas request still describes the positive"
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
            assert!(editor.scope_request().unwrap().capture().is_inspection());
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
fn edits_do_not_mutate_a_held_proxy_frame() {
    with_painted_proxy(|editor, device, queue| {
        let published = editor.displayed_frame().unwrap().view().clone();
        let before = crate::preview_readback::frame_pixels(&device, &queue, &published);
        editor.set_test_photo_settings(|photo| photo.exposure += 0.4);
        assert_ne!(
            published.capture().recipe().unwrap().as_ref(),
            &editor.document.photograph().unwrap()
        );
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
            .photo(editor.document.view().id().unwrap())
            .unwrap();
        let info = document.capture_key(record.id).unwrap().info().clone();
        let mut tracked = Vec::new();
        let mut held = None;
        for i in 0..36 {
            let mut photo = record.clone();
            photo.source = crate::project::Source::capture(format!("fixture-{i}.ARW").into());
            let id = editor
                .document
                .fixture()
                .register_resolved(photo, info.clone())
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
        let published = editor.displayed_frame().unwrap().view().clone();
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

        editor.document.viewer.reset(id);
        assert!(editor.document.photograph().is_ok());
    });
}
