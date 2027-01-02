use super::*;
use crate::application::{UiContext, test_support::with_application};
use crate::editor::{DVec3, Editor, history};
use antitone_dust_detection::{CALIBRATED_SCORE, search::Outline};
use std::time::Duration;

fn open(editor: &mut Editor, cx: &UiContext<'_, Editor>) -> Rc<RefCell<Review>> {
    let services = editor.photo_toolbar().dust_services();
    Review::open(
        editor.document.view(),
        editor.document.editing.writer(),
        services,
        &editor.document.viewer.visit.tools.handle(),
        &editor.context(cx),
    )
    .unwrap()
}

#[test]
fn candidate_inspection_keeps_its_button_and_focus_across_preview_states() {
    use crate::editor::ui::test_support::{frame, key};
    use egui::accesskit::Role;

    let context = egui::Context::default();
    let id = egui::Id::new("candidate-inspection");
    let draw = |thumbnail, events| {
        frame(&context, 315., true, events, |ui| {
            candidate_preview(ui, id, 100., 2, thumbnail)
        })
    };
    let texture = Ok(context.load_texture(
        "authored candidate",
        egui::ColorImage::filled([3, 3], egui::Color32::WHITE),
        egui::TextureOptions::LINEAR,
    ));
    let unavailable = Err("test render failed".to_owned());

    let mut previous_rect = None;
    for (thumbnail, description) in [
        (None, Some("Preparing preview.")),
        (
            Some(&unavailable),
            Some("Preview unavailable: test render failed"),
        ),
        (Some(&texture), None),
    ] {
        let (response, output) = draw(thumbnail, vec![]);
        assert_eq!(response.id, id);
        let node = output
            .platform_output
            .accesskit_update
            .unwrap()
            .nodes
            .into_iter()
            .find_map(|(_, node)| (node.label() == Some("Inspect candidate 2")).then_some(node))
            .expect("inspection must be named regardless of preview readiness");
        assert_eq!(node.role(), Role::Button);
        assert_eq!(node.description(), description);
        if let Some(previous) = previous_rect {
            assert_eq!(response.rect, previous);
            assert!(
                response.has_focus(),
                "rendering must not replace the focused button"
            );
        } else {
            response.request_focus();
            previous_rect = Some(response.rect);
        }
        assert!(draw(thumbnail, key(egui::Key::Enter)).0.clicked());
    }
}

fn review_candidate(point: [u32; 2], spot_score: Option<f64>, checked: bool) -> Candidate {
    Candidate {
        suggestion: SuggestionGroup {
            point,
            spot_score,
            members: vec![point],
            mask: None,
            outline: Outline::Circle { source_radius: 24. },
        },
        thumbnail: None,
        checked,
    }
}

#[test]
fn changed_framing_prevents_stale_inspection_and_approval() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    let area = editor.document.view().area().unwrap();
    let original = editor.document.view().framing(area).unwrap();
    let mut crop = original.crop();
    crop.size = crop.size.map(|v| v / 2);
    with_application(editor, |app| {
        let review = app.enter(open);
        app.run_until(Duration::from_secs(30), |_| {
            !matches!(*review.borrow().phase.borrow(), Phase::Finding)
        });
        set_review_candidate(&review.borrow(), [area.x + 1, area.y + 1]);
        review.borrow_mut().inspect = Some([area.x + 1, area.y + 1]);
        app.enter(|e, cx| {
            e.edit_photo_geometry("Reframe", |_, c| {
                *c = Some(crop);
                Ok(())
            })
            .unwrap();
            e.restore_history(history::Direction::Undo, cx);
            assert!(review.borrow().same_frame());
            e.restore_history(history::Direction::Redo, cx);
            assert!(!review.borrow().same_frame());
            let mut view = Viewport::default();
            review
                .borrow_mut()
                .inspect(&mut view, e.document.view().framing(area).unwrap());
            assert_eq!(view, Viewport::default());
            review.borrow_mut().approve(&e.context(cx));
            assert!(
                !e.activities.has_modal(),
                "stale framing must not launch donor search"
            );
            assert!(matches!(
                *review.borrow().phase.borrow(),
                Phase::Choosing(_)
            ));
        })
    });
}

fn set_review_candidate(review: &Review, point: [u32; 2]) {
    let mut phase = review.phase.borrow_mut();
    let Phase::Choosing(choice) = &mut *phase else {
        panic!("expected a completed dust search");
    };
    choice.candidates = vec![review_candidate(point, Some(CALIBRATED_SCORE), true)];
}

#[test]
fn review_patches_show_the_grade_and_look_without_film_texture() {
    use crate::{
        color::Balance,
        colour_treatments::{Lut3D, LutAsset},
        grade::GradeSettings,
        photographic::stages::{grain, halation},
        processing::FilmNoiseReduction,
        repair::{Repair, RepairId},
    };

    let mut editor = crate::editor::tests::authored_fixture(&["roll-0.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    let ready = editor.document.view().loaded().unwrap();
    let renderer = editor.display.renderer.as_ref().unwrap();
    let batch = |points, recipe: &ImageRecipe| {
        pollster::block_on(patches::render(points, &ready, recipe, renderer)).unwrap()
    };
    // The film-base transition and the interior ramp have different local exposures.
    let edge = [96, 160];
    let ramp = [320, 320];
    let render = |recipe: &ImageRecipe| batch(vec![edge, ramp], recipe);

    let mut recipe = editor.document.photograph().unwrap();
    let original = render(&recipe);
    recipe.grade = recipe
        .grade
        .with_project_grade(GradeSettings {
            wb: Balance {
                warmth: 0.4,
                tint: -0.2,
            },
            ..Default::default()
        })
        .unwrap();
    let graded = render(&recipe);
    assert!(graded != original, "review must show the project grade");
    assert!(graded[0] != graded[1], "the two patches must be distinct");

    // A clipped metering region and repeated proposals must keep their own slots.
    let area = recipe.neutral.source.area();
    let corner = [area.x, area.y];
    let clipped = batch(vec![corner], &recipe);
    let mixed = batch(vec![ramp, corner, edge, corner], &recipe);
    assert_eq!(mixed.len(), 4);
    assert!(mixed[0] == graded[1] && mixed[2] == graded[0]);
    assert!(mixed[1] == clipped[0] && mixed[3] == clipped[0]);

    // Heal across the edge of the picture using the smooth interior as donor.
    let mut repaired = recipe.clone();
    repaired.repairs.push(Repair {
        id: RepairId(1),
        origin: RepairOrigin::Manual,
        mask: RepairMask::new([88, 152], [16, 16], vec![true; 256]).unwrap(),
        offset: [128, 0],
    });
    let patches = render(&repaired);
    assert!(
        patches[0] != graded[0],
        "the existing repair must be visible"
    );
    assert!(
        patches[1] == graded[1],
        "the other patch is outside the repair"
    );

    let mut denoised = recipe.clone();
    denoised.denoise = Some(FilmNoiseReduction {
        luminance: 1.,
        ..Default::default()
    });
    assert!(render(&denoised) != graded, "review must retain denoising");

    // At the largest size the image response spans neighbouring cells even on this small RAW.
    recipe.grain.enabled = true;
    recipe.grain.size = grain::MAX_SIZE;
    recipe.grain.image_sigma = grain::MAX_SIZE;
    recipe.grain.amount = 0.;
    assert!(render(&recipe) == graded, "image MTF changed the patches");
    recipe.grain.amount = grain::MAX_AMOUNT;
    assert!(render(&recipe) == graded, "grain changed the patches");
    recipe.halation.enabled = true;
    recipe.halation.size = halation::MAX_SIZE;
    assert!(render(&recipe) == graded, "halation changed the patches");

    let lut = Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4, 0.3, 0.2]; 8]).unwrap();
    recipe.treatments.lut = Some(Arc::new(LutAsset::new("Constant".into(), Arc::new(lut))));
    let treated = render(&recipe);
    assert!(
        treated[0] == treated[1],
        "a constant look after local exposure must give both patches the same colour"
    );
}

#[test]
fn a_late_patch_uses_the_correction_captured_before_undo() {
    use crate::flat_field::{FlatField, FlatFieldSettings};

    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    let area = editor.document.view().area().unwrap();
    let map = Arc::new(
        FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![DVec3::new(1.4, 1.0, 1.0); 4],
        )
        .unwrap(),
    );
    let mut edit = editor.edit_project("Apply correction").unwrap();
    edit.update(|project| {
        *project.input.flat_field_mut().unwrap() =
            Some(FlatFieldSettings::new("reference.dng", map));
    })
    .unwrap();
    editor.commit_project(edit).unwrap();

    with_application(editor, |app| {
        let (review, recipe, native, renderer) = app.enter(|e, cx| {
            (
                open(e, cx),
                e.document.photograph().unwrap(),
                e.document.view().loaded().unwrap(),
                e.display.renderer.clone().unwrap(),
            )
        });
        app.run_until(Duration::from_secs(30), |_| {
            !matches!(*review.borrow().phase.borrow(), Phase::Finding)
        });
        let point = [area.x + area.width / 2, area.y + area.height / 2];
        set_review_candidate(&review.borrow(), point);
        let ui = egui::Context::default();
        app.enter(|e, cx| {
            assert!(e.document.accepted().project.input.flat_field().is_some());
            e.restore_history(history::Direction::Undo, cx);
            assert!(e.document.accepted().project.input.flat_field().is_none());
            assert!(review.borrow().same_frame());
            review
                .borrow_mut()
                .request_patches(vec![(0, point)], &ui, &e.context(cx));
        });
        app.run_until(Duration::from_secs(30), |_| {
            review
                .borrow()
                .thumbnails
                .as_ref()
                .is_some_and(|task| task.is_finished())
        });
        let review = review.borrow();
        let phase = review.phase.borrow();
        let Phase::Choosing(choice) = &*phase else {
            panic!("expected an open review");
        };
        let thumbnail = choice.candidates[0]
            .thumbnail
            .as_ref()
            .expect("patch published")
            .as_ref()
            .expect("late patch rendered");
        let mut delta = ui.run_ui(Default::default(), |_| {}).textures_delta;
        let image = delta
            .set
            .get(&thumbnail.id())
            .map(|upload| upload[0].image.clone());
        delta.clear();
        let egui::ImageData::Color(actual) = image.expect("patch authored a texture upload");

        let render = |recipe: &crate::image_recipe::ImageRecipe| {
            let image =
                pollster::block_on(patches::render(vec![point], &native, recipe, &renderer))
                    .unwrap()
                    .remove(0);
            egui::ColorImage::from_rgb(actual.size, &image)
        };
        let expected = render(&recipe);
        let mut uncorrected = recipe;
        uncorrected.neutral.source.set_correction(None);
        assert_ne!(expected.pixels, render(&uncorrected).pixels);
        assert!(
            actual.pixels == expected.pixels,
            "late patch must retain the old correction"
        );
    });
}

#[test]
fn nominations_do_not_wait_for_correction_or_display() {
    use crate::flat_field::{FlatField, FlatFieldSettings};

    let mut editor = crate::editor::tests::authored_fixture(&["dust-pair.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    let area = editor.document.view().area().unwrap();
    let map = Arc::new(
        FlatField::from_nodes(
            [area.x, area.y, area.width, area.height],
            [2, 2],
            vec![DVec3::splat(1.1); 4],
        )
        .unwrap(),
    );
    let settings = FlatFieldSettings::new("reference.dng", map);
    let mut edit = editor.edit_project("Apply correction").unwrap();
    edit.update(|project| *project.input.flat_field_mut().unwrap() = Some(settings.clone()))
        .unwrap();
    editor.commit_project(edit).unwrap();

    let correction = crate::editor::correction::Resources::unavailable(settings.map);
    editor
        .document
        .correction
        .publisher()
        .publish(correction.clone());
    editor.display.renderer = None;

    with_application(editor, |app| {
        app.enter(|editor, cx| {
            let mut services = editor.photo_toolbar().dust_services();
            services.gpu = None;
            let result = Review::open(
                editor.document.view(),
                editor.document.editing.writer(),
                services,
                &editor.document.viewer.visit.tools.handle(),
                &editor.context(cx),
            );
            assert!(matches!(result, Err(error) if error == "Missing camera evaluation services"));
            assert!(!editor.finding_dust());
        });
        for failed in [false, true] {
            if failed {
                assert!(pollster::block_on(correction.clone().acquire()).is_err());
                // Cold capture and evaluation also work without a display.
                app.enter(|e, _| {
                    e.document.view().set_loaded(None);
                });
            }
            let review = app.enter(open);
            app.run_until(Duration::from_secs(30), |_| {
                !matches!(*review.borrow().phase.borrow(), Phase::Finding)
            });
            if !failed {
                assert!(correction.pending(), "nominations did not poll correction");
            }
            let check = |phase: &Phase| {
                let Phase::Choosing(choice) = phase else {
                    panic!("expected suggestions");
                };
                for point in [[96, 96], [224, 128]] {
                    assert!(
                        choice.candidates.iter().any(|c| {
                            c.suggestion
                                .mask
                                .as_ref()
                                .is_some_and(|mask| mask.contains(point))
                        }),
                        "missing nomination at {point:?}"
                    );
                }
                choice.candidates[0].suggestion.point
            };
            let point = check(&review.borrow().phase.borrow());
            let ui = egui::Context::default();
            app.enter(|e, cx| {
                review
                    .borrow_mut()
                    .request_patches(vec![(0, point)], &ui, &e.context(cx))
            });
            app.run_until(Duration::from_secs(30), |_| {
                review
                    .borrow()
                    .thumbnails
                    .as_ref()
                    .is_some_and(|task| task.is_finished())
            });
            let review = review.borrow();
            let phase = review.phase.borrow();
            check(&phase);
            let Phase::Choosing(choice) = &*phase else {
                unreachable!()
            };
            assert!(
                matches!(&choice.candidates[0].thumbnail, Some(Err(message)) if message == "Missing display services")
            );
        }
    });
}

#[test]
fn cold_detection_uses_the_canvas_frame_without_a_recorded_orientation() {
    let mut editor = crate::editor::tests::authored_fixture(&["dust-pair.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    let source = editor.document.view().id().unwrap();
    editor.document.view().set_loaded(None);
    editor
        .document
        .fixture()
        .project
        .photo_mut(source)
        .unwrap()
        .orientation = None;
    let info = editor.document.accepted().known_info(source).unwrap();
    editor.document.fixture().record_info(source, info);

    let area = editor
        .document
        .view()
        .area()
        .expect("source metadata supplies the grid");
    let frame = editor.document.view().framing(area).unwrap();
    assert!(matches!(
        editor.document.accepted().image_recipe(source),
        Err(Error::UnusableSample(
            "photo orientation has not been acquired"
        ))
    ));

    with_application(editor, |app| {
        let review = app.enter(open);
        assert_eq!(review.borrow().composition, frame);
        app.run_until(Duration::from_secs(30), |_| {
            !matches!(*review.borrow().phase.borrow(), Phase::Finding)
        });
        let review = review.borrow();
        let phase = review.phase.borrow();
        let Phase::Choosing(choice) = &*phase else {
            panic!(
                "expected a completed dust search, got {}",
                app.read(|e| e.status.get())
            );
        };
        assert!(choice.candidates.iter().any(|candidate| {
            candidate
                .suggestion
                .mask
                .as_ref()
                .is_some_and(|mask| mask.contains([96, 96]))
        }));
    });
}

#[test]
fn authored_dng_finishes_review_without_modifying_the_project() {
    let mut editor = crate::editor::tests::authored_fixture(&["patches.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    with_application(editor, |app| {
        let before = app.read(|e| e.document.accepted().project.clone());
        let review = app.enter(open);
        app.run_until(Duration::from_secs(30), |_| {
            !matches!(*review.borrow().phase.borrow(), Phase::Finding)
        });
        assert!(
            matches!(*review.borrow().phase.borrow(), Phase::Choosing(_)),
            "{}",
            app.read(|e| e.status.get())
        );
        assert_eq!(before, app.read(|e| e.document.accepted().project.clone()));
    });
}

#[test]
fn approved_defects_are_independent_repairs_created_in_one_edit() {
    let mut editor = crate::editor::tests::authored_fixture(&["dust-pair.dng"]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    editor.document.view().set_source(false);
    let source = editor.document.view().id().unwrap();
    with_application(editor, |app| {
        let before = app.read(|e| e.document.accepted().project.clone());
        let review = app.enter(open);
        app.run_until(Duration::from_secs(30), |_| {
            !matches!(*review.borrow().phase.borrow(), Phase::Finding)
        });
        review.borrow_mut().sensitivity = 100.;
        let (display, ready) = app.enter(|e, cx| {
            let gpu = review.borrow_mut().gpu.take().unwrap();
            review.borrow_mut().approve(&e.context(cx));
            assert_eq!(e.status.get(), "Missing repair services");
            assert!(matches!(
                *review.borrow().phase.borrow(),
                Phase::Choosing(_)
            ));
            assert_eq!(before, e.document.accepted().project);

            review.borrow_mut().gpu = Some(gpu);
            let display = review.borrow_mut().renderer.take().unwrap();
            let ready = e.document.view().take_loaded().unwrap();
            review.borrow_mut().approve(&e.context(cx));
            (display, ready)
        });
        app.run_until(Duration::from_secs(30), |_| {
            review.borrow().task.as_ref().unwrap().is_finished()
        });
        app.enter(|e, cx| {
            review.borrow_mut().renderer = Some(display);
            e.document.view().set_loaded(Some(ready));
            let document = e.document.accepted();
            let repairs = document.repairs(source).unwrap().repairs();
            assert_eq!(repairs.len(), 2, "{}", e.status);
            for point in [[96, 96], [224, 128]] {
                assert!(
                    repairs
                        .iter()
                        .any(|r| r.origin == RepairOrigin::Detected && r.mask.contains(point))
                );
            }
            let (first, second) = (repairs[0].id, repairs[1].clone());
            assert_eq!(
                e.history_label(history::Direction::Undo),
                Some("Create repairs from Find dust")
            );
            e.begin_repair();
            e.select_repair(first);
            e.delete_selected_repair();
            assert_eq!(
                e.document.accepted().repairs(source).unwrap().repairs(),
                &[second]
            );
            e.restore_history(history::Direction::Undo, cx);
            assert_eq!(
                e.document
                    .accepted()
                    .repairs(source)
                    .unwrap()
                    .repairs()
                    .len(),
                2
            );
            e.restore_history(history::Direction::Undo, cx);
            assert_eq!(e.document.accepted().project, before);
        });
    });
}

#[test]
fn threshold_includes_the_boundary_and_can_show_none() {
    let candidates =
        [CALIBRATED_SCORE, -0.5].map(|score| review_candidate([1, 1], Some(score), true));
    assert_eq!(visible_indices(&candidates, 0.).count(), 0);
    assert_eq!(visible_indices(&candidates, 50.).count(), 1);
    assert_eq!(visible_indices(&candidates, 100.).count(), 2);
}

#[test]
fn tightening_spot_admission_keeps_strands_and_does_not_retarget_checked_items() {
    let items = [
        Some(CALIBRATED_SCORE + 3.),
        Some(CALIBRATED_SCORE),
        None,
        Some(-0.5),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, spot_score)| review_candidate([i as u32, 0], spot_score, i != 0))
    .collect::<Vec<_>>();
    let checked = |s| {
        checked(&items, s)
            .map(|(rank, c)| (rank, c.suggestion.point[0]))
            .collect::<Vec<_>>()
    };
    assert_eq!(checked(0.), [(2, 2)]);
    assert_eq!(checked(50.), [(2, 1), (3, 2)]);
    assert_eq!(checked(100.), [(2, 1), (3, 2), (4, 3)]);
}

#[test]
#[ignore = "requires GPU and private ANTITONE_DUST_TEST_RAW"]
fn private_scan_review_approval_and_single_undo() {
    let path = std::env::var("ANTITONE_DUST_TEST_RAW").unwrap();
    let mut editor = crate::editor::tests::authored_fixture(&[&path]);
    editor.set_dmin(Some(DVec3::splat(0.8)));
    editor.document.view().set_source(false);
    with_application(editor, |app| {
        let before = app.read(|e| e.document.accepted().project.clone());
        let review = app.enter(open);
        app.run_until(Duration::from_secs(90), |_| {
            !matches!(*review.borrow().phase.borrow(), Phase::Finding)
        });
        let (selected, native) = match &*review.borrow().phase.borrow() {
            Phase::Choosing(Choosing {
                candidates: c,
                patches,
            }) => {
                assert!(
                    c.iter()
                        .filter(|c| c
                            .suggestion
                            .spot_score
                            .is_some_and(|s| s >= CALIBRATED_SCORE))
                        .count()
                        >= 3
                );
                (
                    c.iter()
                        .enumerate()
                        .take(12)
                        .map(|(i, c)| (i + 1, c.suggestion.point, c.suggestion.mask.clone()))
                        .collect(),
                    patches.source.clone(),
                )
            }
            _ => panic!("{}", app.read(|e| e.status.get())),
        };
        assert_eq!(before, app.read(|e| e.document.accepted().project.clone()));
        let graded = app.enter(|e, cx| {
            e.set_test_photo_settings(|photo| photo.exposure += 0.5);
            review
                .borrow_mut()
                .apply(&e.context(cx), selected, native)
                .unwrap();
            e.document.accepted().project.clone()
        });
        assert_ne!(before, graded);
        app.run_until(Duration::from_secs(180), |_| {
            !review.borrow().installation.is_active()
        });
        app.read(|e| {
            eprintln!("{}", e.status);
            let id = e.document.view().id().unwrap();
            assert!(
                e.document.accepted().repairs(id).unwrap().repairs().len() >= 2,
                "{}",
                e.status
            );
        });
        app.enter(|e, cx| e.restore_history(history::Direction::Undo, cx));
        assert_eq!(graded, app.read(|e| e.document.accepted().project.clone()));
    });
}
