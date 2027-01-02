use super::*;
use crate::rendering::preview::PhotographRequest;
mod source_working;
mod underlay;

pub(super) fn enter_numeric(harness: &mut Harness<'_, Editor>, label: &str, text: &str) {
    let role = egui::accesskit::Role::SpinButton;
    scroll_to_control(harness, role, label);
    harness.get_by_role_and_label(role, label).click();
    harness.step();
    assert!(
        harness
            .get_by_role_and_label(role, label)
            .accesskit_node()
            .is_focused(),
        "{label:?} must own numeric input"
    );
    harness.event(egui::Event::Text(text.into()));
    harness.event(egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.step();
}

fn imported_roll<R>(
    test: impl FnOnce(Harness<'_, Editor>, Rc<RefCell<FloatCapture>>, tempfile::TempDir) -> R,
) -> R {
    let directory = tempfile::tempdir().unwrap();
    let second_patches = directory.path().join("second-patches.dng");
    let photo = directory.path().join("working-photo.dng");
    std::fs::copy(fixture("patches.dng"), &second_patches).unwrap();
    std::fs::copy(fixture("roll-0.dng"), &photo).unwrap();
    editor_harness(|mut harness, capture| {
        harness.enter(|editor, cx| {
            editor.add_raws(vec![fixture("patches.dng"), second_patches, photo], cx)
        });
        wait_opened_photo(&mut harness);
        test(harness, capture, directory)
    })
}

pub(super) fn calibrated_workflow<R>(
    test: impl FnOnce(Harness<'_, Editor>, Rc<RefCell<FloatCapture>>, tempfile::TempDir) -> R,
) -> R {
    imported_roll(|mut harness, capture, directory| {
        let photo = directory.path().join("working-photo.dng");
        harness.enter(|editor, cx| {
            let id = editor.document.accepted().find_photo(&photo).unwrap();
            let mut edit = editor.edit_project("Fixture grade").unwrap();
            edit.update(|project| {
                project.set_dmin(Some([3000. / 4031.; 3]));
                project.set_gamma(0.75);
                let layers = project
                    .photo_mut(id)
                    .unwrap()
                    .adjustment_layers
                    .as_mut()
                    .unwrap();
                layers
                    .edit(layers.records()[0].id, |layer| {
                        layer.grade.exposure = 0.5;
                        layer.grade.wb = Balance {
                            warmth: 0.1,
                            tint: -0.05,
                        };
                    })
                    .unwrap();
            })
            .unwrap();
            editor.commit_project(edit).unwrap();
            editor.browse_photo(id, cx);
        });
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(document::same_path(
                editor.document.view().loaded().unwrap().key().path(),
                &photo
            ));
            assert!(!editor.document.view().showing_source());
        });
        stage(&mut harness, "Photo");
        test(harness, capture, directory)
    })
}

pub(super) fn wait_settled(harness: &mut Harness<'_, Editor>) {
    wait_for(harness, |e| {
        if let Some(state) = e.document.flat_edit() {
            let state = state.borrow();
            let Some(reference) = &state.reference else {
                return false;
            };
            let working = &reference.preview.working;
            assert!(working.error().is_none(), "{:?}", working.error());
            return !working.updating
                && working.displayed.as_ref().is_some_and(|view| {
                    view.target() == e.document.target()
                        && working
                            .capture()
                            .is_some_and(|capture| view.matches_photograph(capture))
                        && Some(view.frame()) == working.current_frame()
                });
        }
        if e.document.view().revision().is_none() {
            return false;
        }
        let expected =
            if e.document.view().showing_source() || e.document.analysis_review().is_some() {
                let correction = e.correction();
                let map = correction
                    .map()
                    .filter(|_| !e.document.flat.preview_bypassed() && correction.error().is_none())
                    .cloned();
                PhotographRequest::inspection(
                    e.source_parameters(e.document.view().viewing().exposure)
                        .unwrap(),
                )
                .unwrap()
                .with_inspection_correction(map)
            } else {
                let mut recipe = e.expected_preview().unwrap();
                if e.document.flat.preview_bypassed() {
                    recipe.neutral.source.set_correction(None);
                }
                PhotographRequest::Recipe(Arc::new(recipe))
            };
        let working = &e.document.view().preview().working;
        !working.updating
            && working.displayed.as_ref().is_some_and(|view| {
                view.matches_photograph(&expected) && view.target() == e.document.target()
            })
    });
}

#[test]
fn reopened_source_uses_daylight_in_both_targets_without_idle_refinement() {
    let directory = tempfile::tempdir().unwrap();
    editor_harness_with_thumbnails(true, |mut harness, capture| {
        harness.enter(|editor, cx| editor.add_raws(vec![fixture("patches.dng")], cx));
        wait_opened_photo(&mut harness);
        harness.read(|editor| {
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            );
            assert!(editor.document.accepted().project.input.is_negative());
            assert!(
                editor
                    .document
                    .accepted()
                    .exposure_slot(editor.document.view().id().unwrap())
                    .get()
                    .is_none()
            );
        });
        let path = directory.path().join("source.antitone.json");
        let saved = harness.read(|editor| {
            editor
                .document
                .accepted()
                .save(&path, crate::project::Save::New)
                .unwrap()
        });
        harness.update(|editor| editor.document.install(saved));
        let project = harness
            .read(|editor| crate::editor::tests::project_for_save(&editor.document.capture()));
        open_project(&mut harness, path);
        wait_for(&mut harness, |e| !e.interaction_blocked());
        harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
        harness.read(|editor| assert!(editor.document.view().showing_source()));
        harness.read(|editor| assert!(editor.calibration().is_none()));
        let scan = LoadedCapture::open(&fixture("patches.dng")).unwrap();
        let camera = CameraReference::new(&scan, fixture_evaluation(), &fixture_gpu().1).unwrap();
        let daylight = scan.info().transforms.daylight.unwrap();
        stage(&mut harness, "Rendering");
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            select_target(&mut harness, target);
            let target_output = display_reference(&harness, target);
            for ev in [0.0_f64, 2.] {
                harness
                    .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
                    .click();
                harness.step();
                enter_numeric(&mut harness, "Exposure", &ev.to_string());
                harness
                    .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
                    .click();
                harness.step();
                harness.read(|editor| assert_eq!(editor.document.view().viewing().exposure, ev));
                wait_settled(&mut harness);
                for phase in 0..2 {
                    if phase == 1 {
                        std::thread::sleep(Duration::from_millis(300));
                        harness.step();
                    }
                    harness.render().unwrap();
                    let geometry = harness.read(|editor| editor.canvas_layout().unwrap().0);
                    let output = capture.borrow();
                    for [x, y] in [[96, 32], [32, 160], [224, 32]] {
                        let point = geometry.screen_point(egui::pos2(x as f32, y as f32));
                        let pixel = output.pixels[point.y.floor() as usize
                            * output.size[0] as usize
                            + point.x.floor() as usize];
                        // Inspection applies the viewing white and one-stop display convention once.
                        let working = daylight * camera.sample([x, y]).unwrap() * (2. * ev.exp2());
                        let linear = target.linear_to_srgb() * target_output(working);
                        for c in 0..3 {
                            let value = linear[c].abs();
                            let expected = linear[c].signum()
                                * if value <= 0.0031308 {
                                    value * 12.92
                                } else {
                                    1.055 * value.powf(1. / 2.4) - 0.055
                                };
                            assert!(pixel[c].is_finite());
                            assert!(
                                (f64::from(pixel[c]) - expected).abs() <= 0.001,
                                "{target:?}, EV {ev}: {pixel:?} vs {expected}"
                            );
                        }
                    }
                }

                let mut expected = project.clone();
                expected.rendering.display_target = target;
                harness.read(|editor| assert_eq!(editor.document.accepted().project, expected));
            }
            wait_for(&mut harness, |e| {
                e.document
                    .thumbnails
                    .ready_count(&e.document.accepted(), target)
                    == 1
            });
        }
    });
}

#[test]
fn calibration_grade_source_inspection_and_native_pixel_picker_exit_use_widgets() {
    imported_roll(|mut harness, capture, _directory| {
        harness.read(|editor| {
            assert!(
                editor.document.view().loaded().is_some(),
                "{}",
                editor.status
            )
        });
        harness.read(|editor| assert!(editor.calibration().is_none()));
        let name = "patches.dng";
        let action = "Pick Dmin (film base)";
        let point = egui::pos2(32., 32.);
        harness.get_by_label(name).click();
        harness.step();
        wait_for(&mut harness, |e| !e.document.view().loading());
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .view()
                    .loaded()
                    .unwrap()
                    .key()
                    .path()
                    .file_name()
                    .unwrap(),
                name
            )
        });
        if !harness.read(|editor| editor.document.view().showing_source()) {
            harness.get_by_label("View source").click();
            harness.step();
        }
        harness.get_by_label(action).scroll_to_me();
        harness.try_run_realtime().unwrap();
        harness.get_by_label(action).click();
        harness.step();
        wait_for(&mut harness, |editor| editor.test_pick().is_some());
        assert!(harness.get_by_label("Apply").accesskit_node().is_disabled());
        // Keep the support inside the uniform swatch, including the demosaicer's
        // neighbours: the authored 32-pixel ramps can influence selection edges.
        let layout = harness.read(|editor| editor.canvas_layout().unwrap().0);
        let first = layout.screen_point(point - egui::vec2(8., 8.));
        let last = layout.screen_point(point + egui::vec2(8., 8.));
        harness.hover_at(first);
        harness.event(egui::Event::PointerButton {
            pos: first,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.hover_at(last);
        harness.step();
        harness.event(egui::Event::PointerButton {
            pos: last,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.get_by_label("Apply").click();
        harness.step();
        wait_for(&mut harness, |editor| {
            editor.dmin().is_some()
                && !editor.interaction_blocked()
                && !editor.document.view().loading()
        });
        let measured = harness.read(|editor| {
            assert!(editor.test_pick().is_none());
            editor.dmin().unwrap()
        });
        assert!((measured - DVec3::splat(3000. / 4031.)).abs().max_element() <= 2. / 65535.);
        harness.read(|editor| {
            assert!(editor.calibration().is_some());
            assert!(!editor.document.view().showing_source());
        });
        harness.get_by_label("working-photo.dng").click();
        harness.step();
        wait_for(&mut harness, |e| !e.document.view().loading());
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .view()
                    .loaded()
                    .unwrap()
                    .key()
                    .path()
                    .file_name()
                    .unwrap(),
                "working-photo.dng"
            )
        });
        harness.read(|editor| assert!(!editor.document.view().showing_source()));
        enter_numeric(&mut harness, "Gamma", "0.75");
        harness.read(|editor| assert_eq!(editor.gamma(), 0.75, "{}", editor.status));
        stage(&mut harness, "Photo");
        enter_numeric(&mut harness, "Exposure", "0.5");
        harness
            .read(|editor| assert_eq!(editor.photo_settings().exposure, 0.5, "{}", editor.status));
        enter_numeric(&mut harness, "Warmth", "0.1");
        enter_numeric(&mut harness, "Tint", "-0.05");
        harness.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.5));
        harness.read(|editor| {
            assert_eq!(
                editor.photo_settings().wb,
                Balance {
                    warmth: 0.1,
                    tint: -0.05
                }
            )
        });
        harness.read(|editor| assert!(!editor.document.view().showing_source()));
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
                    "workflow-positive-srgb-offscreen"
                } else {
                    "workflow-positive-p3-offscreen"
                },
            );
        }
        let project = harness.read(|editor| editor.document.accepted().project.clone());
        harness.get_by_label("View source").click();
        harness.step();
        harness.read(|editor| assert!(editor.document.view().showing_source()));
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
            .click();
        harness.step();
        harness.step();
        enter_numeric(&mut harness, "Exposure", "2");
        harness.read(|editor| assert_eq!(editor.document.view().viewing().exposure, 2.));
        harness
            .get_by_role_and_label(egui::accesskit::Role::Button, "Source inspection")
            .click();
        harness.step();
        let header = crate::raw::capture::inspect(&fixture("roll-0.dng")).unwrap();
        let info = crate::capture::CaptureInfo::from(&header);
        let working = info.transforms.daylight.unwrap() * DVec3::splat(8. * 3000. / 4031.);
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
            let point = harness.read(|editor| {
                editor
                    .canvas_layout()
                    .unwrap()
                    .0
                    .screen_point(egui::pos2(32., 32.))
            });
            let output = capture.borrow();
            let pixel = output.pixels
                [point.y.floor() as usize * output.size[0] as usize + point.x.floor() as usize];
            let linear = target.linear_to_srgb() * display_reference(&harness, target)(working);
            for c in 0..3 {
                let value = linear[c].abs();
                let expected = linear[c].signum()
                    * if value <= 0.0031308 {
                        value * 12.92
                    } else {
                        1.055 * value.powf(1. / 2.4) - 0.055
                    };
                assert!(
                    (f64::from(pixel[c]) - expected).abs() <= 0.001,
                    "{pixel:?} vs {expected}"
                );
            }
            let mut expected = project.clone();
            expected.rendering.display_target = target;
            harness.read(|editor| assert_eq!(editor.document.accepted().project, expected));
            save_capture(
                &png,
                if target == OutputTarget::Srgb {
                    "workflow-source-srgb-offscreen"
                } else {
                    "workflow-source-p3-offscreen"
                },
            );
        }
        harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
        harness.read(|editor| {
            let input = assert_native_scope(editor);
            let paint = editor.displayed_frame().unwrap();
            assert!(input.capture().is_inspection());
            assert!(paint.view().matches_photograph(input.capture()));
        });
        harness.get_by_label("View source").click();
        harness.step();
        harness.read(|editor| assert!(!editor.document.view().showing_source()));
        set_layout(&mut harness, egui::vec2(800., 600.), 315.);
        harness.get_by_label("100%").click();
        harness.step();
        harness.read(|editor| assert_eq!(editor.document.view().viewport().zoom, Some(1.)));
        wait_settled(&mut harness);
        let frame = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .displayed
                .as_ref()
                .unwrap()
                .frame()
        });
        for c in 0..2 {
            assert!(
                ((frame.max.0[c] - frame.min.0[c]) - f64::from(frame.output[c])).abs() < 1e-4,
                "100% retains one source-frame pixel per physical display pixel"
            );
        }
        harness.read(|editor| {
            assert!(
                frame.bounds().unwrap().width
                    < editor.document.view().loaded().unwrap().area().width
            )
        });
        let png = harness.render().unwrap();
        save_capture(&png, "workflow-native-p3-offscreen");
        let selected = harness.read(|editor| editor.document.view().id());
        picking::open(&mut harness, PickerCase::Dmin);
        wait_for(&mut harness, |editor| editor.test_pick().is_some());
        harness.read(|editor| assert_eq!(editor.test_pick(), Some(PickerCase::Dmin.display())));
        harness.read(|editor| assert!(editor.test_pick_region().is_none()));
        harness.read(|editor| assert_eq!(editor.document.view().id(), selected));
        assert!(harness.get_by_label("Apply").accesskit_node().is_disabled());
        harness.step();
        assert!(
            !harness
                .get_by_label("patches.dng")
                .accesskit_node()
                .is_disabled()
        );
        harness.get_by_label("Cancel").click();
        harness.step();
        wait_for(&mut harness, |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        harness.read(|editor| assert_eq!(editor.document.view().id(), selected));
        harness.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .view()
                    .loaded()
                    .unwrap()
                    .key()
                    .path()
                    .file_name()
                    .unwrap(),
                "working-photo.dng"
            )
        });
        harness.read(|editor| assert_eq!(editor.document.view().viewport().zoom, Some(1.)));
        harness.read(|editor| assert!(!editor.document.view().showing_source()));
        harness.read(|editor| assert!(editor.test_pick().is_none()));
        harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
        harness.read(|editor| assert!(editor.preference_store.is_none()));
        harness.step();
        assert!(
            !harness
                .get_by_label("patches.dng")
                .accesskit_node()
                .is_disabled()
        );
        harness.get_by_label("patches.dng").click();
        harness.step();
        wait_for(&mut harness, |e| {
            !e.interaction_blocked() && !e.document.view().loading()
        });
        let reference = harness.read(|editor| {
            let reference = editor
                .document
                .accepted()
                .find_photo(&fixture("patches.dng"));
            assert_eq!(editor.document.view().id(), reference);
            assert_eq!(
                editor.document.view().loaded().unwrap().key().file(),
                &crate::capture::FileKey::new(&fixture("patches.dng"))
            );
            reference
        });
        picking::open(&mut harness, PickerCase::Dmin);
        wait_for(&mut harness, |editor| editor.test_pick().is_some());
        harness.read(|editor| assert_eq!(editor.document.view().id(), reference));
        harness.get_by_label("Cancel").click();
        harness.step();
        harness.read(|editor| {
            assert_eq!(editor.document.view().id(), reference);
            assert!(editor.test_pick().is_none());
            assert_eq!(editor.document.accepted().project, project);
        });
        wait_settled(&mut harness);
    });
}

fn warm_regraded_view(harness: &mut Harness<'_, Editor>) {
    let resident = |editor: &Editor| {
        let view = &editor.document.view().preview().working;
        view.support_ready() && view.idle() && !view.preparing()
    };
    wait_for(harness, resident);
    // The first edit must display from resident detail while new acquisition is blocked.
    // Later regrades can then be compared as consumers of the same materialized input.
    let _hold = crate::background::testing::pause();
    enter_numeric(harness, "Exposure", "0.625");
    harness.read(|editor| assert_eq!(editor.photo_settings().exposure, 0.625));
    wait_settled(harness);
    wait_for(harness, resident);
}

#[test]
fn physical_view_local_edits_use_current_input_and_clear_recovered_render_errors() {
    use crate::{
        adjustment_layers::{AdjustmentLayer, AdjustmentLayerCoverage},
        geometry::SourcePoint,
        project::AdjustmentLayers,
    };
    calibrated_workflow(|mut harness, _capture, _directory| {
        warm_regraded_view(&mut harness);
        harness.render().unwrap();
        let initial = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .displayed
                .clone()
                .unwrap()
        });
        let photo_id = harness.read(|editor| editor.document.view().id().unwrap());
        let original_pixels = harness.read(|editor| editor.document.view().loaded().unwrap());
        let area = harness.read(|editor| editor.document.view().loaded().unwrap().area());
        let mut layers = AdjustmentLayers::default();
        for exposure in [0.5, -0.25] {
            layers
                .add(
                    format!("Local {exposure}"),
                    AdjustmentLayer {
                        mask: AdjustmentLayerCoverage::Linear {
                            start: SourcePoint([f64::from(area.x), f64::from(area.y)]),
                            end: SourcePoint([
                                f64::from(area.x + area.width),
                                f64::from(area.y + area.height),
                            ]),
                        },
                        grade: GradeSettings {
                            exposure,
                            ..Default::default()
                        },
                        enabled: true,
                        invert: false,
                        strength: 0.5,
                    },
                )
                .unwrap();
        }
        for edit in 0..4 {
            match edit {
                1 => layers
                    .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.75)
                    .unwrap(),
                2 => layers
                    .move_relative(layers.records()[1].id, layers.records()[0].id, false)
                    .unwrap(),
                3 => {
                    layers.remove(layers.records()[0].id).unwrap();
                }
                _ => (),
            }
            let input = harness.update(|editor| {
                editor
                    .document
                    .fixture()
                    .project
                    .photo_mut(photo_id)
                    .unwrap()
                    .adjustment_layers = Some(layers.clone());
                serde_json::to_value(&editor.document.accepted().project).unwrap();
                editor.document.view().photograph().unwrap()
            });
            harness.step();
            harness.render().unwrap();
            harness.read(|editor| {
                let working = &editor.document.view().preview().working;
                assert!(working.error().is_none(), "{:?}", working.error());
                let displayed = working.displayed.as_ref().unwrap();
                assert!(same_detail(editor, displayed, &initial));
                assert_eq!(displayed.capture().recipe().unwrap().as_ref(), &input);
                assert!(!working.preparing());
                let ready = editor.document.view().loaded().unwrap();
                assert!(
                    std::sync::Arc::ptr_eq(&original_pixels, &ready),
                    "layer edits must keep the original native pixels"
                );
            });
        }
        harness.enter(|editor, cx| {
            let mut bad = editor.document.view().photograph().unwrap();
            // A capture for a different camera basis must never publish over live detail.
            let mut incompatible = editor
                .document
                .view()
                .loaded()
                .unwrap()
                .key()
                .capture_info()
                .unwrap()
                .clone();
            incompatible.transforms.unity.x_axis.x *= 1.01;
            bad.neutral.source = crate::source_recipe::SourceRecipe::supplied_capture(
                incompatible,
                bad.neutral.source.correction().cloned(),
            );
            let bad = PhotographRequest::Recipe(Arc::new(bad));
            let (layout, _) = editor.canvas_layout().unwrap();
            let viewer = editor.document.view();

            let context = egui::Context::default();
            let output = context.run_ui(Default::default(), |ui| {
                let response = ui.allocate_rect(layout.canvas, egui::Sense::hover());
                let canvas = crate::canvas::Canvas::new(
                    ui,
                    &response,
                    None,
                    editor.display.destination(editor.document.target()),
                );
                let result = viewer.image(&canvas, layout.view(), bad.clone(), &cx.executor());
                assert!(result.is_err() || viewer.failure(true).is_some());
            });
            output.drop_without_applying_deltas();
            if let Some(shown) = &viewer.preview().working.displayed {
                assert!(same_detail(editor, shown, &initial));
            }
        });
        harness.step();
        harness.render().unwrap();
        harness.read(|editor| assert!(editor.document.view().preview().working.error().is_none()));
        harness.read(|editor| {
            let working = &editor.document.view().preview().working;
            let shown = working.displayed.as_ref().unwrap();
            assert!(same_detail(editor, shown, &initial));
            let expected = editor.document.view().photograph().unwrap();
            assert_eq!(shown.capture().recipe().unwrap().as_ref(), &expected);
        });
    });
}

#[test]
fn physical_view_global_widgets_keep_detail_through_edits_idle_and_target_switching() {
    calibrated_workflow(|mut harness, _, _directory| {
        harness.update(|editor| editor.scopes.visible = true);
        warm_regraded_view(&mut harness);
        harness.render().unwrap();
        let first = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .displayed
                .clone()
                .expect("working view")
        });
        harness.read(|editor| {
            assert!(
                editor.document.view().preview().fallback.demand().is_none(),
                "scopes must not recreate unused provisional storage after accepted working presentation"
            );
        });
        stage(&mut harness, "Photo");
        for (label, value) in [
            ("Exposure", "1.1"),
            ("Warmth", "-0.2"),
            ("Tint", "0.15"),
            ("Contrast", "1.3"),
            ("Saturation", "1.4"),
        ] {
            enter_numeric(&mut harness, label, value);
            harness.render().unwrap();
            harness.read(|editor| {
                let preview = editor.document.view().preview();
                let current = preview.working.displayed.as_ref().unwrap();
                assert!(
                    same_detail(editor, current, &first),
                    "{label} must not reacquire or demote source detail"
                );
                let working = &preview.working;
                assert!(!working.preparing());
                assert!(preview.fallback.demand().is_none());
                assert!(current.matches_photograph(working.capture().unwrap()));
            });
        }
        harness
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
            .scroll_to_me();
        harness.try_run_realtime().unwrap();
        let slider = harness
            .get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
            .rect();
        let start = slider.left_center() + egui::vec2(8., 0.);
        harness.hover_at(start);
        harness.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        let mut exposures = Vec::new();
        for n in 0..12 {
            harness.hover_at(start + egui::vec2((slider.width() - 16.) * n as f32 / 11., 0.));
            harness.step();
            harness.render().unwrap();
            harness.read(|editor| {
                let preview = editor.document.view().preview();
                let view = preview.working.displayed.as_ref().unwrap();
                assert!(
                    same_detail(editor, view, &first),
                    "dragging must not switch detail levels"
                );
                let working = &preview.working;
                assert!(!working.preparing());
                assert!(view.matches_photograph(working.capture().unwrap()));
                assert!(
                    preview.fallback.demand().is_none(),
                    "dragging/scopes must not allocate a second presentation path"
                );
                exposures.push(editor.photo_settings().exposure);
            });
        }
        let end = slider.right_center() - egui::vec2(8., 0.);
        harness.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
        harness.render().unwrap();
        assert!(exposures.last().unwrap() > exposures.first().unwrap());
        let edited = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .displayed
                .clone()
                .unwrap()
        });
        wait_settled(&mut harness);
        harness.render().unwrap();
        harness.read(|editor| {
            assert!(
                Arc::ptr_eq(
                    &edited,
                    editor
                        .document
                        .view()
                        .preview()
                        .working
                        .displayed
                        .as_ref()
                        .unwrap()
                ),
                "idle must not replace the working view"
            )
        });
        stage(&mut harness, "Rendering");
        select_target(&mut harness, OutputTarget::Srgb);
        wait_for(&mut harness, |editor| {
            let working = &editor.document.view().preview().working;
            working
                .displayed
                .as_ref()
                .is_some_and(|frame| frame.target() == OutputTarget::Srgb)
        });
        harness.render().unwrap();
        let srgb = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .displayed
                .clone()
                .unwrap()
        });
        harness.read(|editor| {
            assert!(same_detail(editor, &srgb, &edited));
            assert!(srgb.matches_photograph(edited.capture()));
            assert_eq!(srgb.target(), OutputTarget::Srgb);
            assert!(!editor.document.view().preview().working.preparing());
        });
        wait_settled(&mut harness);

        assert!(
            harness
                .query_by_label("Original-resolution reference")
                .is_none()
        );
        harness.read(|editor| {
            let paint = editor.displayed_frame().unwrap();
            let working = &editor.document.view().preview().working;
            assert!(Arc::ptr_eq(
                paint.view(),
                working.displayed.as_ref().unwrap()
            ));
            let input = assert_native_scope(editor);
            assert_eq!(input.target(), OutputTarget::Srgb);
            assert!(srgb.matches_photograph(input.capture()));
        });
        harness.get_by_label("100%").click();
        harness.step();
        wait_for(&mut harness, |e| {
            e.document.view().preview().working.support_ready()
        });
        harness.render().unwrap();
        let navigated = harness.read(|editor| {
            editor
                .document
                .view()
                .preview()
                .working
                .displayed
                .clone()
                .unwrap()
        });
        assert_ne!(
            navigated.frame(),
            srgb.frame(),
            "100% must acquire a new sampling frame"
        );
        harness.read(|editor| {
            let working = &editor.document.view().preview().working;
            assert_eq!(Some(navigated.frame()), working.current_frame());
            assert!(Arc::ptr_eq(&navigated, working.regional().unwrap()));
        });
        harness.update(|editor| {
            editor.set_cache_limits(cache_limits::CacheLimits {
                cpu_bytes: 0,
                gpu_bytes: 0,
            })
        });
        harness.step();
        harness.render().unwrap();

        harness.read(|editor| {
            assert!(
                Arc::ptr_eq(
                    editor
                        .document
                        .view()
                        .preview()
                        .working
                        .displayed
                        .as_ref()
                        .unwrap(),
                    &navigated
                ),
                "mandatory working detail survives zero optional retention"
            )
        });
    });
}

fn open_scope_settings(harness: &mut Harness<'_, Editor>, name: &str) {
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, name)
        .click();
    harness.run_steps(2);
}

fn key(harness: &mut Harness<'_, Editor>, key: egui::Key) {
    harness.key_press(key);
    harness.step();
}

pub(super) fn select_scope(harness: &mut Harness<'_, Editor>, plot: crate::scopes::Plot) {
    use crate::scopes::Plot;
    let (name, options) = match plot {
        Plot::Vector => ("Vectorscope", Some(("Vectorscope settings", "Display"))),
        Plot::SceneVector => ("Vectorscope", Some(("Vectorscope settings", "Scene"))),
        Plot::Balance => ("Balance", None),
        Plot::Rgb => ("Waveform", Some(("Waveform settings", "RGB"))),
        Plot::Luma => ("Waveform", Some(("Waveform settings", "Luma"))),
    };
    harness
        .get_by_role_and_label(egui::accesskit::Role::RadioButton, name)
        .click();
    harness.step();
    harness.step();
    if let Some((settings, choice)) = options {
        open_scope_settings(harness, settings);
        harness
            .get_by_role_and_label(egui::accesskit::Role::RadioButton, choice)
            .click();
        harness.run_steps(2);
        key(harness, egui::Key::Escape);
    }
    harness.read(|editor| assert_eq!(editor.scopes.settings(editor.document.target()).plot, plot));
}

fn scope_trace_regions(
    harness: &Harness<'_, Editor>,
) -> impl Iterator<Item = (egui::Rect, egui::Rect)> {
    let heading = harness.get_by_label("Scopes").rect();
    let right = harness.ctx.content_rect().right();
    harness.output().shapes.iter().filter_map(move |shape| {
        let egui::Shape::Callback(callback) = &shape.shape else {
            return None;
        };
        let rect = callback.rect;
        (rect.left() >= heading.left() && rect.right() <= right && rect.top() > heading.bottom())
            .then_some((rect, shape.clip_rect))
    })
}

#[test]
fn compact_scope_header_fits_and_disclosure_preserves_state_at_both_densities() {
    tools::calibrated_harness(|mut harness| {
        let project = harness.read(|editor| editor.document.accepted().project.clone());
        let source = harness.read(|editor| editor.document.view().id());
        for scale in [1., 2.] {
            harness
                .input_mut()
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            harness.step();
            for (layout, size, width) in [
                ("normal", egui::vec2(1100., 800.), 315.),
                ("narrow", egui::vec2(800., 600.), 270.),
            ] {
                set_layout(&mut harness, size, width);
                wait_settled(&mut harness);
                for plot in [
                    crate::scopes::Plot::Vector,
                    crate::scopes::Plot::SceneVector,
                    crate::scopes::Plot::Balance,
                    crate::scopes::Plot::Rgb,
                    crate::scopes::Plot::Luma,
                ] {
                    select_scope(&mut harness, plot);
                    let header = harness.get_by_label("Scopes");
                    assert_eq!(header.accesskit_node().data().is_expanded(), Some(true));
                    let heading = header.rect();
                    let vector = harness.get_by_label("Vectorscope");
                    let waveform = harness.get_by_label("Waveform");
                    let balance = harness.get_by_label("Balance");
                    let is_vector = plot.is_vector();
                    let is_balance = plot == crate::scopes::Plot::Balance;
                    for (button, selected) in [
                        (&vector, is_vector),
                        (&balance, is_balance),
                        (&waveform, !is_vector && !is_balance),
                    ] {
                        assert_eq!(
                            button.accesskit_node().toggled(),
                            Some(if selected {
                                egui::accesskit::Toggled::True
                            } else {
                                egui::accesskit::Toggled::False
                            })
                        );
                    }
                    assert!(vector.rect().right() <= balance.rect().left());
                    assert!(balance.rect().right() <= waveform.rect().left());
                    let selector = vector.rect().union(waveform.rect());
                    assert!(heading.left() >= size.x - width);
                    assert!(!heading.intersects(selector));
                    assert!(selector.right() <= size.x);
                    let name = if is_vector {
                        "Vectorscope settings"
                    } else if is_balance {
                        "Balance settings"
                    } else {
                        "Waveform settings"
                    };
                    let settings = harness
                        .get_by_role_and_label(egui::accesskit::Role::Button, name)
                        .rect();
                    assert!(heading.right() <= settings.left());
                    assert!(settings.right() < selector.left());
                    harness.event(egui::Event::PointerGone);
                    harness.step();
                    harness.render().unwrap();
                    wait_for(&mut harness, |editor| {
                        let input = editor.scope_request().unwrap();
                        let settings = crate::scopes::Settings {
                            target: editor.document.target(),
                            plot,
                            amplification: 1,
                        };
                        editor.scopes.status(&input, settings) == Some(Ok(()))
                    });
                    let png = harness.render().unwrap();
                    let mut traces = scope_trace_regions(&harness);
                    let (trace, plot_rect) =
                        traces.next().expect("scope callback below its header");
                    if is_balance {
                        let (tint, clip) = traces.next().expect("second balance row");
                        assert_eq!(clip, plot_rect);
                        assert!(plot_rect.contains_rect(tint));
                        assert_eq!(trace.x_range(), tint.x_range());
                        assert!(trace.bottom() < tint.top());
                    }
                    assert!(traces.next().is_none());
                    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                    assert!(viewport.contains_rect(plot_rect));
                    assert!(plot_rect.contains_rect(trace));
                    if !is_vector {
                        let labels = if is_balance {
                            &["Warmth", "Tint", "−4", "0 EV", "+4", "±1.0", "±0.3"][..]
                        } else {
                            &["0", "100"][..]
                        };
                        for &label in labels {
                            let text = harness
                                .output()
                                .shapes
                                .iter()
                                .find_map(|shape| match &shape.shape {
                                    egui::Shape::Text(text)
                                        if shape.clip_rect == plot_rect
                                            && text.galley.job.text == label =>
                                    {
                                        Some(text)
                                    }
                                    _ => None,
                                })
                                .unwrap_or_else(|| panic!("missing scope label {label}"));
                            assert!(
                                plot_rect.contains_rect(text.visual_bounding_rect()),
                                "scope label {label} is clipped"
                            );
                        }
                    }
                    assert!(trace.top() > heading.bottom());
                    let stage = harness
                        .get_by_role_and_label(egui::accesskit::Role::Tab, "Conversion")
                        .rect();
                    assert!(viewport.contains_rect(stage));
                    assert!(stage.top() >= plot_rect.bottom());
                    if is_vector {
                        assert!((trace.width() - trace.height()).abs() < 0.01);
                        for label in ["Zoom in on vectorscope", "Zoom out on vectorscope"] {
                            let button = harness.get_by_label(label).rect();
                            assert!(plot_rect.contains_rect(button));
                            assert!(!trace.intersects(button));
                        }
                    } else {
                        assert!(harness.query_by_label("Zoom in on vectorscope").is_none());
                    }
                    save_capture(&png, &format!("scopes-compact-{layout}-{scale}x-{plot:?}"));
                }
                open_scope_settings(&mut harness, "Waveform settings");
                for label in ["RGB", "Luma", "Monochrome"] {
                    let rect = harness.get_by_label(label).rect();
                    assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(rect));
                }
                let png = harness.render().unwrap();
                save_capture(&png, &format!("scopes-settings-{layout}-{scale}x"));
                key(&mut harness, egui::Key::Escape);
                assert!(harness.query_by_label("Luma").is_none());
                select_scope(&mut harness, crate::scopes::Plot::Vector);
                let expanded = harness.get_by_label("Scopes").rect();
                let waveform = harness.get_by_label("Waveform").rect();
                harness.get_by_label("Scopes").focus();
                harness.step();
                key(&mut harness, egui::Key::Space);
                harness.read(|editor| assert!(!editor.scopes.visible));
                harness.read(|editor| assert!(!editor.preferences.scopes_visible));
                assert_eq!(
                    harness
                        .get_by_label("Scopes")
                        .accesskit_node()
                        .data()
                        .is_expanded(),
                    Some(false)
                );
                let collapsed = harness.get_by_label("Scopes").rect();
                assert_eq!(collapsed.left(), expanded.left());
                assert!(collapsed.contains_rect(waveform));
                assert!(harness.query_by_label("Vectorscope").is_none());
                assert!(collapsed.width() > expanded.width());
                let expand_at = collapsed.right_center() - egui::vec2(12., 0.);
                harness.hover_at(expand_at);
                harness.step();
                let png = harness.render().unwrap();
                save_capture(&png, &format!("scopes-collapsed-{layout}-{scale}x"));
                let reductions = harness.read(|editor| editor.scopes.reduction_count());
                for _ in 0..3 {
                    harness.step();
                    harness.render().unwrap();
                }
                harness.read(|editor| assert_eq!(editor.scopes.reduction_count(), reductions));
                for pressed in [true, false] {
                    harness.event(egui::Event::PointerButton {
                        pos: expand_at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    });
                    harness.step();
                }
                harness.step();
                harness.read(|editor| assert!(editor.scopes.visible));
                harness.read(|editor| assert!(editor.preferences.scopes_visible));
                key(&mut harness, egui::Key::Tab);
                assert!(harness.get_by_label("Vectorscope settings").is_focused());
                key(&mut harness, egui::Key::Space);
                for label in ["Display", "Scene", "Monochrome"] {
                    key(&mut harness, egui::Key::Tab);
                    assert!(harness.get_by_label(label).is_focused(), "{label}");
                    let rect = harness.get_by_label(label).rect();
                    assert!(egui::Rect::from_min_size(egui::Pos2::ZERO, size).contains_rect(rect));
                }
                key(&mut harness, egui::Key::Space);
                assert_eq!(
                    harness
                        .get_by_role_and_label(egui::accesskit::Role::CheckBox, "Monochrome")
                        .accesskit_node()
                        .toggled(),
                    Some(egui::accesskit::Toggled::True)
                );
                key(&mut harness, egui::Key::Space);
                key(&mut harness, egui::Key::Escape);
                assert!(harness.query_by_label("Scene").is_none());
                assert!(harness.get_by_label("Vectorscope settings").is_focused());
                key(&mut harness, egui::Key::Tab);
                assert!(harness.get_by_label("Vectorscope").is_focused());
                key(&mut harness, egui::Key::Tab);
                assert!(harness.get_by_label("Balance").is_focused());
                key(&mut harness, egui::Key::Tab);
                assert!(harness.get_by_label("Waveform").is_focused());
                key(&mut harness, egui::Key::Space);
                harness.step();
                harness.read(|editor| {
                    assert_eq!(
                        editor.scopes.settings(editor.document.target()).plot,
                        crate::scopes::Plot::Luma
                    );
                });
                harness.get_by_label("Waveform settings").focus();
                harness.step();
                key(&mut harness, egui::Key::Space);
                assert!(harness.query_by_label("Luma").is_some());
                key(&mut harness, egui::Key::Escape);
                assert!(harness.query_by_label("Luma").is_none());
                harness.read(|editor| assert_eq!(editor.document.accepted().project, project));
                harness.read(|editor| assert_eq!(editor.document.view().id(), source));
            }
        }
    });
}

#[test]
fn monochrome_repaints_each_instrument_without_reducing_again_or_changing_rgb() {
    use crate::scopes::Plot;
    use egui::accesskit::{Role, Toggled};

    fn traces(harness: &mut Harness<'_, Editor>) -> Vec<image::RgbaImage> {
        harness.event(egui::Event::PointerGone);
        scope_binding::wait_native_scope(harness);
        let png = harness.render().unwrap();
        scope_trace_regions(harness)
            .map(|(rect, _)| {
                let rect = rect * harness.output().pixels_per_point;
                image::imageops::crop_imm(
                    &png,
                    rect.left() as u32,
                    rect.top() as u32,
                    rect.width() as u32,
                    rect.height() as u32,
                )
                .to_image()
            })
            .collect()
    }

    fn coloured_pixels(image: &image::RgbaImage) -> usize {
        image
            .pixels()
            .filter(|pixel| pixel[0] != pixel[1] || pixel[1] != pixel[2])
            .count()
    }

    tools::calibrated_harness(|mut harness| {
        wait_settled(&mut harness);
        let project = harness.read(|editor| editor.document.accepted().project.clone());
        select_scope(&mut harness, Plot::Rgb);
        let rgb = traces(&mut harness);
        assert_eq!(rgb.len(), 1);
        for (plot, launcher, initial) in [
            (Plot::Luma, "Waveform settings", Toggled::False),
            (Plot::Vector, "Vectorscope settings", Toggled::False),
            (Plot::Balance, "Balance settings", Toggled::False),
            (Plot::SceneVector, "Vectorscope settings", Toggled::True),
        ] {
            select_scope(&mut harness, plot);
            let before = traces(&mut harness);
            assert_eq!(before.len(), if plot == Plot::Balance { 2 } else { 1 });
            let reductions = harness.read(|editor| editor.scopes.reduction_count());
            open_scope_settings(&mut harness, launcher);
            let checkbox = harness.get_by_role_and_label(Role::CheckBox, "Monochrome");
            assert_eq!(checkbox.accesskit_node().toggled(), Some(initial));
            checkbox.click();
            harness.run_steps(2);
            key(&mut harness, egui::Key::Escape);
            let after = traces(&mut harness);
            assert_eq!(before.len(), after.len());
            // The coloured graticule remains in both images.
            let (colour, mono) = if initial == Toggled::True {
                (after, before)
            } else {
                (before, after)
            };
            for (colour, mono) in colour.iter().zip(&mono) {
                assert!(coloured_pixels(colour) > coloured_pixels(mono), "{plot:?}");
            }
            harness.read(|editor| {
                assert_eq!(editor.scopes.reduction_count(), reductions, "{plot:?}");
                assert_eq!(editor.document.accepted().project, project);
            });
        }

        select_scope(&mut harness, Plot::Rgb);
        assert!(rgb == traces(&mut harness));
        open_scope_settings(&mut harness, "Waveform settings");
        assert!(harness.query_by_label("Monochrome").is_none());
        harness.get_by_label("Luma").click();
        harness.run_steps(2);
        assert_eq!(
            harness
                .get_by_role_and_label(Role::CheckBox, "Monochrome")
                .accesskit_node()
                .toggled(),
            Some(Toggled::True)
        );
    });
}

#[test]
fn scope_wheel_zooms_only_the_vectorscope_and_leaves_the_viewer_alone() {
    use crate::scopes::Plot;

    fn scroll(harness: &mut Harness<'_, Editor>, unit: egui::MouseWheelUnit, y: f32) {
        harness.event(egui::Event::MouseWheel {
            unit,
            delta: egui::vec2(0., y),
            modifiers: egui::Modifiers::NONE,
            phase: egui::TouchPhase::Move,
        });
        harness.step();
    }

    tools::calibrated_harness(|mut harness| {
        wait_settled(&mut harness);
        let before = harness.read(assert_native_scope);
        let view = harness.read(|editor| editor.displayed_frame().unwrap());
        let zoom_point = harness
            .get_by_label("Zoom in on vectorscope")
            .rect()
            .center()
            - egui::vec2(60., 0.);
        let header = harness.get_by_label("Scopes").rect().center();
        let read_gain = |harness: &Harness<'_, Editor>| {
            harness.read(|editor| {
                editor
                    .scopes
                    .settings(editor.document.target())
                    .amplification
            })
        };
        use egui::MouseWheelUnit::{Line, Point};
        harness.hover_at(header);
        harness.step();
        scroll(&mut harness, Line, 1.);
        assert_eq!(read_gain(&harness), 1);

        harness.hover_at(zoom_point);
        harness.step();
        scroll(&mut harness, Point, 16.);
        assert_eq!(read_gain(&harness), 1);
        scroll(&mut harness, Point, 16.);
        assert_eq!(read_gain(&harness), 2);
        scroll(&mut harness, Line, 1.);
        assert_eq!(read_gain(&harness), 4);
        scroll(&mut harness, Line, -1.);
        assert_eq!(read_gain(&harness), 2);
        for _ in 0..5 {
            harness.step();
        }
        assert_eq!(
            read_gain(&harness),
            2,
            "smoothing must not add extra zoom steps"
        );

        for plot in [Plot::Rgb, Plot::Balance] {
            select_scope(&mut harness, plot);
            harness.hover_at(zoom_point);
            harness.step();
            scroll(&mut harness, Line, 1.);
            assert_eq!(read_gain(&harness), 1);
            select_scope(&mut harness, Plot::Vector);
            assert_eq!(
                read_gain(&harness),
                2,
                "{plot:?} scroll changed vector zoom"
            );
        }
        harness.read(|editor| {
            let after = assert_native_scope(editor);
            assert!(before.same_calculation(&after));
            assert!(Arc::ptr_eq(
                view.view(),
                editor.displayed_frame().unwrap().view()
            ));
        });
    });
}

#[test]
fn scene_measurements_follow_photo_white_balance_independently_of_display_target() {
    use crate::scopes::Plot;
    for plot in [Plot::SceneVector, Plot::Balance] {
        calibrated_workflow(|mut harness, _, _| {
            stage(&mut harness, "Photo");
            select_scope(&mut harness, plot);
            scope_binding::wait_native_scope(&mut harness);
            let initial = harness.read(scope_binding::read_trace);
            enter_numeric(&mut harness, "Warmth", "0.25");
            harness.read(|editor| assert_eq!(editor.photo_settings().wb.warmth, 0.25));
            scope_binding::wait_native_scope(&mut harness);
            let warm = harness.read(scope_binding::read_trace);
            assert!(initial != warm);
            let count = harness.read(|editor| editor.scopes.reduction_count());
            stage(&mut harness, "Rendering");
            for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
                select_target(&mut harness, target);
                wait_settled(&mut harness);
                let request = scope_binding::wait_native_scope(&mut harness);
                assert_eq!(request.target(), target);
                assert!(harness.read(scope_binding::read_trace) == warm);
                harness.read(|editor| assert_eq!(editor.scopes.reduction_count(), count));
            }
        });
    }
}

#[test]
fn scope_plot_scale_and_target_widgets_produce_valid_completed_reductions() {
    calibrated_workflow(|mut harness, _capture, _directory| {
        stage(&mut harness, "Rendering");
        for target in [OutputTarget::Srgb, OutputTarget::DisplayP3] {
            select_target(&mut harness, target);
            wait_settled(&mut harness);
            let project = harness.read(|editor| editor.document.accepted().project.clone());
            for plot in [
                crate::scopes::Plot::Rgb,
                crate::scopes::Plot::Luma,
                crate::scopes::Plot::Balance,
                crate::scopes::Plot::Vector,
                crate::scopes::Plot::SceneVector,
            ] {
                let reductions = harness.read(|editor| editor.scopes.reduction_count());
                select_scope(&mut harness, plot);
                let vector = plot.is_vector();
                for amplification in if vector { &[1, 2, 4, 8][..] } else { &[1][..] } {
                    if vector && *amplification > 1 {
                        harness.get_by_label("Zoom in on vectorscope").click();
                        harness.step();
                        harness.step();
                    }
                    harness.read(|editor| {
                        assert_eq!(editor.scopes.settings(target).amplification, *amplification);
                    });
                    let input = scope_binding::wait_native_scope(&mut harness);
                    harness.read(|editor| {
                        assert_eq!(input.target(), target);
                        if plot == crate::scopes::Plot::Luma {
                            assert_eq!(
                                editor.scopes.reduction_count(),
                                reductions,
                                "waveform channels share one trace"
                            );
                        } else if plot == crate::scopes::Plot::Balance {
                            assert_eq!(
                                editor.scopes.reduction_count(),
                                reductions + 1,
                                "both Balance rows share one trace"
                            );
                        }
                        scope_binding::assert_trace(editor);
                        assert_eq!(editor.document.accepted().project, project);
                    });
                }
                let png = harness.render().unwrap();
                if vector {
                    assert!(
                        harness
                            .get_by_label("Zoom in on vectorscope")
                            .accesskit_node()
                            .is_disabled()
                    );
                    harness.get_by_label("Zoom out on vectorscope").click();
                    harness.step();
                    harness
                        .read(|editor| assert_eq!(editor.scopes.settings(target).amplification, 4));
                    // Leave the transient zoom at the base step for the next target.
                    for _ in 0..2 {
                        harness.get_by_label("Zoom out on vectorscope").click();
                        harness.step();
                        harness.step();
                    }
                    harness.read(|editor| {
                        assert_eq!(editor.scopes.settings(target).amplification, 1);
                    });
                    assert!(
                        harness
                            .get_by_label("Zoom out on vectorscope")
                            .accesskit_node()
                            .is_disabled()
                    );
                }
                save_capture(
                    &png,
                    &format!(
                        "scope-{}-{}-offscreen",
                        if target == OutputTarget::Srgb {
                            "srgb"
                        } else {
                            "p3"
                        },
                        match plot {
                            crate::scopes::Plot::Rgb => "rgb",
                            crate::scopes::Plot::Luma => "luma",
                            crate::scopes::Plot::Vector => "vector",
                            crate::scopes::Plot::SceneVector => "scene",
                            crate::scopes::Plot::Balance => "balance",
                        }
                    ),
                );
            }
        }
        harness.read(|editor| assert!(editor.scopes.reduction_count() >= 3));
    });
}
