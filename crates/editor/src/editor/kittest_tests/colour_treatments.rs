use super::*;
use crate::colour_treatments::colour_film::{Negative, Paper, Selection};
use crate::editor::treatments::testing::Gate;
use crate::platform::menu::Action;

mod reproduction;

pub(super) fn constant_asset(value: f32) -> Arc<crate::colour_treatments::LutAsset> {
    Arc::new(crate::colour_treatments::LutAsset::new(
        format!("Constant {value}"),
        Arc::new(
            crate::colour_treatments::Lut3D::new(2, [-0.5; 3], [1.1; 3], vec![[value; 3]; 8])
                .unwrap(),
        ),
    ))
}

fn tiff_codes(path: &std::path::Path) -> Vec<u16> {
    let mut decoder = tiff::decoder::Decoder::new(std::fs::File::open(path).unwrap()).unwrap();
    let tiff::decoder::DecodingResult::U16(codes) = decoder.read_image().unwrap() else {
        panic!("not RGB16")
    };
    codes
}

fn paint_until(harness: &mut Harness<'_, Editor>, done: impl Fn(&Editor) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        harness.step();
        harness.render().unwrap();
        if harness.read(&done) {
            break;
        }
        harness.read(|editor| {
            assert!(
                Instant::now() < deadline,
                "look paint timed out: {} {:?}",
                editor.status,
                editor.document.view().preview().working.error()
            )
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    harness.step();
}
fn positive_ready(editor: &Editor) -> bool {
    !editor.interaction_blocked()
        && editor.document.rendering.pending_lut().is_none()
        && editor
            .document
            .view()
            .preview()
            .working
            .displayed
            .as_ref()
            .is_some_and(|view| {
                let expected = editor.document.view().photograph().unwrap();
                view.capture().recipe().map(Arc::as_ref) == Some(&expected)
                    && view.target() == editor.document.target()
                    && !view.in_flight()
            })
}

fn selected_reproduction(
    editor: &Editor,
) -> Option<crate::colour_treatments::reproduction::Selection> {
    editor
        .document
        .accepted()
        .project
        .rendering
        .reproduction
        .as_ref()
        .map(|record| record.resolve().unwrap())
}

fn applied_reproduction(editor: &Editor) -> crate::colour_treatments::LutId {
    let working = &editor.document.view().preview().working;
    let view = working.displayed.as_ref().unwrap();
    let treatments = &view.capture().recipe().unwrap().treatments;
    assert!(treatments.reproduction.is_some());
    let applied = view.look_resources();
    if let Some(imported) = &treatments.lut {
        assert_eq!(applied.len(), 2);
        assert_eq!(applied[0].id(), imported.id());
    } else {
        assert_eq!(applied.len(), 1);
    }
    applied.last().unwrap().id()
}

fn fixture_editor<R>(test: impl FnOnce(Harness<'_, Editor>, Rc<RefCell<FloatCapture>>) -> R) -> R {
    fixture_editor_gpu(|harness, capture, _, _| test(harness, capture))
}

fn fixture_editor_gpu<R>(
    test: impl FnOnce(
        Harness<'_, Editor>,
        Rc<RefCell<FloatCapture>>,
        wgpu::Device,
        crate::gpu::submission::Queue,
    ) -> R,
) -> R {
    editor_harness_with_gpu(true, |mut harness, capture, device, queue| {
        harness.run();
        harness.enter(|editor, cx| {
            editor.add_raws(vec![fixture("roll-0.dng"), fixture("roll-1.dng")], cx)
        });
        wait_for(&mut harness, |editor| {
            !editor.interaction_blocked() && editor.document.view().loaded().is_some()
        });
        harness.update(|editor| {
            editor.set_dmin(Some(DVec3::splat(3000. / 4031.)));
            editor.document.view().set_source(false);
            editor.scopes.visible = true;
        });
        harness.step();
        stage(&mut harness, "Rendering");
        paint_until(&mut harness, positive_ready);
        test(harness, capture, device, queue)
    })
}

fn settle_controls(harness: &mut Harness<'_, Editor>) {
    if harness.read(|editor| editor.document.rendering.pending_lut().is_some()) {
        // Held work keeps its spinner repainting; control discovery only needs layout passes.
        harness.run_steps(3);
    } else {
        harness.try_run_realtime().unwrap();
    }
}

fn open_lut(harness: &mut Harness<'_, Editor>) {
    harness
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, "LUT")
        .scroll_to_me();
    settle_controls(harness);
    harness
        .get_by_role_and_label(egui::accesskit::Role::ComboBox, "LUT")
        .click();
    harness.step();
    harness.step();
}

fn choose(harness: &mut Harness<'_, Editor>, name: &str) {
    open_lut(harness);
    harness.get_by_label(name).scroll_to_me();
    settle_controls(harness);
    harness.get_by_label(name).click();
    harness.step();
}
#[test]
fn rendering_dropdowns_share_section_geometry_and_target_help() {
    editor_harness(|mut harness, _| {
        harness.update(|editor| editor.scopes.visible = false);
        harness.run();
        harness.update(|editor| {
            let print = Selection {
                negative: None,
                paper: Paper::default(),
            };
            editor.select_reproduction(Some(print.into()));
            assert_eq!(selected_reproduction(editor), Some(print.into()));
        });
        for scale in [1., 2.] {
            harness
                .input_mut()
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            for (size, width, name) in [
                (egui::vec2(1100., 800.), 315., "normal"),
                (egui::vec2(800., 600.), 270., "narrow"),
            ] {
                set_layout(&mut harness, size, width);
                stage(&mut harness, "Rendering");
                harness.event(egui::Event::PointerGone);
                harness.run();
                let look = harness
                    .get_by_role_and_label(egui::accesskit::Role::ComboBox, "LUT")
                    .rect();
                let target = harness
                    .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Target")
                    .rect();
                assert_eq!(look.x_range(), target.x_range());
                assert_eq!(look.height(), ui::CONTROL_HEIGHT);
                assert_eq!(target.height(), look.height());
                assert!(look.left() >= size.x - width && look.right() <= size.x);
                let process = harness
                    .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Process")
                    .rect();
                let negative = harness
                    .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Simulated negative")
                    .rect();
                let paper = harness
                    .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Paper")
                    .rect();
                for (label, rect) in [
                    ("Process", process),
                    ("Simulated negative", negative),
                    ("Paper", paper),
                    ("LUT", look),
                    ("Target", target),
                ] {
                    assert_eq!(rect.x_range(), target.x_range());
                    assert_eq!(rect.height(), ui::CONTROL_HEIGHT);
                    let headings: Vec<_> = harness
                        .output()
                        .shapes
                        .iter()
                        .filter_map(|shape| match &shape.shape {
                            egui::Shape::Text(text) if text.galley.job.text == label => Some(text),
                            _ => None,
                        })
                        .collect();
                    assert_eq!(headings.len(), 1, "selector has one visible label");
                    assert!(headings[0].pos.y < rect.top());
                    assert!((headings[0].pos.x - rect.left()).abs() <= 0.5 / scale);
                }
                if let Some(output) = std::env::var_os("ANTITONE_UI_CAPTURE") {
                    let output = PathBuf::from(output);
                    std::fs::create_dir_all(&output).unwrap();
                    harness
                        .render()
                        .unwrap()
                        .save(output.join(format!("rendering-dropdowns-{name}-{scale}x.png")))
                        .unwrap();
                }
                harness
                    .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Target")
                    .scroll_to_me();
                harness.try_run_realtime().unwrap();
                // Hover must follow the stage click, not fall inside egui's click suppression.
                let time = harness.ctx.input(|input| input.time);
                harness.input_mut().time = Some(time + 0.2);
                harness.step();
                harness
                    .get_by_role_and_label(egui::accesskit::Role::ComboBox, "Target")
                    .hover();
                harness.step();
                let time = harness.ctx.input(|input| input.time);
                harness.input_mut().time = Some(time + 1.);
                harness.step();
                harness.step();
                assert!(
                    harness
                        .query_by_label("Output colour space, not the monitor profile.")
                        .is_some()
                );
                select_target(&mut harness, OutputTarget::Srgb);
                harness.get_by_label("Reset Target").click();
                harness.run();
                harness
                    .read(|editor| assert_eq!(editor.document.target(), OutputTarget::DisplayP3));
            }
        }
    });
}

#[test]
fn lut_browsing_exposes_import_without_accepting_a_change() {
    fixture_editor(|mut harness, _| {
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        for (size, name) in [
            (egui::vec2(1100., 800.), "normal"),
            (egui::vec2(800., 600.), "narrow"),
        ] {
            harness.set_size(size);
            settle_controls(&mut harness);
            open_lut(&mut harness);
            let load = harness.get_by_label("Load LUT…");
            assert!(!load.accesskit_node().is_disabled());
            if let Some(output) = std::env::var_os("ANTITONE_UI_CAPTURE") {
                let output = PathBuf::from(output);
                std::fs::create_dir_all(&output).unwrap();
                harness
                    .render()
                    .unwrap()
                    .save(output.join(format!("look-menu-{name}-offscreen.png")))
                    .unwrap();
            }
            harness.event(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            settle_controls(&mut harness);
            assert!(!egui::Popup::is_any_open(&harness.ctx));
            harness.read(|editor| assert!(editor.document.rendering.pending_lut().is_none()));
            harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        }
    });
}

#[test]
fn cancel_preparation_retires_feedback_and_keeps_the_dropdown_usable_before_cleanup() {
    fixture_editor(|mut harness, _| {
        harness
            .enter(|e, cx| e.select_treatment(treatments::Source::Loaded(constant_asset(0.4)), cx));
        paint_until(&mut harness, positive_ready);
        let accepted = harness.read(|editor| {
            editor
                .document
                .accepted()
                .project
                .rendering
                .lut
                .as_ref()
                .unwrap()
                .lut()
                .id()
        });
        let paused = crate::background::testing::pause();
        harness.enter(|editor, cx| {
            editor.select_treatment(treatments::Source::Loaded(constant_asset(0.6)), cx)
        });
        harness.step();
        harness.read(|editor| {
            assert!(
                !editor.interaction_blocked() && editor.document.rendering.pending_lut().is_some()
            )
        });
        harness.get_by_label("Cancel LUT preparation").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.document.rendering.pending_lut().is_none()
        });
        harness.read(|editor| {
            assert!(!editor.interaction_blocked());
            assert!(editor.document.rendering.pending_lut().is_none());
            assert!(editor.activities.view().is_none());
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .lut
                    .as_ref()
                    .unwrap()
                    .lut()
                    .id(),
                accepted
            );
        });
        choose(&mut harness, "None");
        harness.read(|editor| assert!(editor.document.accepted().project.rendering.lut.is_none()));
        drop(paused);
        paint_until(&mut harness, positive_ready);
        harness.read(|editor| assert!(editor.document.accepted().project.rendering.lut.is_none()));
    });
}

#[test]
fn held_lut_preparation_keeps_native_snapshots_history_browsing_and_tools_available() {
    for size in [egui::vec2(1100., 800.), egui::vec2(800., 600.)] {
        fixture_editor(|mut h, _| {
            h.set_size(size);
            h.try_run_realtime().unwrap();
            let selected = constant_asset(0.7);
            h.enter(|editor, cx| {
                editor.select_treatment(treatments::Source::Loaded(selected.clone()), cx)
            });
            paint_until(&mut h, positive_ready);
            choose(&mut h, "None");
            paint_until(&mut h, positive_ready);
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("held-lut.antitone");
            h.enter(|editor, cx| {
                editor.save_project(path.clone(), crate::project::Save::New, None, cx)
            });
            wait_for(&mut h, |editor| {
                !editor.document.write.pending() && !editor.document.files.pending()
            });
            stage(&mut h, "Photo");
            workflow::enter_numeric(&mut h, "Exposure", "0.5");
            stage(&mut h, "Rendering");
            let gate = h.update(Gate::install);
            choose(&mut h, selected.name());
            let call = gate.next(&mut h.application);
            assert!(call.valid);
            h.read(|editor| {
                assert!(editor.document.rendering.pending_lut().is_some());
                assert!(!editor.workspace_input.is_blocked());
                assert!(!editor.editing());
            });
            save_existing_project(&mut h);
            assert!(
                crate::project::Project::load(&path)
                    .unwrap()
                    .rendering
                    .lut
                    .is_none()
            );
            native_file_action(&mut h, Action::Export);
            h.update(|editor| {
                let form = editor.document.export.form.as_mut().unwrap();
                form.draft.folder = directory.path().to_owned();
                form.draft.suffix = "_pending".into();
            });
            wait_dialog_layout(&mut h);
            let count = h.read(|editor| {
                editor
                    .document
                    .accepted()
                    .project
                    .photo_ids()
                    .filter(|id| editor.document.selection().contains(*id))
                    .count()
            });
            let label = format!(
                "Export {count} {}",
                if count == 1 { "photo" } else { "photos" }
            );
            h.get_by_label(&label).click();
            h.step();
            wait_for_with_timeout(&mut h, Duration::from_secs(30), |editor| {
                editor.document.export.summary.is_some()
                    && editor.document.export.operation.is_none()
            });
            h.read(|editor| {
                assert_eq!(
                    editor.document.export.summary.as_ref().unwrap().exported(),
                    count
                );
                assert!(editor.document.rendering.pending_lut().is_some());
                assert!(editor.document.accepted().project.rendering.lut.is_none());
            });
            h.get_by_label("Done").click();
            h.step();
            h.get_by_role_and_label(egui::accesskit::Role::Tab, "Photo")
                .click();
            h.run_steps(3);
            h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .scroll_to_me();
            h.run_steps(3);
            h.get_by_role_and_label(egui::accesskit::Role::SpinButton, "Exposure")
                .click();
            h.step();
            h.event(egui::Event::Text("0.75".into()));
            h.key_press(egui::Key::Enter);
            h.step();
            native_file_action(&mut h, Action::Undo);
            h.read(|editor| {
                assert_eq!(editor.photo_settings().exposure, 0.5);
                assert!(editor.document.rendering.pending_lut().is_some());
            });
            native_file_action(&mut h, Action::Redo);
            h.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.75));
            let other = h.read(|editor| {
                editor
                    .document
                    .accepted()
                    .project
                    .photo_ids()
                    .find(|id| Some(*id) != editor.document.view().id())
                    .unwrap()
            });
            let name = h.read(|editor| {
                editor
                    .document
                    .accepted()
                    .capture_path(other)
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            });
            h.get_by_label(&name).click();
            h.step();
            wait_for(&mut h, |editor| {
                editor.document.view().id() == Some(other) && !editor.document.view().loading()
            });
            h.get_by_label("Crop & straighten").scroll_to_me();
            h.run_steps(3);
            h.get_by_label("Crop & straighten").click();
            h.step();
            h.read(|editor| {
                assert!(editor.cropping());
                assert!(editor.document.rendering.pending_lut().is_some());
            });
            save_capture(
                &h.render().unwrap(),
                if size.x > 1000. {
                    "held-lut-with-crop-normal"
                } else {
                    "held-lut-with-crop-narrow"
                },
            );
            assert!(!call.cancelled.is_cancelled());
            call.finish();
            wait_for(&mut h, |editor| {
                editor.document.rendering.pending_lut().is_none()
            });
            h.read(|editor| {
                assert!(editor.cropping());
                assert_eq!(editor.document.view().id(), Some(other));
                assert!(editor.document.accepted().project.rendering.lut.is_none());
                assert!(editor.document.dirty());
                assert!(editor.dialogs.message().is_none());
            });
            save_existing_project(&mut h);
            h.read(|editor| assert!(editor.cropping()));
            assert!(
                crate::project::Project::load(&path)
                    .unwrap()
                    .rendering
                    .lut
                    .is_none()
            );
            h.get_by_label("Cancel").click();
            h.step();
        });
    }
}

#[test]
fn rendering_widgets_share_reproduction_with_views_scopes_and_other_photos() {
    fixture_editor(|mut harness, _| {
        let before = harness.read(|editor| editor.document.accepted().project.clone());
        let original = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .displayed
                .as_ref()
                .unwrap()
                .clone()
        });
        reproduction::choose_component(&mut harness, "Process", "Colour print");
        for selection in [
            Selection {
                negative: None,
                paper: Paper::default(),
            },
            Selection {
                negative: Negative::from_id("kodak_portra_400"),
                paper: Paper::from_id("kodak_2383").unwrap(),
            },
        ] {
            if let Some(stock) = selection.negative {
                reproduction::choose_component(&mut harness, "Simulated negative", stock.name());
            }
            reproduction::choose_component(&mut harness, "Paper", selection.paper.name());
            let id = harness.read(|editor| {
                assert_eq!(selected_reproduction(editor), Some(selection.into()));
                applied_reproduction(editor)
            });
            harness.read(|editor| {
                assert_eq!(
                    editor.document.accepted().project.input.film_baseline(),
                    before.input.film_baseline()
                )
            });
            harness.read(|editor| {
                assert_eq!(
                    editor.photo_settings(),
                    before.photos[0]
                        .adjustment_layers
                        .as_ref()
                        .unwrap()
                        .records()[0]
                        .adjustment
                        .grade
                )
            });
            harness.read(|editor| {
                let working = &editor.document.view().preview().working;
                let view = working.displayed.as_ref().unwrap();
                assert!(
                    same_detail(editor, view, &original),
                    "colour choices must retain physical detail"
                );
                assert_eq!(
                    view.capture().recipe().unwrap().treatments.reproduction,
                    editor.document.accepted().project.rendering.reproduction
                );
            });
            for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                harness.update(|editor| editor.document.set_target(target));
                paint_until(&mut harness, |editor| {
                    if !positive_ready(editor) {
                        return false;
                    }
                    let input = editor.scope_request().unwrap();
                    let settings = editor.scopes.settings(editor.document.target());
                    editor.scopes.status(&input, settings) == Some(Ok(()))
                });
                harness.read(|editor| {
                    let input = assert_native_scope(editor);
                    let paint = editor.displayed_frame().unwrap();
                    assert_eq!(paint.view().look_resources()[0].id(), id);
                    assert!(paint.view().matches_photograph(input.capture()));
                });
            }
        }
        let accepted = harness.read(applied_reproduction);
        let selection = harness.read(selected_reproduction);
        harness.get_by_label("roll-1.dng").click();
        harness.step();
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        paint_until(&mut harness, positive_ready);
        harness.read(|editor| assert_eq!(applied_reproduction(editor), accepted));

        harness.get_by_label("View source").click();
        harness.step();
        paint_until(&mut harness, |editor| {
            editor.document.view().showing_source()
                && editor
                    .document
                    .view()
                    .preview()
                    .working
                    .displayed
                    .as_ref()
                    .is_some_and(|view| {
                        view.is_inspection()
                            && view.look_resources().is_empty()
                            && !view.in_flight()
                    })
        });
        harness.read(|editor| assert_eq!(selected_reproduction(editor), selection));
        harness.get_by_label("View source").click();
        harness.step();
        paint_until(&mut harness, positive_ready);
        harness.read(|editor| assert_eq!(applied_reproduction(editor), accepted));

        harness.get_by_label("Reset Reproduction").scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_label("Reset Reproduction").click();
        harness.step();
        paint_until(&mut harness, positive_ready);
        harness.read(|editor| {
            assert!(
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .is_none()
            )
        });
        for (size, name) in [
            (egui::vec2(1100., 800.), "normal"),
            (egui::vec2(800., 600.), "narrow"),
        ] {
            harness.set_size(size);
            harness.run();
            let image = harness.render().unwrap();
            if let Some(output) = std::env::var_os("ANTITONE_UI_CAPTURE") {
                let output = PathBuf::from(output);
                std::fs::create_dir_all(&output).unwrap();
                image
                    .save(output.join(format!("looks-{name}-offscreen.png")))
                    .unwrap();
            }
        }
    });
}
#[test]
fn constant_scene_lut_changes_view_thumbnails_and_scope_contents_and_none_restores_pixels() {
    fn pixels(harness: &Harness<'_, Editor>, capture: &Rc<RefCell<FloatCapture>>) -> Vec<[f32; 4]> {
        let positions = [
            harness.read(|editor| editor.canvas_layout().unwrap().0.image.center()),
            harness.get_by_label("roll-0.dng").rect().center(),
            harness.get_by_label("roll-1.dng").rect().center(),
        ];
        let capture = capture.borrow();
        positions
            .into_iter()
            .map(|point| {
                capture.pixels
                    [point.y.floor() as usize * capture.size[0] as usize + point.x.floor() as usize]
            })
            .collect()
    }

    fixture_editor(|mut harness, capture| {
        let source = harness.read(|editor| editor.document.view().id().unwrap());
        let area = harness.read(|editor| editor.document.view().loaded().unwrap().area());
        let repair = harness.update(|editor| {
            editor
                .document
                .fixture()
                .project
                .photo_mut(source)
                .unwrap()
                .repairs
                .insert(
                    crate::repair::RepairMask::new(
                        [area.x + 64, area.y + 64],
                        [3, 3],
                        vec![true; 9],
                    )
                    .unwrap(),
                    crate::repair::RepairOrigin::Manual,
                    [-32, 0],
                )
                .unwrap()
        });
        harness.update(|editor| editor.document.set_target(OutputTarget::Srgb));
        let settings = crate::scopes::Settings {
            target: OutputTarget::Srgb,
            plot: crate::scopes::Plot::Vector,
            amplification: 1,
        };
        let ready = |editor: &Editor| {
            positive_ready(editor)
                && editor
                    .repair_images()
                    .iter()
                    .any(|image| image.id == repair)
                && editor
                    .document
                    .thumbnails
                    .ready_count(&editor.document.accepted(), editor.document.target())
                    == 2
                && editor
                    .scope_request()
                    .and_then(|input| editor.scopes.status(&input, settings))
                    == Some(Ok(()))
        };
        paint_until(&mut harness, ready);
        let before = pixels(&harness, &capture);
        let original_trace = harness.read(scope_binding::read_trace);
        workflow::select_scope(&mut harness, crate::scopes::Plot::SceneVector);
        scope_binding::wait_native_scope(&mut harness);
        let scene_trace = harness.read(scope_binding::read_trace);
        assert!(scene_trace.iter().any(|pixel| *pixel != scene_trace[0]));
        workflow::select_scope(&mut harness, crate::scopes::Plot::Vector);
        let evaluated = harness.read(|editor| editor.repair_images()[0].clone());
        let graded = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .displayed
                .as_ref()
                .unwrap()
                .clone()
        });
        let scene = DVec3::new(0.18, 0.035, 0.008);
        let encoded = scene.map(|value| {
            if value <= 0.0078125 {
                10.5402377416545 * value + 0.0729055341958355
            } else {
                (value.log2() + 9.72) / 17.52
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("constant.cube");
        let mut cube = String::from(
            "TITLE \"Constant scene colour\"\nLUT_3D_SIZE 2\nDOMAIN_MIN -0.5 -0.5 -0.5\nDOMAIN_MAX 1.1 1.1 1.1\n",
        );
        for _ in 0..8 {
            cube.push_str(&format!(
                "{:.17} {:.17} {:.17}\n",
                encoded.x, encoded.y, encoded.z
            ));
        }
        std::fs::write(&file, cube).unwrap();
        harness.enter(|editor, cx| editor.select_treatment(treatments::Source::Imported(file), cx));
        paint_until(&mut harness, ready);
        harness.read(|editor| assert!(evaluated.same_definition(&editor.repair_images()[0])));
        harness.read(|editor| {
            let working = &editor.document.view().preview().working;
            let view = working.displayed.as_ref().unwrap();
            assert!(same_detail(editor, view, &graded));
            assert!(graded.look_resources().is_empty());
            assert_eq!(
                view.look_resources()[0].id(),
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .lut
                    .as_ref()
                    .unwrap()
                    .id()
            );
        });

        // A constant scene colour has a known result regardless of the upstream photograph.
        let target = OutputTarget::Srgb;
        let expected = display_reference(&harness, target)(scene)
            .to_array()
            .map(|value| target.encode(value).unwrap());
        for pixel in pixels(&harness, &capture) {
            for c in 0..3 {
                // The composed capture includes the RGBA16Float presentation stage.
                assert!(
                    (f64::from(pixel[c]) - expected[c]).abs() <= 0.001,
                    "{pixel:?} vs {expected:?}"
                );
            }
        }
        assert!(
            before
                .iter()
                .all(|pixel| (0..3).any(|c| (f64::from(pixel[c]) - expected[c]).abs() > 0.02))
        );

        // All pixels have the same encoded chroma. The scope must actually
        // put the signal there, not just report completion for the new LUT.
        let trace = harness.read(scope_binding::read_trace);
        assert!(trace != original_trace);
        let basis = crate::scopes::Basis::new(target);
        let point = basis.vector(DVec3::from_array(expected)) / (2. * basis.extent);
        let bins = crate::scopes::BINS as usize;
        let x = ((0.5 + point.x) * bins as f64) as usize;
        let y = ((0.5 - point.y) * bins as f64) as usize;
        assert!(trace.iter().any(|pixel| *pixel != trace[0]));
        for (i, pixel) in trace.iter().enumerate() {
            if *pixel != trace[0] {
                // Allow a bin boundary between the display reference and the GPU.
                assert!((i % bins).abs_diff(x) <= 1 && (i / bins).abs_diff(y) <= 1);
            }
        }

        // Recompute Scene with the constant LUT active, then remove the LUT
        // while watching Scene. Only Display should see the treatment.
        workflow::select_scope(&mut harness, crate::scopes::Plot::SceneVector);
        scope_binding::wait_native_scope(&mut harness);
        assert!(harness.read(scope_binding::read_trace) == scene_trace);
        choose(&mut harness, "None");
        paint_until(&mut harness, positive_ready);
        scope_binding::wait_native_scope(&mut harness);
        assert!(harness.read(scope_binding::read_trace) == scene_trace);
        workflow::select_scope(&mut harness, crate::scopes::Plot::Vector);
        paint_until(&mut harness, ready);
        assert!(harness.read(scope_binding::read_trace) == original_trace);
        for (restored, original) in pixels(&harness, &capture).iter().zip(before) {
            for c in 0..3 {
                assert!((restored[c] - original[c]).abs() <= 0.001);
            }
        }
    });
}

#[test]
fn loaded_luts_can_be_compared_after_deleting_files_without_persisting_the_session_list() {
    fixture_editor(|mut harness, _| {
        let directory = tempfile::tempdir().unwrap();
        let baseline = harness.read(|editor| {
            (
                editor.document.accepted().project.input.film_baseline(),
                editor.photo_settings(),
            )
        });
        let mut assets = Vec::new();
        for index in 0..2 {
            let file = directory.path().join(format!("compare-{index}.cube"));
            let mut cube = String::from(
                "TITLE \"Comparison look\"\nLUT_3D_SIZE 2\nDOMAIN_MIN -0.5 -0.5 -0.5\nDOMAIN_MAX 1 1 1\n",
            );
            for b in 0..2 {
                for g in 0..2 {
                    for r in 0..2 {
                        cube.push_str(&format!(
                            "{} {} {}\n",
                            -0.5 + 1.5 * r as f64 + index as f64 * 0.02,
                            -0.5 + 1.5 * g as f64,
                            -0.5 + 1.5 * b as f64
                        ));
                    }
                }
            }
            std::fs::write(&file, cube).unwrap();
            let chosen = file.clone();
            harness.update(|editor| {
                editor.file_picker.file = Some(Box::pin(async move { Some(chosen) }))
            });
            choose(&mut harness, "Load LUT…");
            paint_until(&mut harness, |editor| {
                positive_ready(editor) && editor.loaded_luts().len() == index + 1
            });
            std::fs::remove_file(file).unwrap();
            assets.push(harness.read(|editor| {
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .lut
                    .clone()
                    .unwrap()
            }));
        }
        for (size, name) in [
            (egui::vec2(1100., 800.), "normal"),
            (egui::vec2(800., 600.), "narrow"),
        ] {
            harness.set_size(size);
            settle_controls(&mut harness);
            let before = harness.read(|editor| editor.document.accepted().project.clone());
            open_lut(&mut harness);
            assert!(harness.query_by_label("Comparison look").is_some());
            assert!(harness.query_by_label("Comparison look (2)").is_some());
            if let Some(output) = std::env::var_os("ANTITONE_UI_CAPTURE") {
                harness
                    .render()
                    .unwrap()
                    .save(PathBuf::from(output).join(format!("look-loaded-{name}-offscreen.png")))
                    .unwrap();
            }
            harness.event(egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            settle_controls(&mut harness);
            harness.read(|editor| assert_eq!(editor.document.accepted().project, before));
        }
        for (name, expected) in [
            ("Comparison look", Some(0)),
            ("None", None),
            ("Comparison look (2)", Some(1)),
            ("Comparison look", Some(0)),
        ] {
            choose(&mut harness, name);
            paint_until(&mut harness, positive_ready);
            if let Some(index) = expected {
                harness.read(|editor| {
                    assert_eq!(
                        editor
                            .document
                            .accepted()
                            .project
                            .rendering
                            .lut
                            .as_ref()
                            .unwrap()
                            .lut()
                            .id(),
                        assets[index].lut().id()
                    )
                });
            } else if name == "None" {
                harness.read(|editor| {
                    assert!(editor.document.accepted().project.rendering.lut.is_none())
                });
            }
            harness.read(|editor| assert_eq!(editor.loaded_luts().len(), 2));
            harness.read(|editor| {
                assert_eq!(
                    (
                        editor.document.accepted().project.input.film_baseline(),
                        editor.photo_settings()
                    ),
                    baseline
                )
            });
        }
        let path = directory.path().join("comparison.json");
        harness.enter(|editor, cx| {
            editor.save_project(path.clone(), crate::project::Save::New, None, cx)
        });
        wait_for(&mut harness, |editor| !editor.interaction_blocked());
        harness.read(|editor| assert!(!editor.document.dirty()));
        editor_harness_with_thumbnails(true, |mut reopened, _| {
            reopened.run();
            open_project(&mut reopened, path.clone());
            wait_for(&mut reopened, |editor| {
                !editor.interaction_blocked() && editor.document.view().loaded().is_some()
            });
            reopened.read(|editor| assert!(!editor.dialogs.is_open()));
            reopened.read(|editor| assert_eq!(editor.loaded_luts().len(), 1));
            reopened.read(|editor| {
                assert_eq!(editor.loaded_luts()[0].lut().id(), assets[0].lut().id())
            });
            reopened.read(|editor| assert!(!editor.document.dirty()));
            open_project(&mut harness, path);
            wait_for(&mut harness, |editor| {
                !editor.interaction_blocked() && editor.document.view().loaded().is_some()
            });
            harness.read(|editor| assert!(!editor.dialogs.is_open()));
            harness.read(|editor| assert_eq!(editor.loaded_luts().len(), 2));
            harness.read(|editor| assert!(!editor.document.dirty()));
        });
    });
}
#[test]
fn untitled_lut_and_catalogue_reproduction_open_with_independent_labels() {
    use crate::colour_treatments::reproduction::Selection;
    use crate::project::{Photo, Project, Save};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("untitled-treatments.antitone");
    let mut project = Project {
        input: crate::processing::InputSettings::Digital {},
        ..Default::default()
    };
    project
        .add_photo(Photo::from_capture(fixture("roll-0.dng")))
        .unwrap();
    let lut = constant_asset(0.5);
    project.rendering.lut = Some(lut.clone());
    let paper = crate::colour_treatments::monochrome::Paper::default();
    let selection = Selection::BlackAndWhitePrint(paper.into());
    project.rendering.reproduction = Some(selection.record());
    let mut wire = serde_json::to_value(project).unwrap();
    wire["rendering"]["lut"]["name"] = "".into();
    std::fs::write(&path, serde_json::to_vec(&wire).unwrap()).unwrap();

    editor_harness(|mut h, _| {
        open_project(&mut h, path);
        wait_opened_photo(&mut h);
        paint_until(&mut h, positive_ready);
        h.read(|editor| {
            assert!(!editor.dialogs.is_open());
            assert!(!editor.document.dirty());
            let active = &editor.document.accepted().project.rendering;
            assert_eq!(active.lut.as_ref().unwrap().id(), lut.id());
            assert_eq!(active.reproduction, Some(selection.record()));
        });
        stage(&mut h, "Rendering");
        choose(&mut h, "None");
        paint_until(&mut h, positive_ready);
        h.read(|editor| assert!(editor.document.accepted().project.rendering.lut.is_none()));
        choose(&mut h, "Unnamed LUT");
        paint_until(&mut h, positive_ready);
        h.read(|editor| {
            let document = editor.document.accepted();
            let selected = document.project.rendering.lut.as_ref().unwrap();
            assert_eq!(selected.id(), lut.id());
            assert_eq!(selected.name(), "");
        });

        h.get_by_label("Reproduction").scroll_to_me();
        settle_controls(&mut h);
        h.get_by_label("Reproduction").click();
        h.step();
        assert!(
            h.query_by_label(&format!("Adjusted · {}", selection.name()))
                .is_some()
        );

        let saved = directory.path().join("saved.antitone");
        h.enter(|editor, cx| editor.save_project(saved.clone(), Save::New, None, cx));
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        let restored = Project::load(&saved).unwrap();
        assert_eq!(restored.rendering.lut.unwrap().name(), "");
        assert_eq!(restored.rendering.reproduction, Some(selection.record()));
    });
}

#[test]
fn worker_save_reopen_embeds_both_sources_and_export_retains_its_accepted_snapshot() {
    fixture_editor(|mut harness, _| {
        let directory = tempfile::tempdir().unwrap();
        reproduction::choose_component(&mut harness, "Process", "Colour print");
        reproduction::choose_component(&mut harness, "Simulated negative", "Kodak Portra 400");
        paint_until(&mut harness, |editor| {
            positive_ready(editor)
                && editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .reproduction
                    .is_some()
        });
        editor_harness_with_thumbnails(true, |mut reopened, _| {
            reopened.run();
            for imported in [false, true] {
                if imported {
                    let file = directory.path().join("portable.cube");
                    let mut cube = String::from(
                        "TITLE \"Portable scene look\"\nLUT_3D_SIZE 2\nDOMAIN_MIN -0.5 -0.5 -0.5\nDOMAIN_MAX 1.1 1.1 1.1\n",
                    );
                    for b in 0..2 {
                        for g in 0..2 {
                            for r in 0..2 {
                                cube.push_str(&format!(
                                    "{} {} {}\n",
                                    -0.49 + 1.6 * r as f64,
                                    -0.48 + 1.6 * g as f64,
                                    -0.47 + 1.6 * b as f64
                                ));
                            }
                        }
                    }
                    std::fs::write(&file, cube).unwrap();
                    harness.enter(|editor, cx| {
                        editor.select_treatment(treatments::Source::Imported(file.clone()), cx)
                    });
                    paint_until(&mut harness, |editor| {
                        positive_ready(editor)
                            && editor.document.accepted().project.rendering.lut.is_some()
                    });
                    std::fs::remove_file(file).unwrap();
                }
                let choices = harness
                    .read(|editor| editor.document.accepted().project.rendering.treatments());
                let path = directory.path().join(if imported {
                    "imported.antitone.json"
                } else {
                    "reproduction.antitone.json"
                });
                harness.enter(|editor, cx| {
                    editor.save_project(path.clone(), crate::project::Save::New, None, cx)
                });
                wait_for(&mut harness, |editor| !editor.interaction_blocked());
                harness.read(|editor| assert!(!editor.dialogs.is_open()));
                harness.read(|editor| assert!(!editor.document.dirty()));
                open_project(&mut reopened, path);
                wait_for(&mut reopened, |editor| {
                    !editor.interaction_blocked() && editor.document.view().loaded().is_some()
                });
                reopened.read(|editor| assert!(!editor.dialogs.is_open()));
                reopened.read(|editor| {
                    assert_eq!(
                        editor.document.accepted().project.rendering.treatments(),
                        choices
                    )
                });
                reopened.read(|editor| assert!(editor.document.rendering.pending_lut().is_none()));
                reopened.read(|editor| assert!(!editor.document.dirty()));
                if reopened.read(|editor| editor.document.view().showing_source()) {
                    reopened.get_by_label("View source").click();
                    reopened.step();
                }
                paint_until(&mut reopened, positive_ready);
            }
            let path = directory.path().join("snapshot.tif");
            harness.enter(|editor, cx| {
                editor.export(
                    path.clone(),
                    OutputFormat::Tiff(OutputTarget::Srgb),
                    Overwrite::Refuse,
                    cx,
                )
            });
            harness.update(|editor| editor.clear_lut());
            wait_for(&mut harness, |editor| {
                editor.document.export.operation.is_none()
            });
            harness.read(|editor| assert!(editor.dialogs.message().is_none()));
            harness
                .read(|editor| assert!(editor.document.accepted().project.rendering.lut.is_none()));
            let cleared = directory.path().join("snapshot-without-look.tif");
            harness.enter(|editor, cx| {
                editor.export(
                    cleared.clone(),
                    OutputFormat::Tiff(OutputTarget::Srgb),
                    Overwrite::Refuse,
                    cx,
                )
            });
            wait_for(&mut harness, |editor| {
                editor.document.export.operation.is_none()
            });
            harness.read(|editor| assert!(editor.dialogs.message().is_none()));
            assert_ne!(tiff_codes(&path), tiff_codes(&cleared));
        });
    });
}

#[test]
fn narrow_import_preserves_grade_controls_and_picker_keeps_the_accepted_look() {
    fixture_editor(|mut harness, _| {
        let baseline = harness.read(|editor| {
            (
                editor.document.accepted().project.input.film_baseline(),
                editor.photo_settings(),
            )
        });
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("narrow.cube");
        let mut cube = String::from(
            "TITLE \"Narrow scene domain\"\nLUT_3D_SIZE 2\nDOMAIN_MIN 0.99 0.99 0.99\nDOMAIN_MAX 1 1 1\n",
        );
        for _ in 0..8 {
            cube.push_str("0.4 0.4 0.4\n");
        }
        std::fs::write(&path, cube).unwrap();
        harness.enter(|editor, cx| {
            editor.select_treatment(treatments::Source::Imported(path.clone()), cx)
        });
        wait_for(&mut harness, |editor| {
            editor.document.rendering.pending_lut().is_none()
        });
        std::fs::remove_file(path).unwrap();
        let accepted = harness.read(|editor| {
            editor
                .document
                .accepted()
                .project
                .rendering
                .lut
                .as_ref()
                .unwrap()
                .lut()
                .id()
        });
        paint_until(&mut harness, positive_ready);
        harness.read(|editor| {
            assert_eq!(
                (
                    editor.document.accepted().project.input.film_baseline(),
                    editor.photo_settings()
                ),
                baseline
            )
        });
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .lut
                    .as_ref()
                    .unwrap()
                    .lut()
                    .id(),
                accepted
            )
        });
        harness.enter(|editor, cx| editor.begin_test_picker(PickerCase::Gamma, cx));
        harness.step();
        paint_until(&mut harness, positive_ready);
        harness.read(|editor| {
            let paint = editor.displayed_frame().unwrap();
            let view = paint.view();
            assert_eq!(view.look_resources()[0].id(), accepted);
        });
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .lut
                    .as_ref()
                    .unwrap()
                    .lut()
                    .id(),
                accepted
            )
        });
        harness.get_by_label("Cancel").click();
        harness.step();
        paint_until(&mut harness, |editor| {
            editor.test_pick().is_none() && positive_ready(editor)
        });
        harness.read(|editor| {
            assert_eq!(
                (
                    editor.document.accepted().project.input.film_baseline(),
                    editor.photo_settings()
                ),
                baseline
            )
        });
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .project
                    .rendering
                    .lut
                    .as_ref()
                    .unwrap()
                    .lut()
                    .id(),
                accepted
            )
        });
        choose(&mut harness, "None");
        paint_until(&mut harness, positive_ready);
        harness.read(|editor| assert!(editor.document.accepted().project.rendering.lut.is_none()));
    });
}

#[test]
fn measurement_pickers_keep_the_selected_look_without_reframing_the_photo() {
    fixture_editor(|mut h, _| {
        let asset = constant_asset(0.4);
        let label = asset.name().to_owned();
        let id = asset.id();
        h.update(|editor| editor.document.rendering.session.library.remember(asset));
        choose(&mut h, &label);
        paint_until(&mut h, positive_ready);
        for (size, width) in [
            (egui::vec2(1100., 800.), 315.),
            (egui::vec2(800., 600.), 270.),
        ] {
            set_layout(&mut h, size, width);
            for kind in [
                PickerCase::Dmin,
                PickerCase::Gamma,
                PickerCase::FilmWb,
                PickerCase::Wb,
            ] {
                stage(
                    &mut h,
                    if kind == PickerCase::Wb {
                        "Photo"
                    } else {
                        "Conversion"
                    },
                );
                paint_until(&mut h, |editor| {
                    let working = &editor.document.view().preview().working;
                    working.idle()
                        && positive_ready(editor)
                        && editor.displayed_frame().is_some_and(|painted| {
                            working
                                .displayed
                                .as_ref()
                                .is_some_and(|view| Arc::ptr_eq(view, painted.view()))
                        })
                });
                let (view, composition, viewport, revision) = h.read(|editor| {
                    (
                        editor.displayed_frame().unwrap().view().clone(),
                        editor.canvas_layout().unwrap().0.composition,
                        editor.document.view().viewport(),
                        editor.document.view().revision(),
                    )
                });
                picking::open(&mut h, kind);
                h.render().unwrap();
                h.read(|editor| {
                    assert_eq!(editor.test_pick(), Some(kind.display()));
                    assert!(!editor.document.view().showing_source());
                    assert_eq!(view.look_resources()[0].id(), id);
                    assert!(Arc::ptr_eq(editor.displayed_frame().unwrap().view(), &view));
                    assert_eq!(editor.document.view().revision(), revision);
                    assert_eq!(editor.canvas_layout().unwrap().0.composition, composition);
                    assert_eq!(editor.document.view().viewport(), viewport);
                });
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
                    .click();
                h.step();
            }
        }
    });
}
