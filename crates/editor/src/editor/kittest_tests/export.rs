use super::*;
use crate::platform::menu::Action;

fn fixture_editor(test: impl FnOnce(Harness<'_, Editor>, tempfile::TempDir)) {
    let directory = tempfile::tempdir().unwrap();
    editor_harness(|mut harness, _| {
        harness.try_run_realtime().unwrap();
        harness.enter(|editor, cx| {
            editor.add_raws(vec![fixture("patches.dng"), fixture("roll-0.dng")], cx)
        });
        wait_opened_photo(&mut harness);
        harness.update(|editor| {
            editor.set_dmin(Some(DVec3::splat(0.8)));
            editor.document.set_target(OutputTarget::DisplayP3);
            *editor.photo_crop_mut() = Some(Crop {
                center: [120., 100.],
                size: [16, 16],
                angle: 0.,
            });

            for id in editor
                .document
                .accepted()
                .project
                .source_ids()
                .collect::<Vec<_>>()
            {
                editor
                    .document
                    .fixture()
                    .project
                    .source_mut(id)
                    .unwrap()
                    .crop = editor.photo_crop();
            }
            let (store, _) = preferences::Store::open(
                directory.path().join("preferences.json"),
                editor.cache_limits(),
            )
            .unwrap();
            editor.preference_store = Some(store);
            editor.preferences.export_folder = Some(directory.path().to_owned());
        });
        test(harness, directory);
    });
}

fn open(harness: &mut Harness<'_, Editor>) {
    harness.update(|editor| host::App::menu_action(editor, Action::Export));
    harness.step();
    harness.try_run_realtime().unwrap();
}

fn choose(harness: &mut Harness<'_, Editor>, name: &str, value: &str) {
    harness
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, name)
        .click();
    harness.step();
    harness.try_run_realtime().unwrap();
    harness.get_by_label(value).click();
    harness.step();
    harness.try_run_realtime().unwrap();
}

#[test]
fn folder_picker_owns_escape_and_only_a_selection_changes_the_export_draft() {
    fixture_editor(|mut harness, directory| {
        open(&mut harness);
        let chosen = directory.path().join("prints");
        std::fs::create_dir(&chosen).unwrap();
        for destination in [None, Some(chosen)] {
            let (send, receive) = futures_channel::oneshot::channel();
            harness.update(|editor| {
                editor.file_picker.folder = Some(Box::pin(async { receive.await.unwrap() }));
            });
            harness.get_by_label("Choose…").click();
            harness.step();
            harness.key_press(egui::Key::Escape);
            harness.step();
            harness.read(|editor| {
                assert!(editor.file_picker.folder.is_none());
                let form = editor.document.export.form.as_ref().unwrap();
                assert_eq!(form.draft.folder, directory.path());
                assert!(editor.workspace_input.is_blocked());
            });
            let expected = destination
                .clone()
                .unwrap_or_else(|| directory.path().to_owned());
            send.send(destination).unwrap();
            harness.step();
            harness.try_run_realtime().unwrap();
            harness.read(|editor| {
                let form = editor.document.export.form.as_ref().unwrap();
                assert_eq!(form.draft.folder, expected);
                assert_eq!(
                    editor.preferences.export_folder.as_deref(),
                    Some(directory.path())
                );
            });
        }
        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| assert!(editor.file_command_available()));
    });
}

#[test]
fn export_blocks_photo_navigation_until_the_form_is_dismissed() {
    fixture_editor(|mut harness, _| {
        let active = harness.read(|editor| editor.document.view().id());
        open(&mut harness);
        harness.key_press(egui::Key::ArrowRight);
        harness.step();
        harness.read(|editor| {
            assert_eq!(editor.document.view().id(), active);
            assert!(editor.document.export.form.is_some());
        });

        harness.get_by_label("Cancel").click();
        harness.step();
        harness.try_run_realtime().unwrap();
        harness.read(|editor| assert!(!editor.workspace_input.is_blocked()));
        harness.key_press(egui::Key::ArrowRight);
        harness.step();
        harness.read(|editor| {
            assert!(editor.document.export.form.is_none());
            assert_ne!(editor.document.view().id(), active);
        });
    });
}

#[test]
fn dialog_preserves_project_state_and_exports_all_with_its_own_target() {
    fixture_editor(|mut harness, directory| {
        let accepted = harness.read(|editor| editor.document.accepted().project.clone());
        let active = harness.read(|editor| editor.document.view().id());
        open(&mut harness);
        harness.read(|editor| {
            assert!(!editor.application_menu_state().enabled(Action::New));
            assert_eq!(
                editor.document.export.form.as_ref().unwrap().draft.target,
                OutputTarget::DisplayP3
            );
        });
        choose(&mut harness, "Format", "EXR");
        assert!(
            harness
                .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Target")
                .accesskit_node()
                .is_disabled()
        );
        choose(&mut harness, "Precision", "Full float · 32-bit");
        let png = harness.render().unwrap();
        save_capture(&png, "export-dialog-exr-offscreen");
        choose(&mut harness, "Format", "TIFF");
        harness.read(|editor| {
            assert_eq!(
                editor.document.export.form.as_ref().unwrap().draft.target,
                OutputTarget::DisplayP3
            )
        });
        choose(&mut harness, "Target", "sRGB");
        harness.get_by_label("All photos (2)").click();
        harness.step();
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(editor.document.target(), OutputTarget::DisplayP3);
        });
        let png = harness.render().unwrap();
        save_capture(&png, "export-dialog-tiff-offscreen");
        harness.get_by_label("Export 2 photos").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.export.operation.is_none()
        });
        harness.read(|editor| {
            assert_eq!(
                editor.document.export.summary.as_ref().unwrap().exported(),
                2,
                "{}",
                editor.status
            );
            assert_eq!(editor.document.accepted().project, accepted);
            assert_eq!(editor.document.view().id(), active);
            assert_eq!(editor.document.target(), OutputTarget::DisplayP3);
        });
        for name in ["patches.tif", "roll-0.tif"] {
            let mut decoder = tiff::decoder::Decoder::new(
                std::fs::File::open(directory.path().join(name)).unwrap(),
            )
            .unwrap();
            assert_eq!(decoder.dimensions().unwrap(), (16, 16));
            assert_eq!(
                decoder
                    .get_tag_u8_vec(tiff::tags::Tag::Unknown(34675))
                    .unwrap(),
                crate::profiles::icc(OutputTarget::Srgb)
            );
        }
        if cfg!(target_os = "macos") {
            assert!(
                !harness
                    .get_by_label("Show in Finder")
                    .accesskit_node()
                    .is_disabled()
            );
        } else {
            assert!(harness.query_by_label("Show in Finder").is_none());
        }
        harness.get_by_label("Done").click();
        harness.step();
        open(&mut harness);
        harness.read(|editor| {
            let draft = &editor.document.export.form.as_ref().unwrap().draft;
            assert_eq!(draft.target, OutputTarget::DisplayP3);
            assert_eq!(draft.folder, directory.path());
        });
        harness.key_press(egui::Key::Escape);
        harness.try_run_realtime().unwrap();
        harness.read(|editor| assert!(editor.document.export.form.is_none()));
        let restored = preferences::Store::open(
            directory.path().join("preferences.json"),
            harness.read(Editor::cache_limits),
        )
        .unwrap()
        .1;
        assert_eq!(restored.export_folder.as_deref(), Some(directory.path()));
    });
}

#[test]
fn hdr_tiff_uses_the_project_peak_even_when_the_preview_is_sdr() {
    fixture_editor(|mut harness, directory| {
        let target = OutputTarget::Rec2020_2000;
        harness.update(|editor| {
            editor.document.set_target(target);
            crate::platform::host::App::preview_changed(
                editor,
                OutputTarget::DisplayP3,
                glam::DMat3::IDENTITY,
            );
        });
        let accepted = harness.read(|editor| {
            assert_eq!(editor.preview_target(), OutputTarget::DisplayP3);
            editor.document.accepted().project.clone()
        });
        open(&mut harness);
        let role = egui::accesskit::Role::ComboBox;
        let target_value =
            |h: &Harness<'_, Editor>| h.get_by_role_and_label(role, "Target").value();
        assert_eq!(
            target_value(&harness).as_deref(),
            Some("Rec.2020 PQ · 2000 nit")
        );
        choose(&mut harness, "Format", "JPEG");
        assert_eq!(
            harness
                .get_by_role_and_label(role, "Format")
                .value()
                .as_deref(),
            Some("JPEG")
        );
        assert_eq!(target_value(&harness).as_deref(), Some("Display P3"));
        choose(&mut harness, "Format", "TIFF");
        assert_eq!(
            target_value(&harness).as_deref(),
            Some("Rec.2020 PQ · 2000 nit")
        );

        harness.get_by_label("Export 1 photo").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.export.summary.is_some() && editor.document.export.operation.is_none()
        });
        harness.read(|editor| {
            assert_eq!(
                editor.document.export.summary.as_ref().unwrap().exported(),
                1,
                "{}",
                editor.status
            );
            assert_eq!(editor.document.accepted().project, accepted);
        });
        let file = std::fs::File::open(directory.path().join("patches.tif")).unwrap();
        let mut decoder = tiff::decoder::Decoder::new(file).unwrap();
        assert_eq!(
            decoder
                .get_tag_u8_vec(tiff::tags::Tag::Unknown(34675))
                .unwrap(),
            crate::profiles::icc(target)
        );
    });
}

#[test]
fn jpeg_dialog_exposes_quality_and_exports_the_chosen_display_target() {
    use image::{ImageDecoder, codecs::jpeg::JpegDecoder};
    use std::{fs::File, io::BufReader};

    fixture_editor(|mut harness, directory| {
        let accepted = harness.read(|editor| editor.document.accepted().project.clone());
        open(&mut harness);
        choose(&mut harness, "Format", "JPEG");
        choose(&mut harness, "Target", "sRGB");

        let quality = harness.get_by_role_and_label(egui::accesskit::Role::Slider, "Quality");
        quality.focus();
        harness.step();
        harness.key_press(egui::Key::ArrowLeft);
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            let draft = &editor.document.export.form.as_ref().unwrap().draft;
            assert!(draft.jpeg_quality.get() < crate::export::JpegQuality::default().get());
        });

        save_capture(&harness.render().unwrap(), "export-dialog-jpeg-offscreen");
        harness.get_by_label("All photos (2)").click();
        harness.step();
        harness.try_run_realtime().unwrap();
        harness.get_by_label("Export 2 photos").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.export.summary.is_some() && editor.document.export.operation.is_none()
        });
        harness.read(|editor| {
            assert_eq!(
                editor.document.export.summary.as_ref().unwrap().exported(),
                2
            );
            assert_eq!(editor.document.accepted().project, accepted);
        });
        for name in ["patches.jpg", "roll-0.jpg"] {
            let file = File::open(directory.path().join(name)).unwrap();
            let mut decoder = JpegDecoder::new(BufReader::new(file)).unwrap();
            assert_eq!(decoder.dimensions(), (16, 16));
            assert_eq!(
                decoder.icc_profile().unwrap().as_deref(),
                Some(crate::profiles::icc(OutputTarget::Srgb))
            );
        }
    });
}

#[test]
fn selected_exr_export_can_be_cancelled_and_retried_without_exporting_unselected_photos() {
    fixture_editor(|mut harness, directory| {
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("bare-light.dng")], cx));
        wait_opened_photo(&mut harness);
        harness
            .get_by_label("roll-0.dng")
            .click_modifiers(egui::Modifiers::COMMAND);
        harness.step();
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            assert_eq!(
                editor
                    .export_ids(crate::editor::export::Scope::Selected)
                    .len(),
                2
            );
            assert_eq!(
                editor.export_ids(crate::editor::export::Scope::All).len(),
                3
            );
        });
        let accepted = harness.read(|editor| editor.document.accepted().project.clone());
        open(&mut harness);
        choose(&mut harness, "Format", "EXR");
        choose(&mut harness, "Precision", "Full float · 32-bit");
        let admission = crate::background::testing::pause();
        harness.get_by_label("Export 2 photos").click();
        harness.step();
        harness.update(|editor| editor.activities.elapse(Duration::from_secs(1)));
        harness.try_run_realtime().unwrap();
        let progress =
            harness.get_by_role_and_label(egui::accesskit::Role::ProgressIndicator, "Exporting…");
        assert!(!progress.accesskit_node().is_disabled());
        let png = harness.render().unwrap();
        save_capture(&png, "export-progress-modal-offscreen");
        assert!(
            !harness
                .get_by_label("Cancel export")
                .accesskit_node()
                .is_disabled()
        );
        harness.key_press(egui::Key::Escape);
        harness.step();
        harness.read(|editor| {
            assert!(editor.document.export.operation.is_some());
            assert!(
                editor
                    .document
                    .export
                    .operation
                    .as_ref()
                    .unwrap()
                    .cancelled
                    .is_cancelled()
            );
            assert!(
                editor.activities.view().unwrap().cancel_label().is_none(),
                "cancellation stays pending until service acknowledgement"
            );
        });
        harness.step();
        let png = harness.render().unwrap();
        save_capture(&png, "export-cancelling-modal-offscreen");
        drop(admission);
        wait_for(&mut harness, |editor| {
            editor.document.export.operation.is_none()
        });
        harness.read(|editor| {
            assert!(
                !editor.dialogs.is_open()
                    && !editor.interaction_blocked()
                    && editor.activities.view().is_none()
            );
            assert_eq!(editor.document.accepted().project, accepted);
        });
        assert!(!directory.path().join("patches.exr").exists());
        assert!(!directory.path().join("roll-0.exr").exists());
        open(&mut harness);
        choose(&mut harness, "Format", "EXR");
        choose(&mut harness, "Precision", "Full float · 32-bit");
        harness.get_by_label("Export 2 photos").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.export.operation.is_none()
        });
        harness.read(|editor| {
            assert_eq!(
                editor.document.export.summary.as_ref().unwrap().exported(),
                2,
                "{}",
                editor.status
            );
            assert_eq!(editor.document.accepted().project, accepted);
        });
        for name in ["patches.exr", "roll-0.exr"] {
            let image =
                exr::prelude::read_first_flat_layer_from_file(directory.path().join(name)).unwrap();
            for channel in &image.layer_data.channel_data.list {
                assert!(matches!(
                    channel.sample_data,
                    exr::prelude::FlatSamples::F32(_)
                ));
            }
        }
        assert!(!directory.path().join("bare-light.exr").exists());
    });
}

#[test]
fn export_form_is_available_while_exposure_text_is_uncommitted() {
    fixture_editor(|mut harness, _| {
        stage(&mut harness, "Photo");
        let role = egui::accesskit::Role::SpinButton;
        harness
            .get_by_role_and_label(role, "Exposure")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_role_and_label(role, "Exposure").click();
        harness.step();
        harness.event(egui::Event::Text("1.25".into()));
        harness.step();
        harness.read(|editor| {
            assert!(
                !editor.editing(),
                "private text reserves no mutation authority"
            );
            assert_eq!(editor.photo_settings().exposure, 0.);
        });
        open(&mut harness);
        harness.read(|editor| assert!(editor.document.export.form.is_some()));
        harness.get_by_label("Cancel").click();
        harness.step();
    });
}

#[test]
fn destination_paths_share_a_left_edge_and_choose_stays_on_the_right() {
    fixture_editor(|mut harness, directory| {
        open(&mut harness);
        harness.hover_at(egui::pos2(-50., -50.));
        for size in [egui::vec2(1100., 800.), egui::vec2(800., 600.)] {
            harness.set_size(size);
            let mut starts = Vec::new();
            for folder in [
                directory.path().to_owned(),
                directory.path().join("Photographs"),
            ] {
                harness.update(|editor| {
                    editor.document.export.form.as_mut().unwrap().draft.folder = folder.clone()
                });
                harness.try_run_realtime().unwrap();
                let text = folder.display().to_string();
                let path = harness
                    .output()
                    .shapes
                    .iter()
                    .find_map(|shape| match &shape.shape {
                        egui::Shape::Text(text_shape) if text_shape.galley.job.text == text => {
                            Some(text_shape)
                        }
                        _ => None,
                    })
                    .expect("destination text must be painted");
                let choose = harness
                    .get_by_role_and_label(egui::accesskit::Role::Button, "Choose…")
                    .rect();
                assert!(
                    path.pos.x + path.galley.size().x < choose.left(),
                    "fixture paths must fit without truncation"
                );
                starts.push(path.pos.x);
                let right = harness
                    .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Format")
                    .rect()
                    .right();
                assert!(
                    (choose.right() - right).abs() <= 1.,
                    "Choose must align with the form's right edge"
                );
            }
            assert!(
                (starts[0] - starts[1]).abs() <= 1.,
                "path length must not move the text's left edge: {starts:?}"
            );
            let png = harness.render().unwrap();
            save_capture(
                &png,
                &format!("export-destination-{}-offscreen", size.x as u32),
            );
        }
    });
}

#[test]
fn correcting_the_suffix_clears_the_capture_error_and_uses_the_new_filename() {
    fixture_editor(|mut harness, directory| {
        let path = directory.path().join("patches_print.tif");
        std::fs::write(&path, "original output").unwrap();

        open(&mut harness);
        let text_input = egui::accesskit::Role::TextInput;
        harness
            .get_by_role_and_label(text_input, "Suffix")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_role_and_label(text_input, "Suffix").click();
        harness.step();
        harness.event(egui::Event::Text("/print".into()));
        harness.step();
        harness.get_by_label("Export 1 photo").click();
        harness.step();
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            let draft = &editor.document.export.form.as_ref().unwrap().draft;
            assert!(draft.error.as_deref().unwrap().contains("filename suffix"));
            assert!(editor.document.export.operation.is_none());
        });

        harness.get_by_role_and_label(text_input, "Suffix").click();
        harness.step();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.event(egui::Event::Text("_print".into()));
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            let draft = &editor.document.export.form.as_ref().unwrap().draft;
            assert!(draft.error.is_none());
        });
        assert!(
            harness
                .query_by_label("Example: DSC01234_print.tif")
                .is_some()
        );

        choose(&mut harness, "Existing files", "Skip");
        harness.get_by_label("Export 1 photo").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.export.summary.is_some()
        });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "original output");
        harness.read(|editor| {
            let summary = editor.document.export.summary.as_ref().unwrap();
            assert!(matches!(
                summary.outcomes.as_slice(),
                [crate::editor::export::Outcome::Skipped(skipped)] if skipped == &path
            ));
        });
    });
}

#[test]
fn narrow_dialog_can_be_cancelled_without_exporting_or_changing_the_document() {
    fixture_editor(|mut harness, directory| {
        let accepted = harness.read(|editor| editor.document.accepted().project.clone());
        harness.set_size(egui::vec2(800., 600.));
        open(&mut harness);
        harness.read(|editor| assert!(editor.workspace_input.is_blocked()));
        for (size, capture) in [
            (egui::vec2(800., 600.), "export-dialog-narrow-offscreen"),
            (egui::vec2(320., 400.), "export-dialog-short-offscreen"),
        ] {
            harness.set_size(size);
            harness.try_run_realtime().unwrap();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            let dialog = harness
                .ctx
                .memory(|memory| memory.area_rect(egui::Id::new("export-photos")).unwrap());
            assert!(
                screen.contains_rect(dialog),
                "dialog outside viewport: {dialog:?}"
            );
            for name in ["Cancel", "Export 1 photo"] {
                let action = harness
                    .get_by_role_and_label(egui::accesskit::Role::Button, name)
                    .rect();
                assert!(
                    dialog.contains_rect(action),
                    "{name} outside dialog: {action:?}"
                );
            }
            save_capture(&harness.render().unwrap(), capture);
        }
        harness.get_by_label("Cancel").click();
        harness.step();
        harness.try_run_realtime().unwrap();
        harness.read(|editor| {
            assert!(
                editor.document.export.form.is_none() && editor.document.export.operation.is_none()
            );
            assert_eq!(editor.document.accepted().project, accepted);
            assert!(!editor.workspace_input.is_blocked());
            assert!(editor.tool_start_available());
        });
        assert!(!directory.path().join("patches.tif").exists());
    });
}
