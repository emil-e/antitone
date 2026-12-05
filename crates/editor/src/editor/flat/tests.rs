use super::*;
use crate::application::test_support::with_application;

fn record(path: &str) -> Source {
    Source {
        capture_time: None,
        starting_ev: None,

        id: SourceId(0),
        path: path.into(),
        white_balance: Some(crate::project::RecordedWhiteBalance {
            mode: crate::project::DevelopmentWhiteBalance::Unity,
            gains: [1.; 4],
        }),

        adjustment_layers: Some(crate::project::AdjustmentLayers::with_global(
            Default::default(),
        )),
        repairs: Default::default(),
        orientation: Default::default(),
        crop: None,
    }
}

#[test]
fn document_replacement_retires_unpolled_correction_resources_without_a_late_error() {
    for replace in [false, true] {
        let mut editor = Editor::state();
        let id = editor.document.register(record("photo.ARW")).unwrap();

        let source = editor.document.project.source(id).unwrap();
        let map = Arc::new(
            crate::flat_field::FlatField::from_nodes(
                [12, 12, 800, 600],
                [2, 2],
                vec![DVec3::ONE; 4],
            )
            .unwrap(),
        );
        let settings = crate::flat_field::FlatFieldSettings::new(source.path.clone(), map);
        *editor.document.project.input.flat_field_mut().unwrap() = Some(settings);
        with_application(editor, |app| {
            app.enter(|editor, cx| {
                let _ = editor.correction();
                editor.document.correction.observe(cx);
                if replace {
                    editor.new_project();
                }
            });
            app.pump();
            app.read(|editor| {
                assert_eq!(
                    editor.correction().error().is_none(),
                    replace,
                    "the surviving owner reports missing GPU resources; a retired owner cannot"
                );
                assert!(!editor.correction().pending());
                assert!(editor.correction().prepared().is_none());
                assert_eq!(
                    editor.document.project.input.flat_field().is_none(),
                    replace
                );
                assert!(!editor.interaction_blocked() && editor.activities.view().is_none());
            });
        });
    }
}

#[test]
fn removed_reference_preview_does_not_reuse_a_deleted_record() {
    use crate::{
        project::DevelopmentWhiteBalance,
        source::{Priority, SourceLoader},
    };

    let file = crate::raw_fixture::bayer_dng_with_as_shot([350, 600, 450], [2, 1, 3]);
    let path = file.path().to_str().unwrap();
    let mut editor = Editor::state();
    let removed = editor.document.register(record(path)).unwrap();
    editor
        .document
        .project
        .remove_from_filmstrip(removed)
        .unwrap();
    assert!(editor.document.project.source(removed).is_err());
    let provider = SourceLoader::new().provider(None);
    let acquire = |editor: &Editor| {
        let request = editor.reference_preview_input(file.path().to_owned());
        assert!(request.source.development().is_none());
        pollster::block_on(
            request
                .source
                .source(provider.as_ref(), Priority::Foreground),
        )
        .unwrap();
        request.source.record().unwrap()
    };

    editor.document.project.input = crate::processing::InputSettings::Digital {};
    let digital = acquire(&editor);
    assert_eq!(digital.development.mode, DevelopmentWhiteBalance::AsShot);

    editor.document.project.input = crate::project::Project::default().input;
    let negative = acquire(&editor);
    assert_eq!(negative.development.mode, DevelopmentWhiteBalance::Unity);
    assert_eq!(negative.development.white_balance, crate::project::UNITY_WB);
    assert_ne!(
        digital.development.white_balance,
        negative.development.white_balance
    );
}

#[test]
fn correction_provenance_does_not_register_or_retain_photos() {
    let mut document = Document::default();
    let photo = document.register(record("photo.ARW")).unwrap();
    let sources = document.project.sources.clone();
    let map = Arc::new(
        crate::flat_field::FlatField::from_nodes([12, 12, 800, 600], [2, 2], vec![DVec3::ONE; 4])
            .unwrap(),
    );
    let settings = FlatFieldSettings::new("light.ARW", map);
    *document.project.input.flat_field_mut().unwrap() = Some(settings.clone());
    assert_eq!(document.project.sources, sources);
    assert_eq!(
        document.project.source_ids().collect::<Vec<_>>(),
        vec![photo]
    );
    document.project.remove_from_filmstrip(photo).unwrap();
    assert!(document.project.sources.is_empty());
    assert_eq!(document.project.input.flat_field(), Some(&settings));
}

#[test]
fn reference_rejection_and_cancel_preserve_document_and_working_context() {
    let mut editor = Editor::state();
    editor.document.source = false;
    editor.document.project.roll.exposure = 2.123456789;
    editor.set_dmin(Some(DVec3::splat(0.2)));
    let original = editor.document.state.project.clone();
    let roll = editor.document.project.roll;
    with_application(editor, |app| {
        app.enter(|e, cx| e.begin_flat_edit("light.ARW".into(), None, cx));
        assert!(
            app.read(|e| e.interaction_blocked() && e.document.flat_edit().unwrap().task.is_some())
        );
        app.run_until(Duration::from_secs(5), |e| !e.interaction_blocked());
        app.read(|e| {
            assert!(
                !e.document.source && e.test_pick().is_none() && e.document.flat_edit().is_none()
            );
            assert_eq!(e.document.state.project, original);
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::FlatReference.title()
            );
            assert_eq!(
                e.dialogs.message().unwrap().details,
                "Reference services unavailable"
            );
        });
        app.enter(|e, cx| {
            e.begin_flat_edit("other.ARW".into(), None, cx);
            assert!(!e.interaction_blocked() && e.document.flat_edit().is_none());
            assert_eq!(
                e.dialogs.message().unwrap().details,
                "Reference services unavailable"
            );
            e.dialogs.answer_for_test("OK");
            e.begin_flat_edit("other.ARW".into(), None, cx);
            assert!(e.interaction_blocked());
            e.end_tool();
            assert_eq!(e.document.project.roll, roll);
            assert_eq!(e.document.state.project, original);
            assert!(!e.document.source);
        });
        app.pump();
    });
}

#[test]
fn failed_map_acceptance_restores_transient_edit_without_accepting_document_changes() {
    let mut editor = crate::editor::tests::authored_fixture(&["illuminated-patches.dng"]);
    editor.document.source = false;
    let original = editor.document.state.project.clone();
    let undo = editor
        .history_label(crate::editor::history::Direction::Undo)
        .map(str::to_owned);
    let pixels = editor
        .document
        .visit
        .canvas
        .ready
        .as_ref()
        .unwrap()
        .developed
        .clone();
    let reference = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
        .join("tests/fixtures/raw/bare-light.dng");
    with_application(editor, |app| {
        app.enter(|e, cx| e.begin_flat_edit(reference, None, cx));
        app.run_until(Duration::from_secs(10), |e| !e.interaction_blocked());
        app.enter(|e, cx| {
            let area = e.document.visit.canvas.ready.as_ref().unwrap().area;
            e.set_test_pick_region(Some(Coverage::rectangle(Rect {
                x: area.x,
                y: area.y,
                width: 2,
                height: 2,
            })));
            e.apply_flat_edit(cx);
            assert!(e.document.flat_correction.is_some());
        });
        app.run_until(Duration::from_secs(10), |e| !e.interaction_blocked());
        app.read(|e| {
            assert!(e.document.flat_edit().is_none() && e.test_pick().is_none());
            assert_eq!(e.document.state.project, original);
            assert!(Arc::ptr_eq(
                &pixels,
                &e.document.visit.canvas.ready.as_ref().unwrap().developed
            ));
            assert!(!e.document.source);
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::FlatCorrection.title()
            );
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                undo.as_deref()
            );
        });
    });
}

#[test]
fn flat_support_uses_source_space_and_restores_rotated_composition_and_view() {
    let mut editor = Editor::state();
    super::super::tests::add_ready_fixture(&mut editor);
    editor.set_dmin(Some(DVec3::splat(0.2)));
    editor.set_dmax(Some(DVec3::splat(0.01)));
    editor.document.source = false;
    editor.document.project.orientation.turn_clockwise();
    editor.document.project.orientation.flip_horizontal = true;
    editor.photo_orientation_mut().turn_counterclockwise();
    editor.photo_orientation_mut().flip_vertical = true;
    *editor.photo_crop_mut() = Some(Crop {
        center: [400.25, 200.75],
        size: [300, 200],
        angle: 0.2,
    });
    editor.document.visit.canvas.viewport.zoom = Some(1.375);
    let composition = Composition::with_crop(
        editor.document.visit.canvas.ready.as_ref().unwrap().area,
        editor.document.project.orientation,
        editor.photo_orientation(),
        editor.photo_crop(),
    )
    .unwrap();
    let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(180., 120.));
    let layout = editor
        .document
        .visit
        .canvas
        .viewport
        .layout_composition(canvas, composition, 1.);
    editor
        .document
        .visit
        .canvas
        .viewport
        .pan(layout, 1., egui::vec2(24., -13.));
    editor.document.visit.canvas.last_layout = Some((
        editor
            .document
            .visit
            .canvas
            .viewport
            .layout_composition(canvas, composition, 1.),
        1.,
    ));
    let original = editor.document.state.project.clone();
    let viewport = editor.document.visit.canvas.viewport;
    let working_layout = editor.document.visit.canvas.last_layout;
    let ready = editor.document.visit.canvas.ready.as_ref().unwrap();
    let area = ready.area;
    let mut reference = ready.clone();
    reference.record.source.path = "light.ARW".into();
    reference.path = reference.record.source.path.clone();
    reference.file = thumbnails::FileKey::new(&reference.path);
    let region = Rect {
        x: 37,
        y: 26,
        width: 540,
        height: 320,
    };
    super::super::tests::paused_reference_fixture(&mut editor, reference, Some(region));
    let context = egui::Context::default();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            ..Default::default()
        },
        |ui| crate::editor::tests::paint_controller(&mut editor, ui),
    );
    output.textures_delta.clear();
    let layout = editor.canvas_frame.layout.unwrap().0;
    let layout_state = |saved: Option<(crate::viewport::CanvasLayout, f32)>| {
        saved.map(|(layout, ppp)| {
            (
                layout.composition,
                layout.canvas,
                layout.image,
                layout.scale,
                ppp,
            )
        })
    };
    assert_eq!(
        layout_state(editor.document.visit.canvas.last_layout),
        layout_state(working_layout)
    );
    assert_eq!(
        layout.composition,
        Composition::new(area, Orientation::default(), Orientation::default()).unwrap()
    );
    assert_eq!(
        layout.frame_bounds(editor.test_pick_region().unwrap()),
        (
            crate::geometry::FramePoint([25., 19.]),
            crate::geometry::FramePoint([565., 339.])
        )
    );
    assert_eq!(editor.document.state.project, original);
    editor.set_test_pick_region(Some(editor.photo_crop().unwrap().coverage().unwrap()));
    editor.apply_flat_edit(&UiContext::render_only());
    assert!(!editor.interaction_blocked());
    assert_eq!(editor.document.state.project, original);
    editor.set_test_pick_region(Some(Coverage::rectangle(region)));
    assert_eq!(
        editor.test_pick_region().unwrap().exact_rectangle(area),
        Some(region)
    );
    with_application(editor, |app| {
        app.enter(|e, cx| {
            e.dialogs.answer_for_test("OK");
            e.end_tool();
            assert_eq!(e.document.state.project, original);
            assert_eq!(
                e.photo_crop(),
                original
                    .source(e.document.visit.current_source.unwrap())
                    .unwrap()
                    .crop
            );
            assert_eq!(e.document.project.orientation, original.orientation);
            assert_eq!(e.document.visit.canvas.viewport, viewport);
            assert!(!e.document.source && e.document.flat_edit().is_none());
            assert_eq!(e.normal_canvas_composition(area), composition);
            assert!(
                e.canvas_frame.layout.is_none(),
                "retirement cannot leave reference navigation metadata"
            );
            e.begin_crop();
            let request = e.visit_lifetime();
            e.begin_flat_edit("another-light.ARW".into(), None, cx);
            assert!(request.upgrade().is_some());
            assert!(e.document.crop_edit().is_none() && e.document.flat_edit().is_some());
            e.finish_flat_edit();
        });
        app.pump();
    });
}

#[test]
fn authored_reference_worker_cancels_applies_and_restores_without_reference_reread() {
    pollster::block_on(async {
        let root = std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../.."))
            .join("tests/fixtures/raw");
        let instance = crate::gpu::instance();
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("authored correction worker test requires Metal");
        let (device, queue) = crate::gpu::submission::request_device(&adapter, &Default::default())
            .await
            .unwrap();
        let mut editor = Editor::new(&device, &queue);
        editor.document.thumbnails =
            (Thumbnails::default()).with_sources(editor.document.cache.clone());
        with_application(editor, |app| {
            app.enter(|e, cx| e.add_raws(vec![root.join("illuminated-patches.dng")], cx));
            app.run_until(Duration::from_secs(60), |e| {
                !e.interaction_blocked() && !e.document.visit.source.pending()
            });
            assert!(app.read(|e| e.document.visit.canvas.ready.is_some()));
            let selected = app.read(|e| e.document.visit.current_source);
            let scan = DevelopedSource::open(&root.join("illuminated-patches.dng"), None).unwrap();
            let (rgb, original, selected_layer) = app.update(|e| {
                e.set_dmin(Some(
                    crate::sampling::camera::reference(
                        &scan,
                        None,
                        Rect {
                            x: 16,
                            y: 16,
                            width: 32,
                            height: 32,
                        },
                    )
                    .unwrap(),
                ));
                e.set_dmax(Some(
                    crate::sampling::camera::reference(
                        &scan,
                        None,
                        Rect {
                            x: 80,
                            y: 16,
                            width: 32,
                            height: 32,
                        },
                    )
                    .unwrap(),
                ));
                let mut layers =
                    crate::project::AdjustmentLayers::with_global(AdjustmentLayerSettings {
                        exposure: 0.7,
                        ..AdjustmentLayerSettings::default()
                    });
                let selected_layer = layers.layers[0].id;
                layers
                    .add(
                        "Finishing".into(),
                        crate::adjustment_layers::AdjustmentLayer::global(
                            AdjustmentLayerSettings {
                                exposure: -0.4,
                                contrast: 0.8,
                                ..AdjustmentLayerSettings::default()
                            },
                        ),
                    )
                    .unwrap();
                e.document
                    .state
                    .project
                    .source_mut(e.document.visit.current_source.unwrap())
                    .unwrap()
                    .adjustment_layers = Some(layers);
                e.select_adjustment_layer(adjustment_layers::Target::Layer(selected_layer));
                (
                    (e.dmin(), e.dmax()),
                    e.document.state.project.clone(),
                    selected_layer,
                )
            });
            app.enter(|e, cx| {
                e.begin_flat_edit(root.join("bare-light.dng"), None, cx);
                assert_eq!(
                    e.adjustment_layer_target(),
                    adjustment_layers::Target::Layer(selected_layer)
                );
                assert_eq!(e.document.state.project, original);
            });
            app.run_until(Duration::from_secs(60), |e| !e.interaction_blocked());
            app.update(|e| {
                assert_eq!(e.document.state.project, original);
                assert!(e.current_tool().unwrap().is::<FlatTool>());
                assert!(e.test_pick_region().is_some());
                e.end_tool();
                assert_eq!(e.document.state.project, original);
                assert_eq!(e.document.visit.current_source, selected);
                assert_eq!(
                    e.adjustment_layer_target(),
                    adjustment_layers::Target::Layer(selected_layer)
                );
            });
            app.enter(|e, cx| e.begin_flat_edit(root.join("bare-light.dng"), None, cx));
            app.run_until(Duration::from_secs(60), |e| !e.interaction_blocked());
            app.enter(|e, cx| e.apply_flat_edit(cx));
            app.run_until(Duration::from_secs(60), |e| !e.interaction_blocked());
            let settings = app.read(|e| {
                assert!(e.correction().prepared().is_some(), "{}", e.status);
                assert_eq!(
                    e.adjustment_layer_target(),
                    adjustment_layers::Target::Layer(selected_layer)
                );
                assert_eq!(
                    e.document
                        .state
                        .project
                        .source(selected.unwrap())
                        .unwrap()
                        .adjustment_layers,
                    original
                        .source(selected.unwrap())
                        .unwrap()
                        .adjustment_layers
                );
                assert_eq!(
                    e.document.state.project.source_ids().collect::<Vec<_>>(),
                    original.source_ids().collect::<Vec<_>>()
                );
                assert_eq!((e.dmin(), e.dmax()), rgb);
                assert_eq!(e.document.visit.current_source, selected);
                let settings = e
                    .document
                    .state
                    .project
                    .input
                    .flat_field()
                    .cloned()
                    .unwrap();
                assert_eq!(e.document.project.sources.len(), original.sources.len());
                assert_eq!(settings.reference_name, "bare-light.dng");
                settings
            });
            let directory = tempfile::tempdir().unwrap();
            let accepted = app.read(|e| e.document.state.project.clone());
            let persisted =
                app.read(|e| crate::editor::tests::project_for_save(&e.document.capture()));
            app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
            app.run_until(Duration::from_secs(60), |e| !e.interaction_blocked());
            app.read(|e| {
                assert_eq!(e.document.state.project, original, "{}", e.status);
                assert!(e.correction().prepared().is_none());
            });
            app.enter(|e, cx| e.restore_history(history::Direction::Redo, cx));
            let correction_observer = app.access();
            app.run_until(Duration::from_secs(60), |e| {
                let _ = e.correction();
                e.document.correction.observe(&correction_observer);
                !e.interaction_blocked() && !e.correction().pending()
            });
            app.read(|e| {
                assert_eq!(e.document.state.project, accepted, "{}", e.status);
                assert_eq!(
                    e.correction().prepared().unwrap().gpu.field().clone(),
                    settings.map
                );
            });
            app.enter(|e, cx| e.begin_flat_edit(directory.path().join("missing.dng"), None, cx));
            assert!(app.read(
                |e| e.interaction_blocked() && e.document.flat_edit().unwrap().task.is_some()
            ));
            app.run_until(Duration::from_secs(60), |e| !e.interaction_blocked());
            app.read(|e| {
                assert!(e.status.contains("open"), "{}", e.status);
                assert!(e.document.flat_edit().is_none() && e.test_pick().is_none());
                assert_eq!(e.document.state.project, accepted);
                assert_eq!(e.document.visit.current_source, selected);
                assert!(e.document.visit.canvas.ready.is_some());
            });
            let path = directory.path().join("authored-correction.antitone.json");
            app.enter(|e, cx| e.save_project(path.clone(), crate::project::Save::New, None, cx));
            app.run_until(Duration::from_secs(60), |e| !e.interaction_blocked());
            assert!(!app.read(|e| e.document.dirty()));
            app.enter(|e, cx| e.open_project(path, cx));
            app.run_until(Duration::from_secs(60), |e| {
                if !e.document.files.opening() {
                    let _ = e.correction();
                    e.document.correction.observe(&correction_observer);
                }
                !e.document.files.opening()
                    && !e.correction().pending()
                    && !e.document.visit.source.pending()
            });
            app.read(|e| {
                assert_eq!(e.document.state.project, persisted);
                assert_eq!(
                    e.correction().prepared().unwrap().gpu.field().clone(),
                    settings.map
                );
            });
            let mut missing = accepted;
            missing
                .input
                .flat_field_mut()
                .unwrap()
                .as_mut()
                .unwrap()
                .reference_name = "unavailable.dng".into();
            let path = directory.path().join("missing-reference.antitone.json");
            missing.save(&path, crate::project::Save::New).unwrap();
            app.enter(|e, cx| e.open_project(path, cx));
            app.run_until(Duration::from_secs(60), |e| {
                if !e.document.files.opening() {
                    let _ = e.correction();
                    e.document.correction.observe(&correction_observer);
                }
                !e.document.files.opening()
                    && !e.correction().pending()
                    && !e.document.visit.source.pending()
            });
            app.read(|e| {
                assert_eq!(e.document.state.project, missing);
                assert_eq!(
                    e.correction().prepared().unwrap().gpu.field().clone(),
                    settings.map
                );
                assert!(e.document.visit.canvas.ready.is_some(), "{}", e.status);
            });
        });
    });
}
