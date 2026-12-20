use super::*;
use crate::application::test_support::with_application;

mod departure;
mod import;
mod open;

#[test]
fn project_save_names_use_antitone_without_duplicating_legacy_suffixes() {
    assert_eq!(project_save_name(None), "Untitled.antitone");
    for (path, expected) in [
        ("/projects/grade.antitone", "grade.antitone"),
        ("/projects/grade.ANTITONE", "grade.ANTITONE"),
        ("/projects/grade.json", "grade.antitone"),
        ("/projects/grade.antitone.json", "grade.antitone"),
        ("/projects/grade.ANTITONE.JSON", "grade.ANTITONE"),
        ("/projects/照片.v2.json", "照片.v2.antitone"),
    ] {
        assert_eq!(
            project_save_name(Some(std::path::Path::new(path))),
            expected
        );
    }
}

#[test]
fn save_dialog_directory_uses_first_roll_member_then_saved_project() {
    let directory = tempfile::tempdir().unwrap();
    let mut editor = super::super::tests::fixture();
    super::super::tests::with_registered_photo(&mut editor);
    let mut document = Document::default();
    assert_eq!(project_save_directory(&document), None);
    for folder in ["first", "second"] {
        let mut source = editor.document.accepted().project.sources[0].clone();
        source.path = directory.path().join(folder).join("photo.ARW");
        document.register(source).unwrap();
    }
    assert_eq!(
        project_save_directory(&document),
        Some(directory.path().join("first"))
    );
    document.project.sources.reverse();
    assert_eq!(
        project_save_directory(&document),
        Some(directory.path().join("second"))
    );
    document.path = Some(directory.path().join("projects/roll.antitone"));
    assert_eq!(
        project_save_directory(&document),
        Some(directory.path().join("projects"))
    );
}

#[test]
fn raw_picker_offers_common_camera_formats_not_only_arw() {
    for extension in [
        "arw", "cr2", "cr3", "dng", "nef", "orf", "pef", "raf", "rw2", "srw",
    ] {
        assert!(RAW_EXTENSIONS.contains(&extension), "{extension}");
    }
    assert!(RAW_EXTENSIONS.windows(2).all(|pair| pair[0] < pair[1]));
    for extension in ["gpr", "jpg", "png", "tif", "tiff", "x3f"] {
        assert!(!RAW_EXTENSIONS.contains(&extension), "{extension}");
    }
}

#[test]
fn initial_paths_route_by_raw_extension_not_by_make() {
    for path in [
        "/scans/DSC04378.ARW",
        "/scans/IMG_0051.cr2",
        "/scans/Canon_EOS_R_RAW_ISO_100.CR3",
        "/scans/DSC_0977.nef",
        "/scans/P1000513.ORF",
        "/scans/P1010136.RW2",
        "/scans/patches.dng",
    ] {
        assert!(is_raw_path(std::path::Path::new(path)), "{path}");
    }
    for path in [
        "/projects/roll.antitone",
        "/projects/grade.json",
        "/scans/scan.tif",
        "/scans/no-extension",
    ] {
        assert!(!is_raw_path(std::path::Path::new(path)), "{path}");
    }
}

fn ui_frame(
    editor: &mut impl crate::editor::tests::UiFixture,
    context: &egui::Context,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    editor.before_frame();
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1100., 800.),
            )),
            events,
            ..Default::default()
        },
        |ui| {
            egui::CentralPanel::default().show(ui, |ui| editor.ui(ui));
        },
    );
    output.textures_delta.clear();
    editor.before_frame();
    output
        .shapes
        .into_iter()
        .filter_map(|shape| {
            if let egui::Shape::Text(text) = shape.shape {
                Some((
                    text.galley.job.text.clone(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                ))
            } else {
                None
            }
        })
        .collect()
}

fn click(
    editor: &mut impl crate::editor::tests::UiFixture,
    context: &egui::Context,
    point: egui::Pos2,
) {
    for pressed in [true, false] {
        ui_frame(
            editor,
            context,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
}

#[test]
fn cancel_preserves_the_document_and_discard_dispatches_the_guarded_transition() {
    let editor = fixture();
    let before = editor.document.accepted().project.clone();
    let context = egui::Context::default();
    with_application(editor, |app| {
        ui_frame(app, &context, vec![]);
        app.enter(|e, cx| e.guard_transition(Transition::New, cx));
        ui_frame(app, &context, vec![]);
        let modal = ui_frame(app, &context, vec![]);
        let cancel = modal
            .iter()
            .find(|(label, _)| label == "Cancel")
            .unwrap()
            .1
            .center();
        click(app, &context, cancel);
        app.read(|e| {
            assert!(!e.document.files.pending() && !e.document.write.pending());
            assert_eq!(e.document.accepted().project, before);
        });
        app.enter(|e, cx| e.guard_transition(Transition::New, cx));
        ui_frame(app, &context, vec![]);
        let modal = ui_frame(app, &context, vec![]);
        let discard = modal
            .iter()
            .find(|(label, _)| label == "Discard changes")
            .unwrap()
            .1
            .center();
        click(app, &context, discard);
        app.run_until(Duration::from_secs(15), |e| !e.document.files.pending());
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project,
                crate::project::Project::default()
            );
            assert!(!e.dialogs.is_open() && !e.document.dirty());
        });
    });
}

#[test]
fn save_transition_prompts_are_neutral_and_make_edit_loss_conditional_on_not_saving() {
    for (transition, explanation) in [
        (
            Transition::New,
            "Creating a new project without saving will discard unsaved edits in this project.",
        ),
        (
            Transition::Open(PathBuf::from("another.antitone.json")),
            "Opening another project without saving will discard unsaved edits in this project.",
        ),
        (
            Transition::Close,
            "Closing Antitone without saving will discard unsaved edits in this project.",
        ),
    ] {
        let editor = fixture();
        let context = egui::Context::default();
        with_application(editor, |app| {
            app.enter(|e, cx| e.guard_transition(transition, cx));
            ui_frame(app, &context, vec![]);
            let labels = ui_frame(app, &context, vec![]);
            assert!(
                labels
                    .iter()
                    .any(|(label, _)| label == "Save changes to this project?")
            );
            assert!(labels.iter().any(|(label, _)| label == explanation));
            assert!(
                !labels.iter().any(|(label, _)| matches!(
                    label.as_str(),
                    "Warning" | "Information" | "Error"
                ))
            );
        });
    }
}

#[test]
fn shortcut_save_is_available_during_text_input_and_saves_completed_values() {
    numeric_save(SaveInput::Shortcut);
}

#[test]
fn native_save_is_available_during_text_input_and_saves_completed_values() {
    numeric_save(SaveInput::NativeMenu);
}

#[test]
fn native_paste_and_numeric_completion_do_not_reserve_save_authority() {
    numeric_save(SaveInput::PasteThenSave);
}

#[test]
fn system_quit_is_available_during_text_input_and_protects_accepted_values() {
    numeric_save(SaveInput::PasteThenSystemQuit);
}

#[derive(Clone, Copy)]
enum SaveInput {
    Shortcut,
    NativeMenu,
    PasteThenSave,
    PasteThenSystemQuit,
}

fn numeric_save(route: SaveInput) {
    let mut editor = fixture();
    // Keep the numeric controls visible below the layer list in this event fixture.
    editor.scopes.visible = false;
    if !matches!(route, SaveInput::Shortcut) {
        host::App::native_menu_installed(&mut editor);
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("numeric.antitone");
    *editor.document.fixture() = editor
        .document
        .accepted()
        .save(&path, crate::project::Save::New)
        .unwrap();
    let id = editor.document.visit.current_source.unwrap();
    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
    for section in ["photo-white-balance", "photo-contrast", "photo-saturation"] {
        editor.preferences.sections.insert(section.into(), false);
    }
    let context = egui::Context::default();
    with_application(editor, |app| {
        for _ in 0..12 {
            ui_frame(app, &context, vec![]);
        }
        let shapes = ui_frame(app, &context, vec![]);
        let exposure = shapes
            .iter()
            .find(|(label, _)| label == "Exposure")
            .unwrap()
            .1;
        let number = shapes
            .iter()
            .filter(|(label, rect)| label.contains("0.00") && rect.min.y >= exposure.min.y)
            .min_by(|(_, a), (_, b)| a.min.y.total_cmp(&b.min.y))
            .unwrap_or_else(|| panic!("exposure value is not visible: {shapes:?}"))
            .1
            .center();
        click(app, &context, number);
        assert!(
            context.text_edit_focused(),
            "numeric field was not focused: {shapes:?}"
        );
        ui_frame(
            app,
            &context,
            vec![egui::Event::Text(
                if matches!(
                    route,
                    SaveInput::PasteThenSave | SaveInput::PasteThenSystemQuit
                ) {
                    "1.25"
                } else {
                    "7.123456789"
                }
                .into(),
            )],
        );
        assert_eq!(app.read(|e| e.photo_settings().exposure), 0.);
        use crate::platform::menu::Action;
        let events = app.update(|e| match route {
            SaveInput::NativeMenu => vec![],
            SaveInput::PasteThenSave => {
                for action in [Action::SelectAll, Action::Paste] {
                    host::App::menu_action(e, action);
                }
                host::App::menu_input(e, Some("7.123456789".into()))
            }
            SaveInput::PasteThenSystemQuit => {
                for action in [Action::SelectAll, Action::Paste] {
                    host::App::menu_action(e, action);
                }
                host::App::menu_input(e, Some("7.123456789".into()))
            }
            SaveInput::Shortcut => vec![],
        });
        ui_frame(app, &context, events);
        if !matches!(route, SaveInput::NativeMenu) {
            ui_frame(app, &context, vec![]);
        }
        app.read(|e| {
            assert!(
                !e.editing(),
                "private widget text holds no mutation authority"
            );
            assert!(e.application_menu_state().enabled(Action::Save));
            assert!(e.application_menu_state().enabled(Action::Quit));
            assert!(!e.document.files.pending() && !e.document.write.pending());
            assert!(!e.allow_close);
            assert_eq!(e.photo_settings().exposure, 0.);
        });
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .source(id)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade
                .exposure,
            0.
        );
        ui_frame(
            app,
            &context,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while app.read(Editor::editing) {
            assert!(
                std::time::Instant::now() < deadline,
                "numeric edit must finish"
            );
            ui_frame(app, &context, vec![]);
        }
        app.read(|e| assert_eq!(e.photo_settings().exposure, 7.123456789));
        let events = app.update(|e| match route {
            SaveInput::Shortcut => vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
            SaveInput::NativeMenu | SaveInput::PasteThenSave => {
                host::App::menu_action(e, Action::Save);
                vec![]
            }
            SaveInput::PasteThenSystemQuit => {
                host::App::request_quit(e);
                vec![]
            }
        });
        ui_frame(app, &context, events);
        if matches!(route, SaveInput::PasteThenSystemQuit) {
            app.read(|e| {
                assert!(e.document.files.closing());
                assert_eq!(host::App::quit_state(e), Some(host::QuitState::Pending));
                assert!(!e.allow_close);
            });
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            let save = loop {
                let shapes = ui_frame(app, &context, vec![]);
                if let Some((_, rect)) = shapes.iter().find(|(label, _)| label == "Save changes") {
                    break rect.center();
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "Save decision did not become visible: {shapes:?}"
                );
            };
            click(app, &context, save);
        }
        assert!(app.read(|e| e.interaction_blocked() && e.document.write.pending()));
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .source(id)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade
                .exposure,
            7.123456789
        );
        app.read(|e| {
            assert!(!e.dialogs.is_open() && !e.document.dirty(), "{}", e.status);
            assert_eq!(
                e.allow_close,
                matches!(route, SaveInput::PasteThenSystemQuit)
            );
        });
    });
}

#[test]
fn viewport_close_is_vetoed_until_the_dirty_document_decision() {
    let context = egui::Context::default();
    with_application(fixture(), |app| {
        ui_frame(app, &context, vec![]);
        for _ in 0..2 {
            app.pump();
            let mut input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100., 800.),
                )),
                ..Default::default()
            };
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .events
                .push(egui::ViewportEvent::Close);
            let mut output = context.run_ui(input, |ui| {
                egui::CentralPanel::default()
                    .show(ui, |ui| crate::editor::tests::paint_controller(app, ui));
            });
            output.textures_delta.clear();
            app.pump();
            assert!(
                output.viewport_output[&egui::ViewportId::ROOT]
                    .commands
                    .contains(&egui::ViewportCommand::CancelClose)
            );
            app.read(|editor| {
                assert!(editor.document.files.closing());
                assert!(!editor.allow_close);
                assert!(
                    !editor.document.write.pending() && editor.document.export.operation.is_none()
                );
            });
        }
    });
}

#[test]
fn export_cannot_replace_the_open_project_document() {
    let mut editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("project.antitone.json");
    *editor.document.fixture() = editor
        .document
        .accepted()
        .save(&path, crate::project::Save::New)
        .unwrap();
    let before = std::fs::read(&path).unwrap();
    editor.export(
        path.clone(),
        OutputFormat::Tiff(OutputTarget::Srgb),
        Overwrite::Confirmed,
        &UiContext::render_only(),
    );
    assert!(editor.document.export.operation.is_none());
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert!(!editor.interaction_blocked());
    assert_eq!(
        editor.dialogs.message().unwrap().title,
        FailureCase::Export.title()
    );
}

#[test]
fn document_and_export_decisions_ignore_outside_clicks_and_cancel_without_dispatch() {
    use super::super::ui::test_support::key;
    for decision in 0..3 {
        for cancel_key in [egui::Key::Escape, egui::Key::Enter] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("existing-file");
            std::fs::write(&path, b"unchanged destination").unwrap();
            let editor = fixture();
            let before = editor.document.accepted().project.clone();
            with_application(editor, |app| {
                app.enter(|editor, cx| match decision {
                    0 => editor.guard_transition(Transition::Close, cx),
                    1 => editor.save_destination_action(
                        Destination {
                            path: path.clone(),
                            policy: crate::project::Save::Replace,
                            confirm_replace: true,
                        },
                        Some(Transition::New),
                        cx,
                    ),
                    _ => editor.open_export_dialog(),
                });
                let context = egui::Context::default();
                ui_frame(app, &context, vec![]);
                ui_frame(app, &context, vec![]);
                click(app, &context, egui::pos2(30., 15.));
                app.read(|editor| {
                    assert!(
                        editor.document.files.pending() || editor.document.export.form.is_some()
                    );
                    assert!(
                        !editor.document.write.pending()
                            && editor.document.export.operation.is_none()
                    );
                });
                ui_frame(app, &context, key(cancel_key));
                app.read(|editor| {
                    assert!(
                        !editor.dialogs.is_open()
                            && !editor.document.files.pending()
                            && editor.document.export.form.is_none()
                    );
                    assert!(
                        !editor.document.write.pending()
                            && editor.document.export.operation.is_none()
                    );
                    assert!(!editor.allow_close && !editor.interaction_blocked());
                    assert_eq!(editor.document.accepted().project, before);
                });
                assert_eq!(std::fs::read(&path).unwrap(), b"unchanged destination");
            });
        }
    }
}

#[test]
fn save_decision_queues_the_snapshot_with_its_original_continuation() {
    let mut editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("project.antitone");
    *editor.document.fixture() = editor
        .document
        .accepted()
        .save(&path, crate::project::Save::New)
        .unwrap();
    let id = editor.document.visit.current_source.unwrap();
    editor.set_test_photo_settings(|photo| photo.exposure = 1.25);
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|e, cx| e.guard_transition(Transition::Close, cx));
        ui_frame(app, &context, vec![]);
        let labels = ui_frame(app, &context, vec![]);
        let point = labels
            .iter()
            .find(|(label, _)| label == "Save changes")
            .unwrap()
            .1
            .center();
        click(app, &context, point);
        app.read(|e| {
            assert!(!e.dialogs.is_open() && !e.allow_close);
            assert!(e.document.files.closing());
            assert!(e.document.write.pending());
        });
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .source(id)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade
                .exposure,
            1.25
        );
        app.read(|e| {
            assert!(e.allow_close && !e.document.dirty() && !e.dialogs.is_open());
            assert!(!e.document.files.pending());
        });
    });
}

#[test]
fn project_replace_decision_preserves_destination_snapshot_and_continuation() {
    let mut editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("existing.antitone");
    std::fs::write(&path, b"existing destination").unwrap();
    let id = editor.document.visit.current_source.unwrap();
    editor.set_test_photo_settings(|photo| photo.exposure = 1.25);
    let context = egui::Context::default();
    with_application(editor, |app| {
        app.enter(|e, cx| {
            e.save_destination_action(
                Destination {
                    path: path.clone(),
                    policy: crate::project::Save::Replace,
                    confirm_replace: true,
                },
                Some(Transition::New),
                cx,
            )
        });
        ui_frame(app, &context, vec![]);
        let labels = ui_frame(app, &context, vec![]);
        let point = labels
            .iter()
            .find(|(label, _)| label == "Replace project")
            .unwrap()
            .1
            .center();
        click(app, &context, point);
        app.read(|e| {
            assert!(!e.dialogs.is_open() && e.document.write.pending());
            assert!(e.document.files.pending());
        });
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .source(id)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade
                .exposure,
            1.25
        );
        app.read(|e| {
            assert_eq!(
                e.document.accepted().project,
                crate::project::Project::default()
            );
            assert!(!e.dialogs.is_open() && !e.document.files.pending());
        });
    });
}

#[test]
fn export_replace_decision_dispatches_the_staged_format_and_current_accepted_grade_once() {
    for format in [
        OutputFormat::Tiff(OutputTarget::Srgb),
        OutputFormat::Tiff(OutputTarget::DisplayP3),
        OutputFormat::Exr(ExrPrecision::Half),
        OutputFormat::Exr(ExrPrecision::Full),
    ] {
        let mut editor = super::super::tests::authored_fixture(&["patches.dng"]);
        editor.set_dmin(Some(DVec3::splat(0.8)));
        editor.set_test_photo_settings(|photo| photo.exposure = 1.25);
        editor
            .document
            .fixture()
            .project
            .input
            .film_baseline_mut()
            .unwrap()
            .exposure = -0.25;
        *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
            x: 20,
            y: 20,
            width: 100,
            height: 80,
        }));
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .join(if matches!(format, OutputFormat::Tiff(_)) {
                "patches.tif"
            } else {
                "patches.exr"
            });
        let reference = directory.path().join("reference-output");
        std::fs::write(&path, b"existing destination").unwrap();
        let expected = editor
            .export_input(reference.clone(), format, Overwrite::Refuse)
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(
            &expected.source,
            &editor
                .document
                .visit
                .source
                .ready
                .as_ref()
                .unwrap()
                .developed
        ));
        assert_eq!(
            expected.recipe.neutral.input.calibration().unwrap(),
            editor.calibration().unwrap()
        );
        assert_eq!(
            expected.recipe.baseline,
            editor.document.accepted().project.input.film_baseline()
        );
        assert_eq!(
            expected.recipe.grade.layers()[0].grade,
            editor.photo_settings()
        );
        assert_eq!(
            expected.recipe.composition.crop(),
            editor.photo_crop().unwrap()
        );
        let services = editor.output_services().unwrap();
        let mut draft = export::Draft::new(OutputTarget::Srgb, directory.path().to_owned());
        match format {
            OutputFormat::Tiff(target) => draft.target = target,
            OutputFormat::Exr(precision) => {
                draft.kind = export::Kind::Exr;
                draft.precision = precision;
            }
        }
        draft.collision = export::Collision::Replace;

        let before = editor.document.accepted().project.clone();
        let context = egui::Context::default();
        with_application(editor, |app| {
            app.enter(|e, cx| {
                let modal = export::Form::new(draft, &e.workspace_input);
                e.request_export_replacement(modal, cx);
            });
            ui_frame(app, &context, vec![]);
            let labels = ui_frame(app, &context, vec![]);
            let point = labels
                .iter()
                .find(|(label, _)| label == "Replace and export")
                .unwrap()
                .1
                .center();
            click(app, &context, point);
            app.read(|e| {
                assert!(e.document.export.form.is_none() && e.document.export.operation.is_some())
            });
            app.run_until(Duration::from_secs(30), |e| {
                e.document.export.operation.is_none()
            });
            app.read(|e| {
                assert!(
                    e.dialogs.is_open() && !e.interaction_blocked(),
                    "{}",
                    e.status
                );
                assert_eq!(e.document.accepted().project, before);
            });
            pollster::block_on(
                services.write(expected, crate::cancellation::Cancellation::default()),
            )
            .unwrap();
            match format {
                OutputFormat::Tiff(target) => {
                    use tiff::decoder::{Decoder, DecodingResult};
                    let mut actual = Decoder::new(std::fs::File::open(&path).unwrap()).unwrap();
                    let mut expected =
                        Decoder::new(std::fs::File::open(&reference).unwrap()).unwrap();
                    assert_eq!(actual.dimensions().unwrap(), (100, 80));
                    assert_eq!(
                        actual
                            .get_tag_u8_vec(tiff::tags::Tag::Unknown(34675))
                            .unwrap(),
                        crate::profiles::icc(target)
                    );
                    let (DecodingResult::U16(actual), DecodingResult::U16(expected)) =
                        (actual.read_image().unwrap(), expected.read_image().unwrap())
                    else {
                        panic!("RGB16 TIFF expected")
                    };
                    assert_eq!(actual, expected);
                }
                OutputFormat::Exr(precision) => {
                    let actual = exr::prelude::read_first_flat_layer_from_file(&path).unwrap();
                    let expected =
                        exr::prelude::read_first_flat_layer_from_file(&reference).unwrap();
                    assert_eq!(actual.layer_data.size, exr::math::Vec2(100, 80));
                    assert_eq!(
                        actual.layer_data.channel_data,
                        expected.layer_data.channel_data
                    );
                    for channel in &actual.layer_data.channel_data.list {
                        assert!(matches!(
                            (&channel.sample_data, precision),
                            (exr::image::FlatSamples::F16(_), ExrPrecision::Half)
                                | (exr::image::FlatSamples::F32(_), ExrPrecision::Full)
                        ));
                    }
                }
            }
            assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 2);
        });
    }
}

fn fixture() -> Editor {
    let mut editor = super::super::tests::with_document_services(Editor::state());
    editor
        .document
        .fixture()
        .register_with_development(
            Source {
                starting_ev: None,

                id: SourceId(0),
                path: "fixture.ARW".into(),

                adjustment_layers: Some(crate::project::AdjustmentLayers::with_default_global()),
                repairs: Default::default(),
                orientation: Some(Default::default()),
                crop: None,
            },
            [0, 0, 900, 600],
            [1.; 4],
        )
        .unwrap();
    editor.document.visit.current_source = Some(editor.document.accepted().project.sources[0].id);
    editor.set_dmin(Some(DVec3::new(0.2, 0.15, 0.1)));
    editor
}

#[test]
fn orientation_is_source_owned_and_restored_without_changing_grade_on_load() {
    let editor = fixture();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            let id = editor.document.visit.current_source.unwrap();
            editor.set_test_photo_settings(|photo| {
                *photo = GradeSettings {
                    tone: crate::grade::ToneSettings {
                        contrast: 0.4,
                        pivot: 0.25,
                        preserve_colour: 0.75,
                        ..Default::default()
                    },
                    saturation: crate::grade::SaturationSettings {
                        amount: 1.3,
                        vibrance: 0.25,
                    },
                    ..GradeSettings::default()
                }
            });
            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .flip_horizontal = true;
            editor
                .document
                .fixture()
                .project
                .input
                .scan_orientation_mut()
                .unwrap()
                .turn_clockwise();
            editor.photo_orientation_mut().turn_clockwise();
            editor.photo_orientation_mut().flip_vertical = true;
            *editor.photo_crop_mut() = Some(Crop::from_region(Rect {
                x: 30,
                y: 20,
                width: 401,
                height: 203,
            }));
            let crop = editor.photo_crop();
            let orientation = editor.photo_orientation();
            let grade = (
                editor.document.accepted().project.input.film_baseline(),
                editor.photo_settings(),
                editor.dmin(),
            );
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .source(id)
                    .unwrap()
                    .orientation,
                Some(orientation)
            );
            let mut other = editor
                .document
                .accepted()
                .project
                .source(id)
                .unwrap()
                .clone();
            other.path = "second.ARW".into();
            other.orientation = Some(Orientation::default());
            other.crop = None;
            let layers = other.adjustment_layers.as_mut().unwrap();
            layers
                .edit(layers.records()[0].id, |layer| {
                    layer.grade = GradeSettings {
                        tone: crate::grade::ToneSettings {
                            contrast: 1.6,
                            preserve_colour: 0.25,
                            ..Default::default()
                        },
                        saturation: crate::grade::SaturationSettings {
                            amount: 0.7,
                            vibrance: 0.75,
                        },
                        ..GradeSettings::default()
                    }
                })
                .unwrap();
            let other_photo = other.adjustment_layers.as_ref().unwrap().records()[0]
                .adjustment
                .grade;
            let other_id = editor.document.fixture().register(other).unwrap();
            editor.browse_photo(other_id, cx);
            assert_eq!(editor.document.visit.current_source, Some(other_id));
            assert_eq!(editor.photo_settings(), other_photo);
            editor.browse_photo(id, cx);
            assert_eq!(editor.document.visit.current_source, Some(id));
            assert_eq!(
                (
                    editor.document.accepted().project.input.film_baseline(),
                    editor.photo_settings(),
                    editor.dmin(),
                ),
                grade
            );
            let ungraded = editor
                .document
                .fixture()
                .register(Source::new("ungraded.ARW".into()))
                .unwrap();
            editor.browse_photo(ungraded, cx);
            assert_eq!(editor.photo_settings(), GradeSettings::default());
            assert_eq!(editor.photo_orientation(), Orientation::default());
            assert!(editor.photo_crop().is_none());
            editor.browse_photo(id, cx);
            assert_eq!(editor.photo_orientation(), orientation);
            assert_eq!(editor.photo_crop(), crop);
            assert_eq!(
                (
                    editor.document.accepted().project.input.film_baseline(),
                    editor.photo_settings(),
                    editor.dmin(),
                ),
                grade
            );
            assert!(editor.document.visit.source.pending());
        });
    });
}

#[test]
fn input_rejects_a_conflicting_photo_edit_without_retiring_it_or_changing_accepted_values() {
    let mut editor = fixture();
    editor.set_test_photo_settings(|photo| photo.exposure = 7.123456789012345);
    let before = editor.document.accepted().project.clone();
    let active = editor.visit_lifetime();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            let edit = editor.edit_photo("Active photo edit").unwrap();
            let owner = edit.preview();
            editor.request_input(crate::processing::InputSettings::Digital {}, cx);
            assert!(editor.document.editing.project_preview().same_edit(&owner));
            assert!(
                editor.editing(),
                "a rejected request must not cancel its conflicting owner"
            );
            assert!(!editor.document.write.pending());
            assert!(!editor.dialogs.is_open());
            assert_eq!(editor.document.accepted().project, before);
            assert!(active.upgrade().is_some());
            assert_eq!(editor.photo_settings().exposure, 7.123456789012345);
            assert!(editor.document.dirty());
            drop(edit);
            assert!(!editor.editing());
        });
    });
}

#[test]
fn save_failure_preserves_dirty_state_and_does_not_continue_transition() {
    let editor = fixture();
    let before = editor.document.accepted().project.clone();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("occupied.antitone");
    std::fs::write(&path, b"existing destination").unwrap();
    with_application(editor, |app| {
        app.enter(|e, cx| {
            e.save_project(
                path.clone(),
                crate::project::Save::New,
                Some(Transition::New),
                cx,
            )
        });
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        app.read(|e| {
            assert_eq!(e.document.accepted().project, before);
            assert!(e.document.dirty() && !e.interaction_blocked());
            assert!(e.document.files.pending());
            assert_eq!(
                e.dialogs.message().unwrap().title,
                FailureCase::Save.title()
            );
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"existing destination");
    });
}

#[test]
fn save_snapshot_flushes_current_photo_and_retains_other_source_settings() {
    let mut editor = fixture();
    let one = editor.document.visit.current_source.unwrap();
    let mut other = editor
        .document
        .accepted()
        .project
        .source(one)
        .unwrap()
        .clone();
    other.path = "unvisited.ARW".into();
    let two = editor.document.fixture().register(other).unwrap();
    editor.set_test_photo_settings(|photo| {
        *photo = GradeSettings {
            exposure: 7.123456789012345,
            tone: crate::grade::ToneSettings {
                contrast: 1.6,
                pivot: 0.25,
                preserve_colour: 0.75,
                ..Default::default()
            },
            saturation: crate::grade::SaturationSettings {
                amount: 1.3,
                vibrance: 0.25,
            },
            ..GradeSettings::default()
        }
    });
    editor
        .document
        .fixture()
        .project
        .input
        .film_baseline_mut()
        .unwrap()
        .exposure = -0.23456789012345678;
    let photo = editor.photo_settings();
    let roll = editor.document.accepted().project.input.film_baseline();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("snapshot.antitone");
    with_application(editor, |app| {
        app.enter(|e, cx| e.save_project(path.clone(), crate::project::Save::New, None, cx));
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        let snapshot = crate::project::Project::load(&path).unwrap();
        assert_eq!(
            snapshot
                .source(one)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade,
            photo
        );
        assert_eq!(
            snapshot
                .source(two)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade,
            GradeSettings::default()
        );
        assert_eq!(snapshot.input.film_baseline(), roll);
    });
}

#[test]
fn new_resets_development_and_replaces_the_previous_document() {
    let editor = fixture();
    let previous = editor.visit_lifetime();
    with_application(editor, |app| {
        app.enter(|e, _| e.new_project());
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        app.update(|e| {
            assert_eq!(
                e.document.accepted().project,
                crate::project::Project::default()
            );
            assert!(e.document.visit.current_source.is_none());
            assert!(!e.document.dirty());
            assert!(e.dmin().is_none());
            assert!(previous.upgrade().is_none());
        });
    });
}

#[test]
fn navigation_and_view_state_do_not_dirty_a_saved_document() {
    let editor = fixture();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            let second = editor
                .document
                .fixture()
                .register(Source::new("second.ARW".into()))
                .unwrap();
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("project.antitone.json");
            *editor.document.fixture() = editor
                .document
                .accepted()
                .save(&path, crate::project::Save::New)
                .unwrap();
            let before = editor.document.accepted().project.clone();
            editor.document.source = false;
            editor.document.visit.viewport.zoom = Some(2.);
            editor.set_test_pick_region(Some(Coverage::rectangle(Rect {
                x: 12,
                y: 12,
                width: 32,
                height: 32,
            })));
            let current = editor.document.visit.current_source.unwrap();
            let document = editor.document.accepted();
            let facts = document.photo_facts(document.project.source(current).unwrap());
            editor.browse_photo(second, cx);
            assert_eq!(editor.document.visit.current_source, Some(second));
            editor.browse_photo(current, cx);
            let selected = editor.document.visit.current_source.unwrap();
            assert_eq!(selected, current);
            let document = editor.document.accepted();
            assert!(Arc::ptr_eq(
                &facts,
                &document.photo_facts(document.project.source(selected).unwrap())
            ));
            assert_eq!(document.project, before);
            assert!(!editor.document.dirty());
        });
    });
}

#[test]
fn dirty_open_new_and_close_are_guarded_without_dispatching_or_allowing_close() {
    for transition in [
        Transition::New,
        Transition::Open("candidate.json".into()),
        Transition::Close,
    ] {
        with_application(fixture(), |app| {
            app.enter(|editor, cx| editor.guard_transition(transition.clone(), cx));
            app.pump();
            app.read(|editor| {
                assert!(editor.document.files.pending() && editor.dialogs.is_open());
                assert_eq!(
                    editor.document.files.closing(),
                    transition == Transition::Close
                );
                assert!(
                    !editor.document.write.pending() && editor.document.export.operation.is_none()
                );
                assert!(!editor.allow_close);
            });
        });
    }
}

#[test]
fn shortcut_save_captures_the_current_accepted_document_after_edit_commit() {
    let mut editor = fixture();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("project.antitone");
    *editor.document.fixture() = editor
        .document
        .accepted()
        .save(&path, crate::project::Save::New)
        .unwrap();
    let id = editor.document.visit.current_source.unwrap();
    let context = egui::Context::default();
    with_application(editor, |app| {
        ui_frame(app, &context, vec![]);
        app.update(|e| {
            let document = e.document.accepted();
            let record = &document
                .project
                .source(id)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0];
            assert_eq!(
                e.adjustment_layer_target(),
                super::super::adjustment_layers::Target::Layer(record.id)
            );
            let mut adjustment = record.adjustment;
            adjustment.grade.exposure = 7.123456789012345;
            e.photo_control(
                ui::ControlResponse {
                    active: true,
                    ..ui::ControlResponse::action(egui::Id::new("test-photo-field"), true)
                },
                move |v| *v = adjustment,
            );
            assert_eq!(e.photo_settings().exposure, adjustment.grade.exposure);
            assert_eq!(e.document.accepted().project, document.project);
            assert!(!e.file_command_available());
            e.photo_control(
                ui::ControlResponse::action(egui::Id::new("test-photo-field"), false),
                |_| unreachable!("release did not change the value"),
            );
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .source(id)
                    .unwrap()
                    .adjustment_layers
                    .as_ref()
                    .unwrap()
                    .records()[0]
                    .adjustment
                    .grade
                    .exposure,
                7.123456789012345
            );
            assert!(e.file_command_available());
        });
        ui_frame(
            app,
            &context,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }],
        );
        app.run_until(Duration::from_secs(15), |e| !e.document.write.pending());
        assert_eq!(
            crate::project::Project::load(&path)
                .unwrap()
                .source(id)
                .unwrap()
                .adjustment_layers
                .as_ref()
                .unwrap()
                .records()[0]
                .adjustment
                .grade,
            app.read(|e| e.photo_settings())
        );
    });
}
