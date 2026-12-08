use super::*;
mod interaction;
mod margin;
mod overlay;
use crate::scan_regions::PictureGeometry;

fn setup<R>(test: impl FnOnce(Harness<'_, Editor>, tempfile::TempDir) -> R) -> R {
    let directory = tempfile::tempdir().unwrap();
    let paths = (0..3)
        .map(|i| {
            let path = directory.path().join(format!("crop-{i}.dng"));
            std::fs::copy(fixture("illuminated-patches.dng"), &path).unwrap();
            path
        })
        .collect();
    editor_harness_with_thumbnails(true, |mut h, _capture| {
        h.enter(|editor, cx| editor.add_raws(paths, cx));
        wait_opened_photo(&mut h);
        h.update(|e| {
            assert!(e.document.visit.canvas.ready.is_some(), "{}", e.status);
            e.set_dmin(Some(DVec3::splat(3000. / 4031.)));
            e.set_dmax(Some(DVec3::splat(128. / 4031.)));
            e.set_gamma(0.75);
            e.set_test_photo_settings(|photo| photo.exposure = 0.5);
            e.document.source = false;
            e.document.project.orientation.turn_clockwise();
            e.photo_orientation_mut().flip_horizontal = true;

            // UI controls consume declared hypotheses; actual discovery/acquisition is
            // exercised by the authored spatial workflow cases, not this fixture.
            let geometry = PictureGeometry {
                size: [768, 512],
                angle: 0.75,
                sides: [Some(100.), Some(660.), Some(80.), Some(430.)],
            };
            super::super::tests::inspect_fixture_headers(e);
            let metadata =
                crate::editor::auto_crop::declared_picture_regions(&e.document, &geometry);
            publish_regions(e, metadata);
        });
        h.step();
        h.enter(|editor, cx| {
            editor.save_project(
                directory.path().join("accepted.json"),
                crate::project::Save::New,
                None,
                cx,
            )
        });
        wait_for(&mut h, |e| !e.interaction_blocked());
        h.read(|editor| assert!(!editor.document.dirty(), "{}", editor.status));
        test(h, directory)
    })
}

fn publish_regions(editor: &mut Editor, metadata: crate::spatial_metadata::Metadata) {
    let inputs = editor.document.spatial_inputs();
    let scope = &mut editor.document;
    let request = scope.spatial.begin().unwrap();
    assert!(
        scope
            .spatial
            .publish(request, metadata, &scope.state.project, &inputs)
            .unwrap()
    );
}

fn unavailable_regions(editor: &mut Editor, ids: &[SourceId]) {
    let mut metadata = (*editor.document.spatial.ready()).clone();
    for row in metadata
        .groups
        .iter_mut()
        .flat_map(|group| &mut group.sources)
    {
        if ids.contains(&row.input.source) {
            row.picture = None;
        }
    }
    publish_regions(editor, metadata);
}

fn click_action(h: &mut Harness<'_, Editor>, label: &str) {
    h.get_by_role_and_label(egui::accesskit::Role::Button, label)
        .scroll_to_me();
    h.try_run_realtime().unwrap();
    h.get_by_role_and_label(egui::accesskit::Role::Button, label)
        .click();
    h.step();
    h.step();
    wait_for(h, |editor| editor.document.spatial_preparing.is_none());
}

fn prior_crop(h: &mut Harness<'_, Editor>) -> Crop {
    let crop = h.update(|e| {
        let a = e.document.visit.canvas.ready.as_ref().unwrap().area;
        let crop = Crop::from_region(Rect {
            x: a.x + a.width / 4,
            y: a.y + a.height / 4,
            width: a.width / 2,
            height: a.height / 2,
        });
        *e.photo_crop_mut() = Some(crop);
        crop
    });
    h.step();
    save_existing_project(h);
    crop
}

fn wait_crop(h: &mut Harness<'_, Editor>, crop: Crop) {
    h.read(|editor| assert!(!editor.document.auto_crop.reviewing()));
    wait_for(h, |e| {
        assert!(
            e.document.visit.working_view.error.is_none(),
            "{:?}",
            e.document.visit.working_view.error
        );
        !e.document.visit.working_view.updating
            && e.document
                .visit
                .working_view
                .displayed
                .as_ref()
                .is_some_and(|v| v.frame().composition.crop() == crop)
    });
    h.read(|editor| {
        assert_eq!(
            editor
                .document
                .visit
                .canvas
                .last_layout
                .unwrap()
                .0
                .composition
                .crop(),
            crop
        )
    });
    let timing = h.read(|editor| {
        Arc::new(SelectionTiming::new(
            editor.document.visit.current_source,
            Instant::now(),
        ))
    });
    h.update(|editor| editor.document.visit.canvas.selection_timing = Some(timing.clone()));
    h.step();
    h.render().unwrap();
    assert!(timing.ready_was_painted());
    let input = h.read(|editor| editor.scope_request().unwrap());
    assert_eq!(input.frame().composition.crop(), crop);
    let scope_binding = input;
    let view = scope_binding.view().clone();
    h.read(|editor| {
        assert!(Arc::ptr_eq(
            &view,
            editor
                .document
                .visit
                .working_view
                .displayed
                .as_ref()
                .unwrap()
        ))
    });
}

fn assert_lifecycle(h: &Harness<'_, Editor>, size: egui::Vec2) {
    let canvas = h.read(|editor| {
        editor
            .document
            .crop_edit()
            .and_then(|e| e.layout)
            .map(|l| l.canvas)
            .or_else(|| {
                editor
                    .document
                    .visit
                    .canvas
                    .last_layout
                    .map(|(l, _)| l.canvas)
            })
            .unwrap()
    });
    for label in ["Apply", "Cancel"] {
        let rect = h
            .get_by_role_and_label(egui::accesskit::Role::Button, label)
            .rect();
        assert!(
            rect.left() >= canvas.left()
                && rect.right() <= canvas.right()
                && rect.top() >= canvas.bottom()
                && rect.bottom() <= size.y,
            "{label}: {rect:?}, {canvas:?}"
        );
    }
    assert!(
        h.query_by_role_and_label(egui::accesskit::Role::Button, "Done")
            .is_none()
    );
    assert!(h.query_by_label("Show crop overlay").is_none());
}

#[test]
fn unavailable_outlines_have_compact_tool_and_thumbnail_cues_at_both_layouts() {
    for (name, size, width) in [
        ("normal", egui::vec2(1100., 800.), 315.),
        ("narrow", egui::vec2(800., 600.), 270.),
    ] {
        setup(|mut h, _directory| {
            set_layout(&mut h, size, width);
            let ids = h.read(|editor| {
                editor
                    .document
                    .state
                    .project
                    .source_ids()
                    .collect::<Vec<_>>()
            });
            h.update(|e| {
                let mut metadata = (*e.document.spatial.ready()).clone();
                metadata.groups[0].sources[0].picture = None;
                metadata.groups[0].sources[1]
                    .picture
                    .as_mut()
                    .unwrap()
                    .boundaries[0] = crate::spatial_metadata::Boundary::Unknown;
                publish_regions(e, metadata);
            });
            h.step();
            save_existing_project(&mut h);
            let before = h.read(|editor| editor.document.state.project.clone());
            stage(&mut h, "Roll");
            click_action(&mut h, "Auto-crop roll");
            overlay::wait_context(&mut h);
            h.read(|editor| {
                assert!(
                    editor
                        .auto_crop_outline(editor.active_canvas().last_layout.unwrap().0)
                        .is_none()
                )
            });
            let cue = h.get_by_label("Tool warning");
            assert!(
                cue.accesskit_node()
                    .description()
                    .unwrap()
                    .contains("picture region is unavailable")
            );
            assert_eq!(
                h.get_all_by_role_and_label(egui::accesskit::Role::Image, "Photo warning")
                    .count(),
                2
            );
            let point = h
                .get_all_by_role_and_label(egui::accesskit::Role::Image, "Photo warning")
                .find(|n| {
                    n.accesskit_node()
                        .description()
                        .unwrap()
                        .contains("picture extent is unresolved")
                })
                .unwrap()
                .rect()
                .center();
            h.hover_at(point);
            for pressed in [true, false] {
                h.event(egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            h.step();
            h.step();
            wait_for(&mut h, |e| {
                !e.interaction_blocked() && e.document.visit.canvas.ready.is_some()
            });
            h.read(|editor| {
                assert_eq!(
                    editor.document.visit.current_source,
                    Some(ids[1]),
                    "badge hover must not steal photo selection"
                )
            });
            assert!(
                h.get_by_label("Tool warning")
                    .accesskit_node()
                    .description()
                    .unwrap()
                    .contains("picture extent is unresolved")
            );
            assert_lifecycle(&h, size);
            save_capture(&h.render().unwrap(), &format!("crop-warning-{name}"));
            h.get_by_label("crop-2.dng").click();
            h.step();
            wait_for(&mut h, |e| {
                !e.interaction_blocked() && e.document.visit.canvas.ready.is_some()
            });
            overlay::wait_context(&mut h);
            assert!(h.query_by_label("Tool warning").is_none());
            h.read(|editor| {
                assert!(
                    editor
                        .auto_crop_outline(editor.active_canvas().last_layout.unwrap().0)
                        .is_some()
                )
            });
            click_action(&mut h, "Cancel");
            h.read(|editor| assert_eq!(editor.document.state.project, before));
            assert_eq!(
                h.query_all_by_role_and_label(egui::accesskit::Role::Image, "Photo warning")
                    .count(),
                0
            );
            for name in ["crop-0.dng", "crop-1.dng"] {
                assert!(
                    !h.get_by_label(name)
                        .accesskit_node()
                        .description()
                        .is_some_and(|d| d.contains("crop proposal"))
                );
            }
            h.update(|editor| {
                let ids = editor
                    .document
                    .state
                    .project
                    .source_ids()
                    .collect::<Vec<_>>();
                unavailable_regions(editor, &ids);
            });
            h.step();
            save_existing_project(&mut h);
            let before = h.read(|editor| editor.document.state.project.clone());
            click_action(&mut h, "Auto-crop roll");
            overlay::wait_context(&mut h);
            assert!(h.get_by_label("Apply").accesskit_node().is_disabled());
            assert!(
                h.query_by_role_and_label(egui::accesskit::Role::Slider, "Margin")
                    .is_none()
            );
            assert_eq!(
                h.get_all_by_role_and_label(egui::accesskit::Role::Image, "Photo warning")
                    .count(),
                3
            );
            h.get_by_label("Tool warning");
            assert_lifecycle(&h, size);
            save_capture(
                &h.render().unwrap(),
                &format!("crop-all-unavailable-{name}"),
            );
            click_action(&mut h, "Cancel");
            h.read(|editor| assert_eq!(editor.document.state.project, before));
            h.read(|editor| assert!(!editor.document.dirty()));
            stage(&mut h, "Photo");
            click_action(&mut h, "Crop & straighten");
            workflow::enter_numeric(&mut h, "Angle", "2.3");
            let draft = h.read(|editor| editor.document.crop_edit().unwrap().draft);
            click_action(&mut h, "Auto-crop");
            h.read(|editor| assert_eq!(editor.document.crop_edit().unwrap().draft, draft));
            assert!(
                h.get_by_label("Tool warning")
                    .accesskit_node()
                    .description()
                    .unwrap()
                    .contains("Automatic crop unavailable")
            );
            assert_eq!(
                h.get_all_by_role_and_label(egui::accesskit::Role::Image, "Photo warning")
                    .count(),
                1
            );
            click_action(&mut h, "Cancel");
            h.read(|editor| assert_eq!(editor.document.state.project, before));
            assert!(h.query_by_label("Tool warning").is_none());
            assert_eq!(
                h.query_all_by_role_and_label(egui::accesskit::Role::Image, "Photo warning")
                    .count(),
                0
            );
        });
    }
}

#[test]
fn photo_auto_crop_initializes_the_normal_crop_draft_at_both_layouts() {
    for (name, size, width) in [
        ("normal", egui::vec2(1100., 800.), 315.),
        ("narrow", egui::vec2(800., 600.), 270.),
    ] {
        setup(|mut h, _directory| {
            set_layout(&mut h, size, width);
            stage(&mut h, "Photo");
            let old = prior_crop(&mut h);
            let before = h.read(|editor| editor.document.state.project.clone());
            let source = h.read(|editor| editor.document.visit.current_source.unwrap());
            assert!(
                h.query_by_role_and_label(egui::accesskit::Role::Button, "Auto-crop")
                    .is_none()
            );
            let shelf = h
                .get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
                .rect();
            click_action(&mut h, "Crop & straighten");
            workflow::enter_numeric(&mut h, "Angle", "2.3");
            click_action(&mut h, "Auto-crop");
            let proposed = margin::expected_crop(&h, source, 0.5);
            h.read(|editor| assert_eq!(editor.document.crop_edit().unwrap().draft, proposed));
            h.read(|editor| assert!(!editor.document.auto_crop.reviewing()));
            h.read(|editor| assert_eq!(editor.document.state.project, before));
            h.read(|editor| assert_eq!(editor.photo_crop(), Some(old)));
            h.read(|editor| assert!(!editor.document.dirty()));
            assert_eq!(
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Crop & straighten")
                    .rect(),
                shelf
            );
            assert_lifecycle(&h, size);
            save_capture(&h.render().unwrap(), &format!("simple-photo-crop-{name}"));
            click_action(&mut h, "Cancel");
            h.read(|editor| assert!(editor.document.crop_edit().is_none()));
            h.read(|editor| assert_eq!(editor.document.state.project, before));
            wait_crop(&mut h, old);
            click_action(&mut h, "Crop & straighten");
            click_action(&mut h, "Auto-crop");
            click_action(&mut h, "Apply");
            let mut expected = before;
            expected.source_mut(source).unwrap().crop = Some(proposed);
            h.read(|editor| assert_eq!(editor.document.state.project, expected));
            h.read(|editor| assert_eq!(editor.photo_crop(), Some(proposed)));
            wait_crop(&mut h, proposed);
            click_action(&mut h, "Dust repair");
            h.read(|editor| assert!(editor.dusting()));
            click_action(&mut h, "Done");
            h.read(|editor| assert_eq!(editor.document.state.project, expected));
        });
    }
}

#[test]
fn photo_auto_crop_drawer_updates_only_its_draft_and_dust_can_switch_directly_to_crop() {
    for (size, width) in [
        (egui::vec2(1100., 800.), 315.),
        (egui::vec2(800., 600.), 270.),
    ] {
        setup(|mut h, _directory| {
            set_layout(&mut h, size, width);
            stage(&mut h, "Photo");
            let (id, accepted, normal) = h.read(|editor| {
                (
                    editor.document.visit.current_source.unwrap(),
                    editor.document.state.project.clone(),
                    editor.document.visit.canvas.viewport,
                )
            });
            click_action(&mut h, "Dust repair");
            h.read(|editor| assert!(editor.dusting()));
            click_action(&mut h, "Crop & straighten");
            h.read(|editor| {
                assert!(editor.cropping());
                assert!(!editor.dusting());
            });
            let before = h.read(|editor| editor.document.crop_edit().unwrap().draft);
            let state = h.read(|editor| editor.document.crop_state().unwrap());
            let weak = std::rc::Rc::downgrade(&state);
            drop(state);
            click_action(&mut h, "Auto-crop");
            wait_for(&mut h, |editor| !editor.document.crop_auto_crop_pending());
            let expected = margin::expected_crop(&h, id, h.read(|editor| editor.auto_crop_margin));
            h.read(|editor| {
                let edit = editor.document.crop_edit().unwrap();
                assert_eq!(edit.draft, expected);
                assert_ne!(
                    edit.draft, before,
                    "the drawer action must perform a proposal"
                );
                assert!(edit.auto_problem.is_none(), "{:?}", edit.auto_problem);
                assert_eq!(editor.document.state.project, accepted);
                assert_eq!(editor.document.visit.canvas.viewport, normal);
                assert!(!editor.document.dirty());
            });
            click_action(&mut h, "Reset draft");
            h.read(|editor| {
                assert!(editor.cropping(), "header reset keeps the interaction open");
                assert_eq!(editor.document.crop_edit().unwrap().draft, before);
                assert_eq!(editor.document.state.project, accepted);
                assert_eq!(editor.document.visit.canvas.viewport, normal);
                assert!(!editor.document.dirty());
            });
            h.get_by_label("Cancel").click();
            h.step();
            wait_for(&mut h, |editor| !editor.cropping());
            assert!(
                weak.upgrade().is_none(),
                "surface and completed task release shared draft"
            );
            h.read(|editor| {
                assert_eq!(editor.document.state.project, accepted);
                assert_eq!(editor.document.visit.canvas.viewport, normal);
            });
            click_action(&mut h, "Crop & straighten");
            click_action(&mut h, "Auto-crop");
            wait_for(&mut h, |editor| !editor.document.crop_auto_crop_pending());
            h.get_by_label("Apply").click();
            h.step();
            wait_for(&mut h, |editor| !editor.cropping());
            h.read(|editor| {
                assert_eq!(editor.photo_crop(), Some(expected));
                assert_eq!(
                    editor.document.project.source(id).unwrap().crop,
                    Some(expected)
                );
                assert_eq!(
                    editor.history_label(crate::editor::history::Direction::Undo),
                    Some("Crop")
                );
            });
        });
    }
}

#[test]
fn roll_shelf_keeps_orientation_and_tools_fixed_and_preserves_photo_exceptions() {
    for (name, size, width) in [
        ("normal", egui::vec2(1100., 800.), 315.),
        ("narrow", egui::vec2(800., 600.), 270.),
    ] {
        setup(|mut h, _directory| {
            set_layout(&mut h, size, width);
            stage(&mut h, "Roll");
            let before = h.read(|editor| editor.document.state.project.clone());
            for label in [
                "Turn left",
                "Turn right",
                "Flip horizontal",
                "Flip vertical",
                "Reset scan orientation",
                "Analyze",
                "Auto-crop roll",
            ] {
                let rect = h
                    .get_by_role_and_label(egui::accesskit::Role::Button, label)
                    .rect();
                assert!(
                    rect.min.x >= size.x - width
                        && rect.max.x <= size.x
                        && rect.min.y > 0.
                        && rect.max.y < size.y,
                    "{label}: {rect:?}"
                );
            }
            let shelf = h
                .get_by_role_and_label(egui::accesskit::Role::Button, "Turn left")
                .rect();
            click_action(&mut h, "Reset scan orientation");
            click_action(&mut h, "Turn left");
            click_action(&mut h, "Flip horizontal");
            let mut expected = before;
            expected.orientation = Orientation::default();
            expected.orientation.turn_counterclockwise();
            expected.orientation.flip_horizontal = true;
            h.read(|editor| assert_eq!(editor.document.state.project, expected));
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Exposure")
                .scroll_to_me();
            h.try_run_realtime().unwrap();
            assert_eq!(
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Turn left")
                    .rect(),
                shelf
            );
            save_capture(&h.render().unwrap(), &format!("simple-roll-shelf-{name}"));
        });
    }
}

#[test]
fn missing_film_does_not_remove_roll_proposals_or_trim_their_applied_nominal_frames() {
    for size in [egui::vec2(1440., 1000.), egui::vec2(900., 900.)] {
        setup(|mut h, _directory| {
            h.set_size(size);
            h.step();
            let expected = h.update(|editor| {
                let mut metadata = (*editor.document.spatial.ready()).clone();
                let expected: Vec<_> = metadata.groups[0]
                    .sources
                    .iter()
                    .map(|r| {
                        (
                            r.input.source,
                            crate::auto_crop::propose_spatial(r).unwrap(),
                        )
                    })
                    .collect();
                let row = &mut metadata.groups[0].sources[0];
                row.observation.as_mut().unwrap().boundaries[0] =
                    crate::spatial_metadata::Boundary::Unknown;
                let plane = row.picture.as_ref().unwrap().boundaries[0].plane().unwrap();
                row.picture.as_mut().unwrap().boundaries[0] =
                    crate::spatial_metadata::Boundary::Inferred { plane };
                row.film = Some(crate::spatial_metadata::Region {
                    angle: 0.,
                    skew: 0.,
                    boundaries: [
                        crate::spatial_metadata::Boundary::Measured {
                            plane: [1., 0., 120.],
                        },
                        crate::spatial_metadata::Boundary::Unknown,
                        crate::spatial_metadata::Boundary::Unknown,
                        crate::spatial_metadata::Boundary::Unknown,
                    ],
                });
                row.material = Some(crate::scan_regions::Material {
                    size: [768, 512],
                    xs: vec![128, 640],
                    ys: vec![256],
                    labels: "LF".into(),
                });
                metadata.groups[0].common_size =
                    crate::spatial_metadata::CommonSize::fit(&metadata.groups[0].sources);
                publish_regions(editor, metadata);
                editor.auto_crop_margin = 0.;
                expected
            });
            let before = h.read(|editor| editor.document.state.project.clone());
            stage(&mut h, "Roll");
            click_action(&mut h, "Auto-crop roll");
            overlay::wait_context(&mut h);
            assert!(!h.get_by_label("Apply").accesskit_node().is_disabled());
            assert!(h.query_by_label("Tool warning").is_none());
            h.read(|editor| {
                for (id, crop) in &expected {
                    assert_eq!(editor.auto_crop_preview(*id), Some(Some(*crop)));
                }
                assert_eq!(editor.document.state.project, before);
            });
            click_action(&mut h, "Apply");
            h.read(|editor| {
                for (id, crop) in &expected {
                    assert_eq!(
                        editor.document.state.project.source(*id).unwrap().crop,
                        Some(*crop),
                        "availability cannot trim the nominal photographic crop"
                    );
                }
            });
        });
    }
}

#[test]
fn whole_roll_entry_ignores_selection_and_keeps_abstentions_unchanged() {
    setup(|mut h, _directory| {
        let ids = h.read(|editor| {
            editor
                .document
                .state
                .project
                .source_ids()
                .collect::<Vec<_>>()
        });
        h.update(|e| {
            unavailable_regions(e, &[ids[1]]);
        });
        h.step();
        save_existing_project(&mut h);
        let before = h.read(|editor| editor.document.state.project.clone());
        h.read(|editor| {
            assert!(
                editor.document.roll_selection.contains(ids[0])
                    && !editor.document.roll_selection.contains(ids[2])
            )
        });
        stage(&mut h, "Roll");
        click_action(&mut h, "Auto-crop roll");
        overlay::wait_context(&mut h);
        h.read(|editor| {
            assert!(
                editor.status.contains("2 proposed, 1 skipped"),
                "{}",
                editor.status
            )
        });
        h.read(|editor| {
            assert!(
                editor.auto_crop_preview(ids[0]).is_some()
                    && editor.auto_crop_preview(ids[2]).is_some()
                    && editor.auto_crop_preview(ids[1]).is_none()
            )
        });
        h.read(|editor| assert_eq!(editor.document.state.project, before));
        h.read(|editor| {
            assert!(!editor.document.files.pending() && editor.document.analysis_review().is_none())
        });
        let mut expected = before;
        for id in [ids[0], ids[2]] {
            expected.source_mut(id).unwrap().crop = Some(margin::expected_crop(&h, id, 0.5));
        }
        click_action(&mut h, "Apply");
        h.read(|editor| assert_eq!(editor.document.state.project, expected));
        h.read(|editor| assert!(!editor.document.auto_crop.reviewing()));
    });
}

#[test]
fn selected_look_cards_show_draft_framing_without_changing_the_accepted_recipe() {
    setup(|mut h, _directory| {
        h.update(|editor| {
            editor.document.state.project.rendering.lut = Some(Arc::new(
                crate::looks::LookAsset::new(
                    "Preview look".into(),
                    Arc::new(
                        crate::looks::Lut3D::new(2, [0.; 3], [1.; 3], vec![[0.4, 0.3, 0.2]; 8])
                            .unwrap(),
                    ),
                )
                .unwrap(),
            ))
        });
        h.step();
        save_existing_project(&mut h);
        let before = h.read(|editor| editor.document.state.project.clone());
        let source = h.read(|editor| editor.document.visit.current_source.unwrap());
        let cards_ready = |editor: &Editor| {
            editor
                .document
                .thumbnails
                .ready_count(&editor.document, editor.document.target())
                == 3
        };
        wait_for(&mut h, cards_ready);
        stage(&mut h, "Roll");
        click_action(&mut h, "Auto-crop roll");
        overlay::wait_context(&mut h);
        let record = before.source(source).unwrap();
        let projection = h.read(|editor| {
            Composition::with_crop(
                editor.document.state.fixture_area(record.id).into(),
                before.orientation,
                record.orientation.unwrap_or_default(),
                editor.auto_crop_preview(source).unwrap(),
            )
            .unwrap()
        });
        let area = h.read(|editor| editor.document.state.fixture_area(source));
        assert_ne!(
            projection,
            Composition::with_crop(
                area.into(),
                before.orientation,
                record.orientation.unwrap(),
                record.crop
            )
            .unwrap()
        );
        wait_for(&mut h, |editor| {
            editor
                .document
                .thumbnails
                .preview()
                .compositions
                .contains(&(source, projection))
        });
        h.read(|editor| assert!(cards_ready(editor)));
        h.read(|editor| assert_eq!(editor.document.state.project, before));
        h.read(|editor| assert!(!editor.document.dirty()));
        assert!(
            h.query_by_role_and_label(egui::accesskit::Role::Image, "Photo error")
                .is_none()
        );
        click_action(&mut h, "Cancel");
        h.read(|editor| assert!(!editor.document.auto_crop.reviewing()));
        wait_for(&mut h, |editor| {
            editor
                .document
                .thumbnails
                .ready_count(&editor.document, editor.document.target())
                == 3
        });
        h.read(|editor| assert_eq!(editor.document.state.project, before));
    });
}

#[test]
fn enter_applies_auto_crop_from_fullscreen_without_exiting_presentation() {
    setup(|mut h, _directory| {
        stage(&mut h, "Roll");
        click_action(&mut h, "Auto-crop roll");
        overlay::wait_context(&mut h);
        let source = h.read(|editor| editor.document.visit.current_source.unwrap());
        let expected = h.read(|editor| {
            editor
                .auto_crop_preview(source)
                .flatten()
                .expect("fixture has a crop proposal")
        });
        h.key_press(egui::Key::F);
        h.step();
        overlay::wait_context(&mut h);
        h.key_press(egui::Key::Enter);
        h.step();
        h.read(|editor| {
            assert!(editor.fullscreen_requested());
            assert!(!editor.document.auto_crop.active());
            assert_eq!(
                editor.document.project.source(source).unwrap().crop,
                Some(expected)
            );
            assert_eq!(
                editor.history_label(super::super::history::Direction::Undo),
                Some("Auto-crop")
            );
        });
    });
}

#[test]
fn fullscreen_keeps_auto_crop_review_editable_and_escape_preserves_the_draft() {
    setup(|mut h, _directory| {
        stage(&mut h, "Photo");
        let old = prior_crop(&mut h);
        let before = h.read(|editor| editor.document.state.project.clone());
        stage(&mut h, "Roll");
        click_action(&mut h, "Auto-crop roll");
        overlay::wait_context(&mut h);
        workflow::enter_numeric(&mut h, "Margin", "2");
        let draft = h
            .read(|editor| editor.auto_crop_preview(editor.document.visit.current_source.unwrap()));
        h.key_press(egui::Key::F);
        h.step();
        h.step();
        h.read(|editor| {
            assert!(
                editor.fullscreen.is_some()
                    && editor.document.auto_crop.reviewing()
                    && editor.auto_crop_context()
            )
        });
        assert!(
            !h.get_by_role_and_label(egui::accesskit::Role::Button, "Apply")
                .accesskit_node()
                .is_disabled()
        );
        overlay::wait_context(&mut h);
        let layout = h.read(|editor| editor.canvas_frame.layout.unwrap().0);
        let q = h.read(|editor| editor.auto_crop_outline(layout).unwrap());
        let end =
            q[0] + ((q[1] - q[0]).normalized() + (q[3] - q[0]).normalized()) * layout.scale * 6.;
        drag(&mut h, q[0], end);
        let edited = h
            .read(|editor| editor.auto_crop_preview(editor.document.visit.current_source.unwrap()));
        assert_ne!(edited, draft);
        h.read(|editor| assert_eq!(editor.photo_crop(), Some(old)));
        h.read(|editor| assert!(editor.document.auto_crop.reviewing()));
        h.read(|editor| assert_eq!(editor.document.state.project, before));
        h.key_press(egui::Key::Escape);
        h.step();
        h.update(|editor| editor.fullscreen_changed(false));
        h.step();
        overlay::wait_context(&mut h);
        h.read(|editor| assert!(editor.fullscreen.is_none()));
        h.read(|editor| {
            assert_eq!(
                editor.auto_crop_preview(editor.document.visit.current_source.unwrap()),
                edited
            )
        });
        h.key_press(egui::Key::Escape);
        h.step();
        h.step();
        h.read(|editor| assert!(!editor.document.auto_crop.reviewing()));
        h.read(|editor| assert_eq!(editor.document.state.project, before));
        h.read(|editor| assert!(!editor.document.dirty()));
        wait_crop(&mut h, old);
    });
}
