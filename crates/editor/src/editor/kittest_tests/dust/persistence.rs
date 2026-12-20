use super::*;
use futures_util::FutureExt;

fn assert_exact_values(before: &[([u32; 2], [f32; 3])], after: &[([u32; 2], [f32; 3])]) {
    assert_eq!(before.len(), after.len());
    for (&(point, before), &(restored_point, after)) in before.iter().zip(after) {
        assert_eq!(point, restored_point);
        assert_eq!(
            before.map(f32::to_bits),
            after.map(f32::to_bits),
            "repair pixel {point:?}"
        );
    }
}

#[test]
fn pending_stroke_shows_no_donor_and_accepts_one_result_after_real_search() {
    tools::calibrated_harness_with_thumbnails(true, |mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        wait_for(&mut h, |e| e.document.visit.preview.working.idle());
        let before = h.read(|e| e.document.accepted().project.clone());
        let dirty = h.read(|e| e.document.dirty());
        let admission = crate::background::testing::pause();
        h.update(|e| e.document.visit.dust.brush_size = 12);
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        h.step();
        h.read(|e| {
            assert!(e.dust_search_pending());
            assert_eq!(e.document.accepted().project, before);
            assert_eq!(e.document.dirty(), dirty);
            assert!(e.dust_donor_regions().is_empty());
            assert!(e.document_command_available());
        });
        let (canvas, marked) = h.read(|e| {
            let geometry = e.canvas_frame.layout.unwrap().0;
            let stroke = &e.pending_dust_strokes()[0];
            let [x, y] = stroke.mask.origin();
            let [width, height] = stroke.mask.size();
            (
                geometry.canvas,
                geometry.screen_region(crate::geometry::SourceRegion {
                    x,
                    y,
                    width,
                    height,
                }),
            )
        });
        // Move away so the brush cursor cannot stand in for pending-mask feedback.
        h.hover_at(canvas.min - egui::vec2(1., 1.));
        h.step();
        let marked = marked.expand(marked.size().max_elem() * 0.5);
        assert!(
            h.output().shapes.iter().any(|shape| {
                let bounds = shape.shape.visual_bounding_rect();
                !matches!(&shape.shape, egui::Shape::Callback(_))
                    && bounds.is_positive()
                    && marked.contains_rect(bounds)
            }),
            "the pending support must be visible before a donor exists"
        );
        assert!(h.output().shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Callback(callback) if canvas.contains(callback.rect.center()))));
        save_capture(&h.render().unwrap(), "dust-search-pending-offscreen");
        drop(admission);
        ready(&mut h, 1);
        h.read(|e| {
            assert!(!e.dust_search_pending());
            let source = e.document.visit.current_source.unwrap();
            assert_eq!(
                e.document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()
                    .len(),
                1
            );
            assert!(!e.dust_donor_regions().is_empty());
            assert_eq!(
                e.history_label(crate::editor::history::Direction::Undo),
                Some("Dust mask")
            );
        });
    });
}

#[test]
fn leaving_the_photo_discards_pending_artwork_and_returning_can_apply_a_fresh_stroke() {
    let directory = tempfile::tempdir().unwrap();
    let other = directory.path().join("other.dng");
    std::fs::copy(fixture("patches.dng"), &other).unwrap();
    tools::calibrated_harness_with_thumbnails(true, |mut h| {
        h.enter(|editor, cx| editor.add_raws(vec![other], cx));
        wait_opened_photo(&mut h);
        h.get_by_label("patches.dng").click();
        h.step();
        wait_for(&mut h, |editor| !editor.interaction_blocked());
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        wait_for(&mut h, |editor| {
            editor.document.visit.preview.working.idle()
        });
        let source = h.read(|editor| editor.document.visit.current_source.unwrap());
        let undo = h.read(|editor| editor.history_label(crate::editor::history::Direction::Undo));
        let admission = crate::background::testing::pause();
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        h.read(|editor| {
            assert!(editor.dust_search_pending());
            assert!(!editor.pending_dust_strokes().is_empty());
            assert!(editor.document.accepted().dust_repairs(source).is_none());
        });
        h.get_by_label("other.dng").click();
        h.step();
        h.read(|editor| {
            assert_ne!(editor.document.visit.current_source, Some(source));
            assert!(!editor.dust_search_pending());
            assert!(editor.pending_dust_strokes().is_empty());
            assert!(!editor.dusting());
        });
        drop(admission);
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.visit.preview.working.idle()
        });
        h.get_by_label("patches.dng").click();
        h.step();
        wait_for(&mut h, |editor| {
            !editor.interaction_blocked() && editor.document.visit.preview.working.idle()
        });
        h.read(|editor| {
            assert_eq!(editor.document.visit.current_source, Some(source));
            assert!(editor.document.accepted().dust_repairs(source).is_none());
            assert!(editor.pending_dust_strokes().is_empty());
            assert_eq!(
                editor.history_label(crate::editor::history::Direction::Undo),
                undo
            );
        });
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        h.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()
                    .len(),
                1
            )
        });
    });
}

#[test]
fn undo_redo_keeps_dust_open_and_the_next_pointer_stroke_authors_another_repair() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        let before = h.read(|editor| editor.document.accepted().project.clone());
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        let repaired = h.read(|editor| editor.document.accepted().project.clone());
        assert_ne!(before, repaired);
        for (redo, expected) in [(false, &before), (true, &repaired)] {
            h.key_press_modifiers(
                if redo {
                    egui::Modifiers::COMMAND | egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::COMMAND
                },
                egui::Key::Z,
            );
            h.step();
            ready(&mut h, usize::from(redo));
            h.read(|editor| {
                assert_eq!(&editor.document.accepted().project, expected);
                assert!(editor.dusting());
            });
            h.get_by_label("Active tool: Dust repair");
        }
        save_capture(&h.render().unwrap(), "dust-history-retained");
        click(&mut h, egui::pos2(144., 64.), egui::Modifiers::NONE);
        ready(&mut h, 2);
        h.read(|editor| {
            assert!(editor.dusting());
            assert_eq!(editor.history_label(Direction::Undo), Some("Dust mask"));
        });
    });
}

#[test]
fn dust_done_keys_keep_accepted_repairs_and_retire_pending_searches() {
    tools::calibrated_harness(|mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        let accepted = h.read(|editor| editor.document.accepted().project.clone());

        for shortcut in [egui::Key::Enter, egui::Key::Escape] {
            let done = h.get_by_role_and_label(egui::accesskit::Role::Button, "Done");
            assert!(!done.accesskit_node().is_disabled());
            let admission = crate::background::testing::pause();
            click(&mut h, egui::pos2(144., 64.), egui::Modifiers::NONE);
            h.read(|editor| assert!(editor.dust_search_pending()));

            key(&mut h, shortcut);
            h.read(|editor| {
                assert!(!editor.dusting(), "{shortcut:?} must invoke Done");
                assert!(!editor.dust_search_pending());
                assert_eq!(editor.document.accepted().project, accepted);
            });

            drop(admission);
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
                .click();
            h.step();
            ready(&mut h, 1);
        }
    });
}

#[test]
fn repaired_selected_preview_paints_until_the_detailed_view_is_actually_ready() {
    tools::calibrated_harness_with_thumbnails(true, |mut h| {
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        h.update(|e| e.document.visit.dust.brush_size = 12);
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        wait_for(&mut h, |e| e.document.visit.preview.working.idle());
        // Recreate the source-ready / detailed-acquisition-pending boundary,
        // keeping accepted repair instructions. Hold physical admission so the
        // placeholder must paint rather than winning a worker timing race.
        let admission = crate::background::testing::pause();
        let timing = h.update(|e| {
            let source = e.document.visit.current_source.unwrap();
            let document = e.document.accepted();
            e.document.visit.pending_preview = Some(
                e.document
                    .thumbnails
                    .cached_preview(&document, source)
                    .now_or_never()
                    .expect("a resident preview is immediately usable")
                    .unwrap()
                    .expect("selected camera preview is cached"),
            );
            e.document.visit.preview.working.clear();
            e.document.visit.preview.fallback.clear();
            let timing = Arc::new(SelectionTiming::new(
                e.document.visit.current_source,
                Instant::now(),
            ));
            e.document.visit.selection_timing = Some(timing.clone());
            timing
        });
        h.step();
        h.read(|e| {
            assert!(e.document.visit.pending_preview.is_some());
            assert!(e.document.visit.preview.working.displayed.is_none());
            let preview = e
                .document
                .visit
                .preview
                .fallback
                .rendered()
                .expect("usable placeholder");
            assert_eq!(preview.capture().recipe().unwrap().repairs.len(), 1);
            assert!(
                e.document
                    .visit
                    .preview
                    .working
                    .completed_capture()
                    .is_none()
            );
            assert_eq!(
                e.dust_render_state(),
                "Repairs",
                "repair feedback remains confined to Dust"
            );
        });
        h.render().unwrap();
        assert!(timing.pending_was_painted());
        assert!(!timing.ready_was_painted());
        drop(admission);
        wait_for(&mut h, |e| {
            e.document
                .visit
                .preview
                .working
                .displayed
                .as_ref()
                .is_some_and(|view| {
                    view.capture()
                        .recipe()
                        .is_some_and(|recipe| recipe.repairs.len() == 1)
                        && view.matches_camera(
                            &e.document.visit.source.ready.as_ref().unwrap().developed,
                        )
                })
        });
        h.step();
        h.render().unwrap();
        assert!(timing.ready_was_painted());
        h.read(|e| {
            assert!(e.document.visit.pending_preview.is_none());
            assert_eq!(
                e.document
                    .visit
                    .preview
                    .working
                    .displayed
                    .as_ref()
                    .unwrap()
                    .capture()
                    .recipe()
                    .unwrap()
                    .repairs
                    .len(),
                1
            );
        });
    });
}

#[test]
fn failed_repairs_keep_the_photo_usable_and_show_error_outlines_only_in_dust() {
    tools::calibrated_harness_with_thumbnails(true, |mut h| {
        wait_for(&mut h, |editor| {
            editor
                .document
                .thumbnails
                .ready_count(&editor.document.accepted(), editor.document.target())
                == 1
        });
        let source = h.read(|editor| editor.document.visit.current_source.unwrap());
        let area = h.read(|editor| editor.document.visit.source.ready.as_ref().unwrap().area());
        // A support touching the source edge cannot satisfy the biharmonic
        // exterior, so this is an evaluation failure rather than mask rejection.
        let repair = h.update(|editor| {
            editor
                .document
                .fixture()
                .project
                .source_mut(source)
                .unwrap()
                .repairs
                .insert(
                    crate::dust_repair::RepairMask::new(
                        [area.x, area.y],
                        [16, 16],
                        vec![true; 16 * 16],
                    )
                    .unwrap(),
                    crate::dust_repair::RepairOrigin::Manual,
                    [64, 0],
                )
                .unwrap()
        });
        h.step();
        assert_navigation_preview(&h);
        wait_for(&mut h, |editor| {
            editor.document.visit.preview.working.idle()
        });
        assert!(!failed_repair_outline(&h));
        for size in [egui::vec2(1100., 800.), egui::vec2(800., 600.)] {
            h.set_size(size);
            h.step();
            assert_navigation_preview(&h);
            wait_for(&mut h, |editor| {
                editor.document.visit.preview.working.idle()
            });
            h.read(|editor| {
                assert!(editor.document.visit.preview.working.error().is_none());
                assert!(
                    editor
                        .document
                        .visit
                        .preview
                        .working
                        .completed_capture()
                        .is_some()
                );
                assert!(!editor.dusting());
            });
            assert!(!failed_repair_outline(&h));
            save_capture(
                &h.render().unwrap(),
                &format!(
                    "navigation-thumbnail-with-repair-failure-{}x{}",
                    size.x as u32, size.y as u32
                ),
            );
        }
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        wait_for(&mut h, |editor| {
            editor.dust_render_state() == "Repair failed"
        });
        h.step();
        assert!(
            failed_repair_outline(&h),
            "the failed repair has an error-role outline"
        );
        h.read(|editor| assert!(editor.document.visit.preview.working.error().is_none()));
        save_capture(&h.render().unwrap(), "failed-repair-dust-outline");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Done")
            .click();
        h.step();
        assert!(!failed_repair_outline(&h));
        h.update(|editor| {
            editor
                .document
                .fixture()
                .project
                .source_mut(source)
                .unwrap()
                .repairs
                .remove(repair)
                .unwrap()
        });
        h.step();
        assert_navigation_preview(&h);
    });
}

fn failed_repair_outline(h: &Harness<'_, Editor>) -> bool {
    let color = h.ctx.global_style().visuals.error_fg_color;
    let canvas = h.read(|editor| editor.canvas_frame.layout.unwrap().0.canvas);
    h.output().shapes.iter().any(|shape| {
        matches!(
            &shape.shape,
            egui::Shape::LineSegment { points, stroke }
                if (stroke.color == color || stroke.color == color.linear_multiply(0.7))
                    && points.iter().all(|point| canvas.contains(*point))
        )
    })
}

fn assert_navigation_preview(h: &Harness<'_, Editor>) {
    let name = h.read(|e| {
        e.document
            .accepted()
            .source_path(e.document.visit.current_source.unwrap())
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    });
    let card = h.get_by_label(&name);
    assert!(
        !card.accesskit_node().is_disabled(),
        "the photo remains selectable"
    );
    let rect = card.rect();
    assert!(h.output().shapes.iter().any(|shape| matches!(&shape.shape,
        egui::Shape::Callback(callback) if callback.rect.is_positive() && rect.contains(callback.rect.center())
    )), "the navigation card retains an image while repair work changes");
}

#[test]
fn authored_dust_save_new_open_restores_intent_exact_results_and_looked_view_scopes() {
    tools::calibrated_harness_with_thumbnails(true, |mut h| {
        let nodes = (0..8)
            .map(|i| {
                [
                    0.02 + 0.9 * (i % 2) as f32,
                    0.03 + 0.8 * ((i / 2) % 2) as f32,
                    0.01 + 0.95 * (i / 4) as f32,
                ]
            })
            .collect();
        let look = Arc::new(crate::colour_treatments::LutAsset::new(
            "Persisted Dust look".into(),
            Arc::new(crate::colour_treatments::Lut3D::new(2, [0.; 3], [1.; 3], nodes).unwrap()),
        ));
        h.update(|editor| {
            // Keep the f64/f32 consistency check well-conditioned at film base;
            // the save/reopen comparison below remains bit-exact.
            editor.set_response(crate::processing::Response {
                toe: 1.,
                shoulder: 0.,
            });
            editor.document.fixture().project.rendering.lut = Some(look.clone());
        });
        h.step();
        stage(&mut h, "Photo");
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("dust.antitone");

        let saved = h.read(|editor| {
            editor
                .document
                .accepted()
                .save(&path, crate::project::Save::New)
                .unwrap()
        });
        h.update(|editor| editor.document.install(saved));

        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        h.update(|editor| editor.document.visit.dust.brush_size = 32);
        click(&mut h, egui::pos2(96., 32.), egui::Modifiers::NONE);
        ready(&mut h, 1);
        click(&mut h, egui::pos2(32., 96.), egui::Modifiers::NONE);
        ready(&mut h, 2);

        let source = h.read(|editor| editor.document.visit.current_source.unwrap());
        let first_offset = h.read(|editor| {
            editor
                .document
                .accepted()
                .dust_repairs(source)
                .unwrap()
                .repairs()[0]
                .offset
        });
        let region = h.read(|editor| editor.dust_donor_regions().remove(0));
        let point = region.mask.selected_points().next().unwrap();
        let offset = [
            region.donor.x as i32 - region.target.x as i32,
            region.donor.y as i32 - region.target.y as i32,
        ];
        let start = egui::pos2(
            point[0] as f32 + offset[0] as f32 + 0.5,
            point[1] as f32 + offset[1] as f32 + 0.5,
        );
        let layout = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
        drag(
            &mut h,
            layout.screen_point(start),
            layout
                .screen_point(start + egui::vec2((50 - offset[0]) as f32, (50 - offset[1]) as f32)),
        );
        ready(&mut h, 2);
        h.read(|editor| assert!(editor.document.dirty()));
        h.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()[0]
                    .offset,
                first_offset
            )
        });
        h.read(|editor| {
            assert_eq!(
                editor
                    .document
                    .accepted()
                    .dust_repairs(source)
                    .unwrap()
                    .repairs()[1]
                    .offset,
                [50, 50]
            )
        });

        let evaluated = h.read(|editor| editor.dust_images());
        let before_save_pixels = evaluated
            .iter()
            .map(|repair| repair.pixels())
            .collect::<Vec<_>>();
        let expected = h.read(|editor| editor.document.accepted().project.clone());
        h.read(|editor| {
            assert!(
                editor
                    .application_menu_state()
                    .enabled(crate::platform::menu::Action::Save)
            )
        });
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Done")
            .click();
        h.step();
        h.read(|editor| {
            assert!(!editor.dusting());
            assert_eq!(editor.document.accepted().project, expected);
        });
        native_file_action(&mut h, crate::platform::menu::Action::New);
        h.run();
        h.read(|editor| {
            assert!(
                editor.document.files.pending(),
                "repair-only edits must guard New"
            )
        });
        h.get_by_label("Cancel").click();
        h.run();
        h.read(|editor| assert!(!editor.document.files.pending()));
        h.read(|editor| assert_eq!(editor.document.accepted().project, expected));
        let persisted =
            h.read(|editor| crate::editor::tests::project_for_save(&editor.document.capture()));
        save_existing_project(&mut h);
        h.read(|editor| assert!(evaluated[0].same_definition(&editor.dust_images()[0])));

        native_file_action(&mut h, crate::platform::menu::Action::New);
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|editor| assert!(editor.document.accepted().project.sources.is_empty()));
        open_project(&mut h, path.clone());
        wait_opened_photo(&mut h);
        let expected = persisted;
        h.read(|editor| assert_eq!(editor.document.accepted().project, expected));
        h.read(|editor| assert!(!editor.document.dirty()));
        h.read(|editor| assert_eq!(editor.selected_dust_repair(), None));
        ready(&mut h, 2);
        wait_for(&mut h, |e| {
            e.document
                .thumbnails
                .ready_count(&e.document.accepted(), e.document.target())
                == 1
        });
        let restored = h.read(|editor| editor.dust_images());
        let restored_pixels = restored
            .iter()
            .map(|repair| repair.pixels())
            .collect::<Vec<_>>();
        assert_eq!(restored.len(), evaluated.len());
        for (before, after) in evaluated.iter().zip(&restored) {
            assert_eq!(before.offset, after.offset);
            assert_eq!(before.mask(), after.mask());
        }
        for (before, after) in before_save_pixels.iter().zip(&restored_pixels) {
            assert_exact_values(before, after);
        }

        let view = h.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .displayed
                .as_ref()
                .unwrap()
                .clone()
        });
        assert_eq!(
            view.look_resources().first().map(|lut| lut.id()),
            Some(look.id())
        );
        let scope_binding = h.read(|editor| editor.scope_request().unwrap());
        let scope = scope_binding.view().clone();
        assert!(Arc::ptr_eq(&scope, &view));
        let raw_path = h.read(|editor| editor.document.accepted().source_path(source).unwrap());
        let scan = DevelopedSource::open(&raw_path, expected.acquisition_wb()).unwrap();
        let recipe = expected
            .image_recipe_for_native(source, &scan, None)
            .unwrap();
        let input = crate::scan::ImageSource::from_recipe(&scan, &recipe.neutral).unwrap();
        let saved_repairs = expected.source(source).unwrap().repairs.repairs();
        let mut distinguishable_from_fallback = false;
        for repair in saved_repairs {
            let cpu = crate::repair_source::evaluate(&input, repair).unwrap();
            let (gpu, actual) = restored
                .iter()
                .zip(&restored_pixels)
                .find(|(result, _)| result.id == repair.id)
                .unwrap();
            assert_eq!(gpu.offset, repair.offset);
            assert_eq!(gpu.mask(), &repair.mask);

            let reference: Vec<_> = cpu.pixels().collect();
            assert_eq!(actual.len(), reference.len());

            // Independent f64 input and production f32 input need numerical agreement;
            // reopening the same production recipe above and below remains bit-exact.
            for (&(point, actual), &(reference_point, reference)) in actual.iter().zip(&reference) {
                assert_eq!(point, reference_point);
                let unrepaired = input.sample(point).unwrap().as_vec3().to_array();
                for channel in 0..3 {
                    let tolerance = 2e-6 * reference[channel].abs().max(1.);
                    assert!(
                        (actual[channel] - reference[channel]).abs() < tolerance,
                        "repair {:?} at {point:?}: {actual:?} vs {reference:?}",
                        repair.id
                    );
                    distinguishable_from_fallback |=
                        (reference[channel] - unrepaired[channel]).abs() > 2. * tolerance;
                }
            }
        }
        assert!(
            distinguishable_from_fallback,
            "the fixture must expose omitted repair composition"
        );

        let moved_repair = &saved_repairs[1];
        let mut old_donor = moved_repair.clone();
        old_donor.offset = offset;
        let old_donor = crate::repair_source::evaluate(&input, &old_donor).unwrap();
        let moved_donor = crate::repair_source::evaluate(&input, moved_repair).unwrap();
        assert!(
            old_donor
                .pixels()
                .zip(moved_donor.pixels())
                .any(|((_, old), (_, moved))| {
                    (0..3).any(|c| (old[c] - moved[c]).abs() > 4e-6 * moved[c].abs().max(1.))
                }),
            "the fixture must expose repair composition using the old donor"
        );

        let view = h.read(|editor| {
            editor
                .document
                .visit
                .preview
                .working
                .displayed
                .as_ref()
                .unwrap()
                .clone()
        });
        let hold = crate::background::testing::pause();
        h.enter(|editor, cx| {
            editor.guard_transition(
                files::Transition::Open(directory.path().join("missing.antitone")),
                cx,
            )
        });
        for _ in 0..5 {
            h.step();
            h.read(|editor| assert!(editor.document.files.opening()));
            h.read(|editor| {
                assert!(Arc::ptr_eq(
                    &view,
                    editor
                        .document
                        .visit
                        .preview
                        .working
                        .displayed
                        .as_ref()
                        .unwrap()
                ))
            });
        }
        drop(hold);
        wait_for(&mut h, |e| !e.document.files.opening());
        h.get_by_label("OK").click();
        wait_for(&mut h, Editor::document_command_available);
        h.read(|editor| assert_eq!(editor.document.accepted().project, expected));
        h.read(|editor| assert!(restored[0].same_definition(&editor.dust_images()[0])));
        h.read(|editor| {
            assert!(Arc::ptr_eq(
                &view,
                editor
                    .document
                    .visit
                    .preview
                    .working
                    .displayed
                    .as_ref()
                    .unwrap()
            ))
        });
        stage(&mut h, "Photo");
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Dust repair")
            .click();
        h.step();
        h.try_run_realtime().unwrap();

        for (name, size) in [
            ("normal", egui::vec2(1100., 800.)),
            ("narrow", egui::vec2(800., 600.)),
        ] {
            h.set_size(size);
            h.step();
            h.get_by_role_and_label(egui::accesskit::Role::Slider, "Brush size")
                .scroll_to_me();
            h.try_run_realtime().unwrap();
            let brush = h
                .get_by_role_and_label(egui::accesskit::Role::Slider, "Brush size")
                .rect();
            assert!(h.ctx.content_rect().contains_rect(brush));
            save_capture(
                &h.render().unwrap(),
                &format!("dust-persistence-{name}-offscreen"),
            );
        }

        h.get_by_label("Done").click();
        h.step();
        native_file_action(&mut h, crate::platform::menu::Action::New);
        wait_for(&mut h, |e| !e.interaction_blocked());
        open_project(&mut h, path);
        wait_opened_photo(&mut h);
        ready(&mut h, 2);
        let reopened = h.read(|editor| editor.dust_images());
        assert_eq!(reopened.len(), evaluated.len());
        for ((before, before_pixels), after) in
            evaluated.iter().zip(&before_save_pixels).zip(&reopened)
        {
            assert_eq!(before.offset, after.offset);
            assert_eq!(before.mask(), after.mask());
            assert_exact_values(before_pixels, &after.pixels());
        }
    });
}
