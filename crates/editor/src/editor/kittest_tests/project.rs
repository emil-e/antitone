use super::workflow::{enter_numeric, wait_settled};
use super::*;

#[test]
fn project_controls_edit_the_shared_grade_without_retargeting_photo_controls() {
    workflow::calibrated_workflow(|mut harness, _, _directory| {
        harness.update(|editor| {
            editor.use_test_thumbnails(None);
        });
        set_layout(&mut harness, egui::vec2(1280., 1100.), 340.);
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        let picker = "Pick neutral for white balance";
        harness.get_by_label(picker);
        stage(&mut harness, "Project");
        for absent in [picker, "Add global", "Strength"] {
            assert!(harness.query_by_label(absent).is_none(), "{absent}");
        }
        let rows = [
            "Exposure",
            "Contrast",
            "Pivot",
            "Toe",
            "Shoulder",
            "Preserve",
            "Warmth",
            "Tint",
            "Saturation",
            "Vibrance",
            "Shadows",
            "Highlights",
        ];
        let positions = rows.map(|name| {
            harness
                .get_by_role_and_label(egui::accesskit::Role::SpinButton, name)
                .rect()
                .center()
                .y
        });
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "{positions:?}"
        );

        enter_numeric(&mut harness, "Exposure", "-0.25");
        enter_numeric(&mut harness, "Warmth", "0.2");
        enter_numeric(&mut harness, "Contrast", "1.25");
        enter_numeric(&mut harness, "Toe", "-0.24625");
        enter_numeric(&mut harness, "Shoulder", "0.12375");
        enter_numeric(&mut harness, "Preserve", "0.5");
        enter_numeric(&mut harness, "Saturation", "0.75");
        let graded = harness.read(|editor| {
            let project = &editor.document.accepted().project;
            assert_eq!(project.photos, before.photos);
            assert_eq!(project.input, before.input);
            assert_eq!(project.grade.exposure, -0.25);
            assert_eq!(project.grade.wb.warmth, 0.2);
            assert_eq!(project.grade.contrast.amount, 1.25);
            assert_eq!(project.grade.contrast.toe, -0.24625);
            assert_eq!(project.grade.contrast.shoulder, 0.12375);
            assert_eq!(project.grade.contrast.preserve_colour, 0.5);
            assert_eq!(project.grade.saturation.amount, 0.75);
            project.grade
        });
        wait_settled(&mut harness);
        wait_for(&mut harness, |editor| {
            editor
                .document
                .thumbnails
                .ready_count(&editor.document.accepted(), editor.preview_target())
                == before.photos.len()
        });
        harness.event(egui::Event::PointerGone);
        harness.step();
        save_capture(&harness.render().unwrap(), "project-grade");
        adjustment_layers::click(&mut harness, "Reset Tone");
        harness.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.grade,
                GradeSettings {
                    exposure: 0.,
                    contrast: Default::default(),
                    ..graded
                }
            );
        });
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.accepted().project.grade, graded));
        stage(&mut harness, "Photo");
        harness.get_by_label(picker);
        enter_numeric(&mut harness, "Contrast", "0.8");
        harness.read(|editor| {
            assert_eq!(editor.photo_settings().contrast.amount, 0.8);
            assert_eq!(editor.document.accepted().project.grade, graded);
        });
    });
}

#[test]
fn unsupported_project_open_requires_acknowledgement_without_discarding_edits() {
    let directory = tempfile::tempdir().unwrap();
    let current = directory.path().join("current.antitone");
    let unsupported = directory.path().join("unsupported.antitone");
    let mut project = crate::project::Project::default();
    let selected = project
        .add_photo(crate::project::Photo::from_capture(fixture("patches.dng")))
        .unwrap();
    project.save(&current, crate::project::Save::New).unwrap();
    let mut candidate = serde_json::to_value(crate::project::Project::default()).unwrap();
    candidate["schema"] = (crate::project::SCHEMA_VERSION + 1).into();
    std::fs::write(&unsupported, serde_json::to_vec(&candidate).unwrap()).unwrap();

    editor_harness(|mut harness, _| {
        open_project(&mut harness, current.clone());
        wait_opened_photo(&mut harness);
        stage(&mut harness, "Photo");
        enter_numeric(&mut harness, "Exposure", "0.5");
        let edited = harness.read(|editor| {
            assert_eq!(editor.photo_settings().exposure, 0.5);
            assert!(editor.document.dirty());
            editor.document.accepted().project.clone()
        });

        open_project(&mut harness, unsupported);
        harness.get_by_label("Discard changes").click();
        harness.step();
        wait_for(&mut harness, |editor| !editor.document.files.pending());
        assert!(harness.query_by_label("Could not open project").is_some());
        assert!(
            harness
                .query_by_label_contains("unsupported project schema")
                .is_some()
        );
        assert!(
            harness
                .query_by_label_contains("The current project and any unsaved edits are unchanged")
                .is_some()
        );
        assert!(
            harness
                .query_by_label_contains("unsupported.antitone")
                .is_none()
        );
        harness.get_by_label("Details").click();
        wait_dialog_layout(&mut harness);
        assert!(
            harness
                .query_by_label_contains("unsupported.antitone")
                .is_some()
        );

        harness.update(|editor| editor.status.set("An unrelated operation finished"));
        harness.step();
        assert!(harness.query_by_label("Could not open project").is_some());
        harness.read(|editor| {
            assert!(!editor.document_command_available());
            assert_eq!(editor.document.accepted().project, edited);
            assert_eq!(editor.document.accepted().path.as_ref(), Some(&current));
            assert!(editor.document.dirty());
        });
        if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
            save_capture(&harness.render().unwrap(), "unsupported-project-open");
        }
        harness.get_by_label("OK").click();
        wait_for(&mut harness, Editor::document_command_available);
        assert!(harness.query_by_label("Could not open project").is_none());
        harness.read(|editor| {
            assert!(editor.document_command_available());
            assert_eq!(editor.document.accepted().project, edited);
            assert_eq!(editor.document.accepted().path.as_ref(), Some(&current));
            assert_eq!(editor.document.view().id(), Some(selected));
            assert!(editor.document.dirty());
            assert!(
                editor
                    .history_label(crate::editor::history::Direction::Undo)
                    .is_some()
            );
        });
    });
}

#[test]
fn lossless_linear_dng_import_paints_a_developed_photo() {
    let file = crate::dng_fixture::Fixture::lossless_linear_rgb().write();
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            editor.document.fixture().project.input = crate::processing::InputSettings::Digital {}
        });
        harness.enter(|editor, cx| editor.add_raws(vec![file.path().to_path_buf()], cx));
        wait_opened_photo(&mut harness);
        let timing = harness.read(|editor| {
            let viewer = editor.document.view();
            assert!(viewer.loaded().is_some(), "{}", editor.status);
            Arc::new(SelectionTiming::new(viewer.id(), Instant::now()))
        });
        wait_settled(&mut harness);
        harness.update(|editor| editor.set_selection_timing(Some(timing.clone())));
        harness.step();
        harness.render().unwrap();
        assert!(timing.ready_was_painted());
    });
}

#[derive(Debug)]
struct DroppedPath(PathBuf);

impl egui::DroppedFile for DroppedPath {
    fn path(&self) -> &std::path::Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        panic!("a native drop supplies source paths, not in-memory copies")
    }
}

fn drop_paths(harness: &mut Harness<'_, Editor>, paths: impl IntoIterator<Item = PathBuf>) {
    harness.input_mut().dropped_files = paths
        .into_iter()
        .map(|path| Arc::new(DroppedPath(path)) as egui::DroppedFileHandle)
        .collect();
    harness.step();
}

#[test]
fn dropping_scans_on_welcome_adds_the_raw_paths_as_one_undoable_batch() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.DNG");
    let second = directory.path().join("second.dng");
    for path in [&first, &second] {
        std::fs::copy(fixture("patches.dng"), path).unwrap();
    }
    let sidecar = directory.path().join("second.xmp");
    std::fs::write(&sidecar, "not a scan").unwrap();
    editor_harness(|mut harness, _| {
        harness.update(|editor| {
            editor.show_startup_welcome();
            editor.file_picker.files =
                Some(Box::pin(async move { panic!("drop opened a picker") }));
        });
        harness.input_mut().hovered_files.push(egui::HoveredFile {
            path: Some(first.clone()),
            ..Default::default()
        });
        harness.step();
        harness.get_by_label("Drop to add scans");
        harness.read(|editor| {
            assert!(editor.welcome && editor.document.accepted().project.photos.is_empty());
            assert!(editor.document.importing.is_none());
        });

        harness.input_mut().hovered_files.clear();
        harness.step();
        assert!(harness.query_by_label("Drop to add scans").is_none());
        drop_paths(
            &mut harness,
            [first.clone(), sidecar, second.clone(), first.clone()],
        );
        harness.read(|editor| assert!(editor.document.importing.is_some()));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            let document = editor.document.accepted();
            let paths: Vec<_> = document
                .project
                .photo_ids()
                .map(|id| document.capture_path(id).unwrap())
                .collect();
            assert_eq!(paths, [first, second]);
            assert_eq!(
                editor.document.view().id(),
                document.project.photo_ids().next()
            );
            assert!(!editor.welcome);
            assert!(editor.document.dirty());
        });
        native_file_action(&mut harness, crate::platform::menu::Action::Undo);
        harness.read(|editor| {
            assert!(editor.document.accepted().project.photos.is_empty());
            assert!(!editor.document.dirty());
        });
    });
}

#[test]
fn dropped_scans_are_not_replayed_after_a_modal_and_non_raw_drops_do_not_import() {
    use crate::platform::menu::Action;

    editor_harness(|mut harness, _| {
        harness.update(|editor| host::App::menu_action(editor, Action::Settings));
        wait_dialog_layout(&mut harness);
        drop_paths(&mut harness, [fixture("patches.dng")]);
        harness.read(|editor| assert!(editor.document.importing.is_none()));
        native_file_action(&mut harness, Action::Close);
        harness.step();
        harness.read(|editor| {
            assert!(!editor.workspace_input.is_blocked());
            assert!(editor.document.importing.is_none());
            assert!(editor.document.accepted().project.photos.is_empty());
        });

        let directory = tempfile::tempdir().unwrap();
        let project_file = directory.path().join("roll.antitone");
        crate::project::Project::default()
            .save(&project_file, crate::project::Save::New)
            .unwrap();
        drop_paths(&mut harness, [project_file]);
        harness.read(|editor| {
            assert_eq!(editor.status.get(), "No RAW files were dropped");
            assert!(!editor.document.files.pending());
            assert!(editor.document.importing.is_none());
            assert!(editor.document.accepted().path.is_none());
            assert!(!editor.document.dirty());
        });
        harness.step();
        harness.get_by_label("No RAW files were dropped");

        let folder = directory.path().join("folder.dng");
        std::fs::create_dir(&folder).unwrap();
        drop_paths(&mut harness, [fixture("patches.dng"), folder]);
        wait_for(&mut harness, |editor| editor.dialogs.is_open());
        harness.get_by_label("Could not add photos");
        harness.read(|editor| {
            assert!(editor.document.accepted().project.photos.is_empty());
            assert!(!editor.document.dirty());
        });
    });
}

#[test]
fn a_drop_discards_unconfirmed_text_before_import_reserves_input() {
    editor_harness(|mut harness, _| {
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut harness);
        stage(&mut harness, "Photo");
        let role = egui::accesskit::Role::SpinButton;
        scroll_to_control(&mut harness, role, "Exposure");
        harness.get_by_role_and_label(role, "Exposure").click();
        harness.step();
        harness.event(egui::Event::Text("0.5".into()));
        harness.step();
        assert!(harness.ctx.text_edit_focused());
        harness.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.));

        drop_paths(&mut harness, [fixture("roll-0.dng")]);
        harness.read(|editor| {
            assert!(editor.document.importing.is_some());
            assert_eq!(editor.photo_settings().exposure, 0.);
        });
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().project.photos.len(), 2);
            assert_eq!(editor.photo_settings().exposure, 0.);
        });
    });
}

#[test]
fn a_drop_does_not_preempt_a_queued_native_quit() {
    editor_harness(|mut harness, _| {
        harness.update(host::App::request_quit);
        drop_paths(&mut harness, [fixture("patches.dng")]);
        harness.read(|editor| {
            assert!(editor.document.files.allow_close());
            assert!(editor.document.importing.is_none());
            assert!(editor.document.accepted().project.photos.is_empty());
        });
    });
}

#[test]
fn empty_viewer_add_scans_respects_modal_input_and_imports_the_first_photo() {
    editor_harness(|mut harness, _| {
        let role = egui::accesskit::Role::Button;
        let label = "Add Scans…";
        let click_viewer = |harness: &Harness<'_, Editor>| {
            let mut buttons: Vec<_> = harness.query_all_by_role_and_label(role, label).collect();
            assert_eq!(
                buttons.len(),
                2,
                "one button in the viewer and one in the filmstrip"
            );
            buttons.sort_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
            // The caption in the lower half is part of the button's hit target.
            let viewer = buttons[0].rect();
            let pos = viewer.center() + egui::vec2(0., viewer.height() * 0.24);
            harness.hover_at(pos);
            for pressed in [true, false] {
                harness.event(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
        };

        harness.try_run_realtime().unwrap();
        if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
            save_capture(&harness.render().unwrap(), "empty-viewer-add-scans");
        }

        let block = harness.update(|editor| {
            editor.file_picker.files = Some(Box::pin(async move { None }));
            editor.workspace_input.block()
        });
        harness.step();
        let disabled: Vec<_> = harness.query_all_by_role_and_label(role, label).collect();
        assert_eq!(disabled.len(), 2);
        for button in disabled {
            assert!(button.accesskit_node().is_disabled());
            button.click_accesskit();
        }
        harness.step();
        harness.read(|editor| assert!(editor.file_picker.files.is_some()));

        drop(block);
        harness.step();
        click_viewer(&harness);
        harness.step();
        harness.read(|editor| {
            assert!(editor.file_picker.files.is_none());
            assert!(editor.document.accepted().project.photos.is_empty());
            assert!(!editor.document.dirty());
        });

        wait_for(&mut harness, Editor::file_command_available);
        // A roll can become empty while still in Lightbox mode.
        let scan = fixture("patches.dng");
        harness.update(|editor| {
            editor.set_view_mode(viewer_ui::Mode::Lightbox);
            editor.file_picker.files = Some(Box::pin(async move { Some(vec![scan]) }));
        });
        harness.step();
        click_viewer(&harness);
        harness.step();
        harness.read(|editor| assert!(editor.file_picker.files.is_none()));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(editor.document.dirty());
            assert_eq!(editor.document.accepted().project.photos.len(), 1);
            assert!(editor.document.view().id().is_some());
        });
        assert_eq!(harness.query_all_by_role_and_label(role, label).count(), 1);
    });
}

#[test]
fn filmstrip_add_scans_keeps_the_active_photo_and_ignores_duplicates() {
    let directory = tempfile::tempdir().unwrap();
    let first = directory.path().join("first.dng");
    let added = directory.path().join("added.dng");
    for path in [&first, &added] {
        std::fs::copy(fixture("patches.dng"), path).unwrap();
    }
    editor_harness_with_thumbnails(true, |mut harness, _| {
        // Known chooser results enter the production Import workflow; no native picker is opened.
        harness.enter(|editor, cx| editor.add_raws(vec![first.clone()], cx));
        wait_opened_photo(&mut harness);
        harness.try_run_realtime().unwrap();
        let (selected, view, pixels) = harness.read(|editor| {
            (
                editor.document.view().id(),
                editor.visit_lifetime(),
                editor.document.view().loaded().unwrap(),
            )
        });
        let chosen = vec![first.clone(), added.clone(), added.clone()];
        harness.update(|editor| {
            editor.file_picker.files = Some(Box::pin(async move { Some(chosen) }))
        });
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Add Scans…")
            .click();
        harness.step();
        harness.read(|editor| assert!(editor.file_picker.files.is_none()));
        wait_for(&mut harness, |editor| {
            editor.document.accepted().project.photos.len() == 2
                && editor.document.importing.is_none()
        });
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().project.photos.len(), 2);
            assert_eq!(editor.document.view().id(), selected);
            assert!(view.is_live());
            assert!(Arc::ptr_eq(
                &editor.document.view().loaded().unwrap(),
                &pixels
            ));
        });
        assert_eq!(
            harness.get_by_label("first.dng").accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True)
        );
        assert_eq!(
            harness.get_by_label("added.dng").accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::False)
        );
        let accepted = harness.read(|editor| editor.document.accepted().project.clone());
        harness.enter(|editor, cx| editor.add_raws(vec![first, added], cx));
        wait_for(&mut harness, |editor| editor.document.importing.is_none());
        harness.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.step();
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.photos.len(),
                1,
                "duplicate-only import must not create an undo entry"
            );
            assert_eq!(editor.document.view().id(), selected);
        });
        assert!(harness.query_by_label("added.dng").is_none());
    });
}

fn working_pixel(harness: &Harness<'_, Editor>) -> DVec3 {
    let (path, input, roll, snapshot) = harness.read(|editor| {
        let document = editor.document.accepted();
        let id = editor.document.view().id().unwrap();
        (
            document.capture_path(id).unwrap(),
            document.project.input.clone(),
            document.project.input.film_baseline(),
            document.project.photo(id).unwrap().grade_snapshot(),
        )
    });
    let scan = LoadedCapture::open(&path).unwrap();
    let point = [
        scan.area().x + scan.area().width / 2,
        scan.area().y + scan.area().height / 2,
    ];
    let pixel = CameraReference::new(&scan, fixture_evaluation(), &fixture_gpu().1)
        .unwrap()
        .sample(point)
        .unwrap();
    crate::adjustment_layers::AdjustmentLayerPipeline::new(
        input,
        roll,
        snapshot,
        crate::source_recipe::SourceRecipe::from_pixels(&scan, None).scan_basis(),
    )
    .unwrap()
    .apply(pixel, point)
    .unwrap()
    .rgb
}

fn reset_shared_balance_component(harness: &mut Harness<'_, Editor>, label: &str, before: f64) {
    for click in [false, true] {
        // Gamma balance has the same axis labels. The fixture changes only photographic WB.
        let mut controls = harness
            .get_all_by_role_and_label(egui::accesskit::Role::SpinButton, label)
            .filter(|node| node.accesskit_node().numeric_value() == Some(before));
        let control = controls.next().expect("changed shared WB component");
        assert!(controls.next().is_none(), "only shared WB has this value");
        if click {
            control.click_secondary();
        } else {
            control.scroll_to_me();
        }
        drop(controls);
        harness.try_run_realtime().unwrap();
    }
    harness.get_by_label("Reset to default").click();
    harness.step();
}

#[test]
fn individual_film_white_balance_resets_do_not_change_interpretation() {
    tools::calibrated_harness(|mut harness| {
        harness.update(|editor| {
            editor
                .document
                .fixture()
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .wb = Balance {
                warmth: 0.2,
                tint: -0.15,
            };
        });
        let input = harness.read(|editor| editor.document.accepted().project.input.clone());
        set_layout(&mut harness, egui::vec2(800., 600.), 270.);
        stage(&mut harness, "Conversion");
        harness.get_by_label("White balance wheel").scroll_to_me();
        harness.try_run_realtime().unwrap();

        let wheel = harness.get_by_label("White balance wheel").rect();
        let rows = ["Warmth", "Tint"].map(|label| {
            use egui::accesskit::Role;
            let number = harness
                .get_all_by_role_and_label(Role::SpinButton, label)
                .map(|node| node.rect())
                .find(|rect| wheel.y_range().contains(rect.center().y))
                .expect("balance value beside wheel");
            let track = harness
                .get_all_by_role_and_label(Role::Slider, label)
                .map(|node| node.rect())
                .find(|rect| rect.y_range().contains(number.center().y))
                .expect("balance track on the same row as its value");
            assert!(track.right() <= number.left() && number.right() <= wheel.left());
            (track, number)
        });

        use egui::accesskit::Role;
        let gamma_track = harness.get_by_role_and_label(Role::Slider, "Gamma").rect();
        let gamma_value = harness
            .get_by_role_and_label(Role::SpinButton, "Gamma")
            .rect();
        for (track, number) in rows {
            assert_eq!(track.x_range(), gamma_track.x_range());
            assert!((number.right() - gamma_value.right()).abs() <= 1.);
        }

        reset_shared_balance_component(&mut harness, "Warmth", 0.2);
        harness.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                Balance {
                    warmth: 0.,
                    tint: -0.15
                }
            );
            assert_eq!(editor.input().interpretation(), input.interpretation());
        });
        reset_shared_balance_component(&mut harness, "Tint", -0.15);
        harness.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input.film_baseline().wb,
                Balance::default()
            );
            assert_eq!(editor.input().interpretation(), input.interpretation());
        });
    });
}

#[test]
fn interpretation_numeric_edits_accept_extreme_valid_processing_and_reject_invalid_controls() {
    tools::calibrated_harness(|mut harness| {
        harness.update(|editor| {
            {
                let crate::processing::InputSettings::Film {
                    interpretation:
                        crate::processing::FilmInterpretation::Negative { characteristic, .. },
                    ..
                } = &mut editor.document.fixture().project.input
                else {
                    panic!("calibrated negative fixture");
                };
                *characteristic = crate::processing::Characteristic {
                    gamma: characteristic.gamma,
                    toe: 2.5,
                    shoulder: 0.02,
                };
            }
            prepare_positive(editor).unwrap();
        });
        stage(&mut harness, "Conversion");
        // Exercise the control domain without imposing an independent Film WB limit.
        harness.update(|e| e.document.negative.toggle_gamma_pivot(&e.test_pass()));
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        enter_numeric(&mut harness, "Gamma", "0.1");
        harness.read(|editor| {
            assert_eq!(editor.input().gamma(), 0.1);
            assert_ne!(editor.document.accepted().project, before);
            assert_eq!(editor.document.accepted().project.input, editor.input());
        });
        let accepted = harness.read(|editor| editor.document.accepted().project.clone());
        enter_numeric(&mut harness, "Gamma", "0");
        harness.read(|editor| assert_eq!(editor.document.accepted().project, accepted));
        enter_numeric(&mut harness, "Gamma", "0.7");
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().project.input.gamma(), 0.7);
        });
    });
}

#[test]
fn project_widgets_save_precision_order_and_reject_invalid_project_metadata_atomically() {
    let directory = tempfile::tempdir().unwrap();
    let paths: Vec<_> = ["calibration.dng", "working.dng", "unvisited.dng"]
        .map(|name| {
            let path = directory.path().join(name);
            std::fs::copy(fixture("patches.dng"), &path).unwrap();
            path
        })
        .into();
    editor_harness_with_thumbnails(true, |mut harness, _| {
        harness.enter(|editor, cx| editor.add_raws(paths.clone(), cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            );
            let document = editor.document.accepted();
            assert!(document.project.input.is_negative());
            for source in &document.project.photos {
                let scan = LoadedCapture::open(&document.capture_path(source.id).unwrap()).unwrap();
                let recipe = document
                    .project
                    .image_recipe_for_capture(source.id, &scan, None)
                    .unwrap();
                assert_eq!(
                    recipe.neutral.processing_transform().unwrap().1.matrix(),
                    scan.info().transforms.unity
                );
            }
        });
        let scan = LoadedCapture::open(&paths[0]).unwrap();
        harness.update(|e| {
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
                    fixture_evaluation(),
                    &fixture_gpu().1,
                )
                .unwrap(),
            ));
            e.document.view().set_source(false);
        });
        let ids = harness.read(|editor| {
            editor
                .document
                .accepted()
                .project
                .photo_ids()
                .collect::<Vec<_>>()
        });
        harness.step();
        harness.get_by_label("working.dng").click();
        harness.step();
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| assert_eq!(editor.document.view().id(), Some(ids[1])));
        stage(&mut harness, "Photo");
        enter_numeric(&mut harness, "Exposure", "7.123456789012345");
        harness.read(|editor| assert_eq!(editor.photo_settings().exposure, 7.123456789012345));
        stage(&mut harness, "Conversion");
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Toe & shoulder")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Toe & shoulder")
            .click();
        harness.step();
        enter_numeric(&mut harness, "Toe", "2.789123456789");
        enter_numeric(&mut harness, "Shoulder", "0.003123456789");
        harness.read(|editor| {
            assert_eq!(editor.characteristic().toe, 2.789123456789);
            assert_eq!(editor.characteristic().shoulder, 0.003123456789);
        });
        // Supply a reordered roll to exercise photo-owned Save/Open behavior.
        harness.update(|e| {
            e.document.fixture().project.photos.swap(0, 1);
            let path = directory.path().join("film.antitone");
            let saved = e
                .document
                .accepted()
                .save(&path, crate::project::Save::New)
                .unwrap();
            e.document.install(saved);
        });
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .photo(ids[2])
                    .unwrap()
                    .adjustment_layers
                    .as_ref()
                    .unwrap()
                    .records()[0]
                    .adjustment
                    .grade,
                GradeSettings::default()
            )
        });
        stage(&mut harness, "Photo");
        enter_numeric(&mut harness, "Warmth", "0.1");
        harness.read(|editor| assert!(editor.document.dirty()));
        harness.update(crate::editor::tests::inspect_fixture_headers);
        let expected = harness
            .read(|editor| crate::editor::tests::project_for_save(&editor.document.capture()));
        let pixel = working_pixel(&harness);
        save_existing_project(&mut harness);
        native_file_action(&mut harness, crate::platform::menu::Action::New);
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| assert!(editor.document.accepted().project.photos.is_empty()));
        harness.read(|editor| assert!(editor.document.view().loaded().is_none()));
        harness.enter(|editor, cx| editor.add_raws(vec![paths[0].clone()], cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            let ready = editor.document.view().loaded().unwrap();
            assert!(ready.key().matches(&scan));
            let id = editor.document.view().id().unwrap();
            assert!(editor.document.accepted().exposure_slot(id).get().is_none());
        });
        let before_open = harness.read(|editor| editor.document.accepted().project.clone());
        open_project(&mut harness, directory.path().join("film.antitone"));
        harness.read(|editor| assert!(editor.document.files.pending()));
        harness.get_by_label("Cancel").click();
        harness.step();
        wait_for(&mut harness, |editor| !editor.document.files.pending());
        harness.read(|editor| assert_eq!(editor.document.accepted().project, before_open));
        open_project(&mut harness, directory.path().join("film.antitone"));
        harness.get_by_label("Discard changes").click();
        harness.step();
        wait_opened_photo(&mut harness);
        harness.read(|editor| assert_eq!(editor.document.accepted().project, expected));
        harness.read(|editor| assert!(!editor.document.dirty()));
        harness.read(|editor| assert_eq!(editor.document.view().id(), Some(ids[1])));
        harness.read(|editor| {
            let ready = editor.document.view().loaded().unwrap();
            assert_eq!(*ready.key().capture_info().unwrap(), scan.info());
            let document = editor.document.accepted();
            assert!(document.exposure_slot(ids[1]).get().is_none());
            let recipe = editor.document.view().photograph().unwrap();
            assert_eq!(
                recipe.neutral.processing_transform().unwrap().1.matrix(),
                scan.info().transforms.unity
            );
        });
        wait_settled(&mut harness);
        assert_eq!(working_pixel(&harness), pixel);
        stage(&mut harness, "Rendering");
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            select_target(&mut harness, target);
            wait_settled(&mut harness);
            let timing = harness.read(|editor| {
                Arc::new(SelectionTiming::new(
                    editor.document.view().id(),
                    Instant::now(),
                ))
            });
            harness.update(|editor| editor.set_selection_timing(Some(timing.clone())));
            harness.step();
            let png = harness.render().unwrap();
            assert!(timing.ready_was_painted());
            save_capture(
                &png,
                if target == OutputTarget::Srgb {
                    "project-film-srgb-offscreen"
                } else {
                    "project-film-p3-offscreen"
                },
            );
        }
        save_existing_project(&mut harness);
        let mut adjusted = harness.read(|editor| editor.document.accepted().project.clone());
        let gamma = adjusted.input.gamma();
        adjusted.set_characteristic(crate::processing::Characteristic {
            gamma,
            toe: 3.25,
            shoulder: 0.004,
        });
        let adjusted_path = directory.path().join("adjusted.antitone.json");
        adjusted
            .save(&adjusted_path, crate::project::Save::New)
            .unwrap();
        open_project(&mut harness, adjusted_path);
        wait_opened_photo(&mut harness);
        harness.read(|editor| assert_eq!(editor.document.accepted().project, adjusted));
        let adjusted_pixel = working_pixel(&harness);
        stage(&mut harness, "Photo");
        enter_numeric(&mut harness, "Tint", "-0.05");
        harness.read(|editor| adjusted = editor.document.accepted().project.clone());
        let adjusted_pixel_edited = working_pixel(&harness);
        assert_ne!(adjusted_pixel_edited, adjusted_pixel);
        save_existing_project(&mut harness);
        open_project(
            &mut harness,
            directory.path().join("adjusted.antitone.json"),
        );
        wait_opened_photo(&mut harness);
        harness.read(|editor| assert_eq!(editor.document.accepted().project, adjusted));
        harness.read(|editor| assert!(!editor.document.dirty()));
        wait_settled(&mut harness);
        assert_eq!(working_pixel(&harness), adjusted_pixel_edited);
        let selected = harness.read(|editor| editor.document.view().id());
        wait_for(&mut harness, |editor| {
            !editor.document.view().preview().preparing_proxy()
        });
        harness.read(|editor| editor.document.view().supply_camera_proxy());
        let ready = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .developed_proxy()
                .cloned()
                .unwrap()
        });
        let mut unsupported = serde_json::to_value(&adjusted).unwrap();
        unsupported["schema"] = serde_json::json!(u32::MAX);
        for (name, bytes) in [
            ("malformed", b"{".to_vec()),
            (
                "unsupported-schema",
                serde_json::to_vec(&unsupported).unwrap(),
            ),
        ] {
            let path = directory.path().join(format!("{name}.antitone"));
            std::fs::write(&path, bytes).unwrap();
            assert!(crate::project::Project::load(&path).is_err());
            open_project(&mut harness, path);
            assert!(harness.query_by_label("Could not open project").is_some());
            harness.get_by_label("OK").click();
            wait_for(&mut harness, Editor::document_command_available);
            harness.read(|editor| assert_eq!(editor.document.accepted().project, adjusted));
            harness.read(|editor| assert_eq!(editor.document.view().id(), selected));
            harness.read(|editor| {
                assert!(
                    editor
                        .document
                        .view()
                        .preview()
                        .developed_proxy()
                        .unwrap()
                        .same_source(&ready)
                )
            });
            harness.read(|editor| assert!(!editor.document.dirty()));
        }
        wait_for(&mut harness, |e| {
            e.document
                .thumbnails
                .ready_count(&e.document.accepted(), e.document.target())
                >= e.document.accepted().project.photos.len().min(16)
        });
        harness.read(|editor| assert_eq!(editor.document.accepted().project, adjusted));
        stage(&mut harness, "Photo");
        enter_numeric(&mut harness, "Exposure", "0.5");
        let dirty = harness.read(|editor| editor.document.accepted().project.clone());
        let saved_path = harness.read(|editor| editor.document.accepted().path.clone());
        let failed = directory.path().join("unwritable.antitone.json");
        std::fs::create_dir(&failed).unwrap();
        harness.update(|editor| editor.document.fixture().path = Some(failed));
        native_file_action(&mut harness, crate::platform::menu::Action::New);
        harness.try_run_realtime().unwrap();
        harness.read(|editor| assert!(editor.document.files.pending()));
        harness.read(|editor| assert!(editor.dialogs.message().is_none()));
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Save changes")
            .click();
        harness.step();
        wait_for(&mut harness, |editor| editor.dialogs.message().is_some());
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| assert_eq!(editor.document.accepted().project, dirty));
        harness.read(|editor| assert!(editor.document.dirty()));
        harness.read(|editor| assert!(editor.document.files.pending()));
        harness.read(|editor| assert!(editor.document.view().loaded().is_some()));
        harness.read(|editor| {
            assert_eq!(
                editor.dialogs.message().unwrap().title,
                FailureCase::Save.title()
            )
        });
        harness.get_by_label("OK").click();
        harness.step();
        wait_for(&mut harness, |editor| editor.dialogs.message().is_none());
        harness.read(|editor| assert!(editor.dialogs.is_open() && editor.document.files.pending()));
        harness.read(|editor| assert_eq!(editor.document.accepted().project, dirty));
        harness.get_by_label("Cancel").click();
        harness.step();
        wait_for(&mut harness, |editor| !editor.document.files.pending());
        harness.update(|editor| editor.document.fixture().path = saved_path);
        harness.read(|editor| assert!(!editor.document.files.pending()));
        harness.read(|editor| assert!(editor.preference_store.is_none()));
    });
}

fn type_gamma_without_committing(harness: &mut Harness<'_, Editor>) {
    let number = egui::accesskit::Role::SpinButton;
    scroll_to_control(harness, number, "Gamma");
    harness.get_by_role_and_label(number, "Gamma").click();
    harness.step();
    harness.event(egui::Event::Text("0.95".into()));
    harness.step();
    assert!(harness.ctx.text_edit_focused());
}

#[test]
fn switching_inspector_tabs_releases_the_outgoing_numeric_field() {
    editor_harness(|mut harness, _| {
        let original = harness.read(|editor| editor.document.accepted().project.clone());
        type_gamma_without_committing(&mut harness);

        stage(&mut harness, "Photo");
        assert!(!harness.ctx.text_edit_focused());
        harness.get_by_label("Layers");
        assert!(harness.query_by_label("Calibration").is_none());

        stage(&mut harness, "Conversion");
        harness.read(|editor| assert_eq!(editor.document.accepted().project, original));
        enter_numeric(&mut harness, "Gamma", "0.91");
        harness.read(|editor| assert_eq!(editor.input().gamma(), 0.91));
    });
}

#[test]
fn switching_to_digital_from_a_focused_film_control_can_be_cancelled_or_confirmed() {
    use egui::accesskit::Role;

    editor_harness(|mut harness, _| {
        enter_numeric(&mut harness, "Gamma", "0.91");
        harness.read(|editor| assert!(editor.input().has_stage_settings()));

        for (answer, stays_negative) in [("Cancel", true), ("Switch stage", false)] {
            type_gamma_without_committing(&mut harness);
            scroll_to_control(&mut harness, Role::RadioButton, "Digital");
            assert!(harness.ctx.text_edit_focused());
            harness
                .get_by_role_and_label(Role::RadioButton, "Digital")
                .click();
            harness.step();
            harness.read(|editor| {
                assert!(editor.dialogs.is_open());
                assert!(editor.input().is_negative());
            });
            wait_dialog_layout(&mut harness);

            harness.get_by_role_and_label(Role::Button, answer).click();
            harness.step();
            wait_for(&mut harness, |editor| {
                editor.document.input_change.is_none()
            });
            harness.read(|editor| assert_eq!(editor.input().is_negative(), stays_negative));
        }
        assert!(!harness.ctx.text_edit_focused());
        for film_control in ["Scan geometry", "Calibration", "White balance", "Exposure"] {
            assert!(
                harness.query_by_label(film_control).is_none(),
                "{film_control}"
            );
        }
        harness.get_by_role_and_label(Role::Button, "Crop & straighten");
    });
}

#[test]
fn stage_widgets_accept_unavailable_nonunity_photos_without_an_eligibility_gate() {
    switch_to_negative_after_file_removal(false);
}

#[test]
fn stage_widgets_keep_the_active_nonunity_capture_when_the_file_is_gone() {
    switch_to_negative_after_file_removal(true);
}

fn switch_to_negative_after_file_removal(keep_active: bool) {
    use egui::accesskit::{Role, Toggled};

    let raw = crate::raw_fixture::bayer_dng_with_as_shot([1800, 2200, 2800], [2, 1, 3]);
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("unavailable.dng");
    std::fs::copy(raw.path(), &path).unwrap();
    editor_harness(|mut harness, _| {
        stage(&mut harness, "Conversion");
        assert_eq!(
            harness
                .get_by_role_and_label(Role::RadioButton, "Film negative")
                .accesskit_node()
                .toggled(),
            Some(Toggled::True)
        );
        harness
            .get_by_role_and_label(Role::RadioButton, "Digital")
            .click();
        harness.step();
        harness.read(|editor| {
            assert_eq!(
                editor.document.accepted().project.input,
                crate::processing::InputSettings::Digital {}
            )
        });
        harness.step();
        assert_eq!(
            harness
                .get_by_role_and_label(Role::RadioButton, "Digital")
                .accesskit_node()
                .toggled(),
            Some(Toggled::True)
        );
        assert!(harness.query_by_label("Calibration").is_none());
        for label in ["Analyze roll…", analyze::MANUAL, "Auto-crop roll"] {
            assert!(
                harness
                    .query_by_role_and_label(Role::Button, label)
                    .is_none()
            );
        }
        assert!(harness.query_by_label("White balance").is_none());

        harness.enter(|editor, cx| editor.add_raws(vec![path.clone()], cx));
        wait_opened_photo(&mut harness);
        let (source, records, capture) = harness.read(|editor| {
            let ready = editor.document.view().loaded().unwrap();
            let balance = ready
                .inputs()
                .first()
                .raw()
                .header()
                .colour
                .capture_balance()
                .unwrap();
            assert!(
                (DVec3::from_array(balance) - DVec3::new(2., 1., 3.))
                    .abs()
                    .max_element()
                    < 1e-6
            );
            assert_ne!(
                ready.transforms().as_shot.unwrap(),
                ready.transforms().unity
            );
            (
                editor.document.view().id(),
                editor.document.accepted().project.photos.clone(),
                Arc::downgrade(ready.inputs().first()),
            )
        });
        std::fs::remove_file(&path).unwrap();
        harness.update(|editor| {
            editor.set_cache_limits(cache_limits::CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: 0,
            })
        });
        if !keep_active {
            // File removal alone cannot invalidate a live selection's capture.
            harness.enter(|editor, cx| {
                editor.navigate_roll(crate::editor::viewer::Navigation::Clear, cx)
            });
            wait_for(&mut harness, |_| capture.upgrade().is_none());
            harness.enter(|editor, cx| editor.browse_photo(source.unwrap(), cx));
            wait_opened_photo(&mut harness);
            harness.read(|editor| assert!(editor.document.view().loaded().is_none()));
        }
        stage(&mut harness, "Conversion");
        assert!(
            !harness
                .get_by_role_and_label(Role::RadioButton, "Film negative")
                .accesskit_node()
                .is_disabled(),
            "stage option unavailable: {:?}",
            harness.read(|e| (
                e.document.accepted().project.input.clone(),
                e.editing(),
                e.interaction_blocked(),
                e.has_hosted_tool(),
                e.dialogs.is_open(),
                e.document.write.pending(),
                e.status.get()
            ))
        );
        harness
            .get_by_role_and_label(Role::RadioButton, "Film negative")
            .click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.input_change.is_none() && !editor.document.view().loading()
        });
        harness.read(|editor| {
            assert!(editor.document.accepted().project.input.is_negative());
            assert_eq!(editor.document.accepted().project.photos, records);
            assert_eq!(editor.document.view().id(), source);
            if keep_active {
                let ready = editor.document.view().loaded().unwrap();
                assert!(Arc::ptr_eq(
                    &capture.upgrade().unwrap(),
                    ready.inputs().first()
                ));
            } else {
                assert!(editor.document.view().loaded().is_none());
            }
        });
        if keep_active {
            wait_settled(&mut harness);
            harness.read(|editor| assert!(editor.document.view().showing_source()));
            return;
        }
        harness.try_run_realtime().unwrap();
        assert!(harness.output().shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Text(text) if text.galley.job.text == "Photo unavailable"
        )));
        save_capture(
            &harness.render().unwrap(),
            "input-missing-photo-negative-offscreen",
        );
    });
}
