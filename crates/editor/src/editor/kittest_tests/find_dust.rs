use super::*;
use crate::editor::history::Direction;

#[test]
fn narrow_viewer_keeps_find_dust_and_review_actions_in_separate_surfaces() {
    use egui::accesskit::Role;

    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.add_raws(vec![fixture("dust-pair.dng")], cx));
        wait_opened_photo(&mut h);
        h.update(|editor| editor.set_dmin(Some(DVec3::splat(0.8))));
        set_layout(&mut h, egui::vec2(800., 600.), 270.);
        let before = h.read(|editor| editor.document.accepted().project.clone());
        stage(&mut h, "Photo");
        let exposure = h.get_by_role_and_label(Role::Slider, "Exposure");
        exposure.scroll_to_me();
        h.try_run_realtime().unwrap();
        let launch = h.get_by_role_and_label(Role::Button, "Find dust");
        let toolbar = launch.rect();
        let fit = h.get_by_label("Fit").rect();
        assert!(toolbar.left() > fit.right() && toolbar.center().y == fit.center().y);
        launch.click();
        h.step();
        wait_for_with_timeout(&mut h, Duration::from_secs(30), |editor| {
            editor.finding_dust() && editor.status.get() == "Review the suggested locations"
        });
        let track = h.get_by_role_and_label(Role::Slider, "Sensitivity").rect();
        let guidance = h.get_by_label("Select spots to repair.").rect();
        assert!(h.ctx.content_rect().contains_rect(guidance));
        assert!(guidance.bottom() <= track.top());
        drag(
            &mut h,
            track.center(),
            track.right_center() - egui::vec2(1., 0.),
        );
        h.get_by_label("#1");
        let header = h.get_by_label("Active tool: Find dust").rect();
        let cancel = h.get_by_role_and_label(Role::Button, "Cancel");
        assert!(header.left() >= toolbar.right() && header.bottom() < track.top());
        assert!(h.ctx.content_rect().contains_rect(cancel.rect()));
        assert!(!cancel.accesskit_node().is_disabled());
        assert_eq!(
            h.get_by_role_and_label(Role::Button, "Find dust").rect(),
            toolbar
        );
        save_capture(&h.render().unwrap(), "viewer-toolbar-find-dust-narrow");
        h.ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.;
            style.interaction.show_tooltips_only_when_still = false;
        });
        h.hover_at(h.get_by_label("Create 2 repairs").rect().center());
        h.run_steps(2);
        assert!(
            crate::editor::tests::ui_labels(h.output().clone())
                .iter()
                .any(|(label, _)| label == "Create 2 repairs (Enter).")
        );

        let inspect = "Inspect candidate 1";
        scroll_to_control(&mut h, Role::Button, inspect);
        h.get_by_role_and_label(Role::Button, inspect).focus();
        h.step();
        h.key_press(egui::Key::Enter);
        wait_for(&mut h, |editor| {
            editor.document.view().viewport().zoom == Some(1.)
        });
        assert_eq!(
            h.get_by_label("#1").accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::True),
            "inspection must not uncheck the repair"
        );
        let inspected = h.read(|editor| editor.document.view().viewport());
        h.get_by_label("#1").click();
        h.step();
        assert_eq!(
            h.get_by_label("#1").accesskit_node().toggled(),
            Some(egui::accesskit::Toggled::False)
        );
        h.read(|editor| assert_eq!(editor.document.view().viewport(), inspected));

        h.get_by_role_and_label(Role::Button, "Cancel").click();
        h.step();
        h.read(|editor| {
            assert!(!editor.finding_dust());
            assert_eq!(editor.document.accepted().project, before);
        });
    });
}

#[test]
fn find_dust_opens_only_after_the_film_base_is_measured() {
    use egui::accesskit::Role;

    editor_harness(|mut h, _| {
        h.enter(|editor, cx| editor.add_raws(vec![fixture("dust-pair.dng")], cx));
        wait_opened_photo(&mut h);
        let before = h.read(|editor| {
            assert!(!editor.input().ready());
            assert!(editor.document.view().area().is_some());
            editor.document.accepted().project.clone()
        });
        let launch = h.get_by_role_and_label(Role::Button, "Find dust");
        assert!(launch.accesskit_node().is_disabled());
        h.enter(|editor, cx| {
            editor.apply_photo_action(photo_toolbar::Action::FindDust, cx);
            assert!(!editor.finding_dust());
            assert!(!editor.activities.has_modal());
            assert!(editor.document.view().showing_source());
            assert_eq!(editor.document.accepted().project, before);
        });

        h.update(|editor| editor.set_dmin(Some(DVec3::splat(0.8))));
        h.step();
        let launch = h.get_by_role_and_label(Role::Button, "Find dust");
        assert!(!launch.accesskit_node().is_disabled());
        launch.click();
        h.step();
        wait_for_with_timeout(&mut h, Duration::from_secs(30), |editor| {
            editor.finding_dust() && editor.status.get() == "Review the suggested locations"
        });
        let approve = h.get_by_role_and_label(Role::Button, "Create 2 repairs");
        assert!(!approve.accesskit_node().is_disabled());
        h.read(|editor| assert!(!editor.document.view().showing_source()));
    });
}

#[test]
fn digital_photos_allow_manual_repair_but_not_find_dust() {
    use egui::accesskit::Role;

    editor_harness(|mut h, _| {
        stage(&mut h, "Conversion");
        h.get_by_role_and_label(Role::RadioButton, "Digital")
            .click();
        h.step();
        h.enter(|editor, cx| editor.add_raws(vec![fixture("dust-pair.dng")], cx));
        wait_opened_photo(&mut h);

        let find = h.get_by_role_and_label(Role::Button, "Find dust");
        assert!(find.accesskit_node().is_disabled());
        h.ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.;
            style.interaction.show_tooltips_only_when_still = false;
        });
        h.hover_at(find.rect().center());
        h.run_steps(2);
        assert!(
            crate::editor::tests::ui_labels(h.output().clone())
                .iter()
                .any(|(label, _)| label.contains("Use Repair")),
            "the disabled detector should point digital photographers to Repair"
        );
        h.enter(|editor, cx| {
            editor.apply_photo_action(photo_toolbar::Action::FindDust, cx);
            assert!(!editor.finding_dust());
            assert!(!editor.activities.has_modal());
        });

        let repair = h.get_by_role_and_label(Role::Button, "Repair");
        assert!(!repair.accesskit_node().is_disabled());
        repair.click();
        h.step();
        h.read(|editor| assert!(editor.repairing()));
    });
}

#[test]
#[ignore = "requires a private ANTITONE_DUST_TEST_RAW with several findings"]
fn private_find_dust_review_and_repaired_canvas() {
    let raw = PathBuf::from(std::env::var_os("ANTITONE_DUST_TEST_RAW").unwrap());
    editor_harness(|mut h, capture| {
        h.enter(|e, cx| e.add_raws(vec![raw], cx));
        wait_opened_photo(&mut h);
        h.update(|e| {
            let photo_id = e.document.view().loaded().unwrap().capture;
            let camera =
                CameraReference::new(&photo_id, fixture_evaluation(), &fixture_gpu().1).unwrap();
            let area = photo_id.area();
            let mut channels: [Vec<f64>; 3] = Default::default();
            for y in (area.y + area.height / 4..area.bottom() - area.height / 4).step_by(97) {
                for x in (area.x + area.width / 4..area.right() - area.width / 4).step_by(97) {
                    let rgb = camera.sample([x, y]).unwrap().to_array();
                    for i in 0..3 {
                        channels[i].push(rgb[i]);
                    }
                }
            }
            for c in &mut channels {
                c.sort_by(f64::total_cmp);
            }
            e.set_dmin(Some(DVec3::from_array(std::array::from_fn(|i| {
                channels[i][channels[i].len() * 98 / 100]
            }))));
            e.set_gamma(1.0);
            e.set_test_photo_settings(|photo| {
                photo.exposure = if std::env::var_os("ANTITONE_TRIAL_WINDOW").is_some() {
                    0.
                } else {
                    1.5
                }
            });
            e.document.view().set_source(false);
        });
        let trial = std::env::var("ANTITONE_STRAND_TRIAL").as_deref() == Ok("1");
        if trial {
            let frame: [u32; 4] =
                serde_json::from_str(&std::env::var("ANTITONE_TRIAL_WINDOW").unwrap()).unwrap();
            let orientation =
                serde_json::from_str(&std::env::var("ANTITONE_TRIAL_ORIENTATION").unwrap())
                    .unwrap();
            h.update(|e| {
                e.edit_photo_geometry("Trial framing", |o, c| {
                    *o = orientation;
                    *c = Some(crate::crop::Crop::from_region(frame.into()));
                    Ok(())
                })
                .unwrap()
            });
            if let Some(path) = std::env::var_os("ANTITONE_TRIAL_PROJECT") {
                let path = PathBuf::from(path);
                if !path.exists() {
                    h.enter(|e, cx| {
                        e.save_project(path.clone(), crate::project::Save::New, None, cx)
                    });
                    wait_for(&mut h, |e| !e.interaction_blocked());
                    assert!(path.exists());
                }
            }
        }
        stage(&mut h, "Photo");
        let before = h.read(|e| e.document.accepted().project.clone());
        let open = |h: &mut Harness<'_, Editor>| {
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Find dust")
                .click();
            h.step();
            h.read(|e| assert!(e.finding_dust() && !e.repairing(), "{}", e.status));
        };
        open(&mut h);
        wait_for(&mut h, |e| e.activities.has_modal());
        h.update(|e| e.activities.elapse(Duration::from_secs(1)));
        h.run_steps(3);
        h.get_by_label("Cancel search").click();
        h.step();
        wait_for(&mut h, |e| !e.finding_dust());
        open(&mut h);
        wait_for_with_timeout(
            &mut h,
            Duration::from_secs(if trial { 300 } else { 90 }),
            |e| {
                assert!(e.finding_dust(), "{}", e.status);
                e.status.get() == "Review the suggested locations"
            },
        );
        let wait_patch = |h: &mut Harness<'_, Editor>, rank: usize| {
            let until = std::time::Instant::now() + Duration::from_secs(30);
            while h
                .query_by_label(&format!("Inspect candidate {rank}"))
                .is_none_or(|node| node.accesskit_node().description().is_some())
            {
                assert!(
                    std::time::Instant::now() < until,
                    "visible patch {rank} did not render"
                );
                h.step();
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        h.step();
        wait_patch(&mut h, 1);
        save_capture(&h.render().unwrap(), "find-fit");
        let count = (1..=1201)
            .find(|n| h.query_by_label(&format!("#{n}")).is_none())
            .unwrap()
            - 1;
        assert!(count >= 2);
        let rank: usize = std::env::var("ANTITONE_DUST_TEST_RANK")
            .ok()
            .map_or(1, |v| v.parse().unwrap());
        let press = |h: &mut Harness<'_, Editor>, label: &str| {
            h.get_by_label(label).scroll_to_me();
            for _ in 0..24 {
                h.step();
            }
            h.get_by_label(label).click();
            h.step();
        };
        if trial {
            let sites: Vec<[u32; 2]> =
                serde_json::from_str(&std::env::var("ANTITONE_TRIAL_SITES").unwrap()).unwrap();
            let [x, y] = sites[0];
            let point = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
            let fit = h.read(|e| e.document.view().viewport());
            let checkbox = format!("#{rank}");
            let on_canvas = |h: &Harness<'_, Editor>| {
                h.read(|e| e.canvas_layout().unwrap().0.screen_point(point))
            };
            h.hover_at(on_canvas(&h));
            h.step();
            assert_eq!(
                h.output().platform_output.cursor_icon,
                egui::CursorIcon::PointingHand
            );
            click_photo_at(&mut h, point, egui::Modifiers::NONE);
            wait_patch(&mut h, rank);
            h.read(|e| assert_eq!(fit, e.document.view().viewport()));
            h.get_by_label(&format!("Create {count} repairs"));

            h.event(egui::Event::ModifiersChanged(egui::Modifiers::ALT));
            click_photo_at(&mut h, point, egui::Modifiers::ALT);
            h.event(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
            h.step();
            assert_eq!(
                h.get_by_label(&checkbox).accesskit_node().toggled(),
                Some(egui::accesskit::Toggled::False)
            );
            h.get_by_label(&format!("Create {} repairs", count - 1));
            h.read(|e| assert_eq!(fit, e.document.view().viewport()));
            save_capture(&h.render().unwrap(), "canvas-unchecked");

            // The omitted outline no longer intercepts the photograph's click-to-zoom.
            click_photo_at(&mut h, point, egui::Modifiers::NONE);
            h.read(|e| assert_eq!(e.document.view().viewport().zoom, Some(1.)));
            press(&mut h, &checkbox);
            let start = on_canvas(&h);
            let zoomed = h.read(|e| e.document.view().viewport());
            drag(&mut h, start, start + egui::vec2(28., 12.));
            h.read(|e| {
                assert_ne!(zoomed, e.document.view().viewport());
                assert_eq!(e.document.view().viewport().zoom, Some(1.));
            });
            h.get_by_label(&format!("Create {count} repairs"));
            press(&mut h, "Show location outlines");
            click_photo_at(&mut h, point, egui::Modifiers::NONE);
            h.read(|e| assert_eq!(e.document.view().viewport().zoom, None));
            press(&mut h, "Show location outlines");
        }
        press(&mut h, "Uncheck all");
        if trial {
            assert_eq!(
                count,
                std::env::var("ANTITONE_TRIAL_COUNT")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap()
            );
            press(&mut h, "Show location outlines");
            press(&mut h, "Show location outlines");
        }
        {
            let track = h
                .get_by_role_and_label(egui::accesskit::Role::Slider, "Sensitivity")
                .rect();
            drag(
                &mut h,
                track.center(),
                track.right_center() - egui::vec2(1., 0.),
            );
            h.get_by_label(&format!("#{}", count + 1));
            if trial {
                let expanded = (count + 1..=1201)
                    .find(|n| h.query_by_label(&format!("#{n}")).is_none())
                    .unwrap()
                    - 1;
                eprintln!("Default {count}; maximum {expanded} grouped suggestions");
                h.get_by_label(&format!(
                    "Create {} repair{}",
                    expanded - count,
                    if expanded - count == 1 { "" } else { "s" }
                ));
            }
            let wider = h
                .get_by_role_and_label(egui::accesskit::Role::Slider, "Sensitivity")
                .rect();
            assert!(
                (wider.left() - track.left()).abs() < 1.
                    && (wider.width() - track.width()).abs() < 1.,
                "sidebar shifted: {track:?} -> {wider:?}"
            );
            drag(
                &mut h,
                track.right_center() - egui::vec2(1., 0.),
                track.center(),
            );
        }
        h.get_by_label("Create 0 repairs");
        assert!(h.query_by_label(&format!("#{}", count + 1)).is_none());
        press(&mut h, &format!("#{rank}"));
        wait_patch(&mut h, rank);
        press(&mut h, &format!("Inspect candidate {rank}"));
        h.step();
        wait_for(&mut h, |e| {
            e.document.view().viewport().zoom == Some(1.)
                && e.document.view().preview().working.idle()
        });
        h.read(|e| assert_eq!(before, e.document.accepted().project));
        save_capture(&h.render().unwrap(), "find-inspection");
        press(&mut h, "Create 1 repair");
        h.step();
        wait_for_with_timeout(&mut h, Duration::from_secs(180), |e| !e.finding_dust());
        h.read(|e| assert_ne!(before, e.document.accepted().project, "{}", e.status));
        wait_for_repairs(&mut h, 1);
        h.step();
        if trial {
            let sites: Vec<[u32; 2]> =
                serde_json::from_str(&std::env::var("ANTITONE_TRIAL_SITES").unwrap()).unwrap();
            h.read(|e| {
                let document = e.document.accepted();
                let mask = &document
                    .repairs(e.document.view().id().unwrap())
                    .unwrap()
                    .repairs()[0]
                    .mask;
                for site in sites {
                    assert!(
                        mask.contains(site),
                        "item {rank} mask at {:?} does not contain {site:?}",
                        mask.origin()
                    );
                }
            });
        }
        let repaired = h.read(|e| e.repair_images()[0].clone());
        assert!(!repaired.pixels().is_empty());
        let save_detail = |h: &mut Harness<'_, Editor>, name: &str| {
            save_capture(&h.render().unwrap(), name);
            if let Some(dir) = std::env::var_os("ANTITONE_UI_CAPTURE") {
                let (layout, ppp) = h.read(|e| e.canvas_layout().unwrap());
                let center = layout.canvas.center() * ppp;
                let c = capture.borrow();
                let mut bytes = Vec::new();
                for y in center.y as usize - 128..center.y as usize + 128 {
                    for x in center.x as usize - 128..center.x as usize + 128 {
                        for v in &c.pixels[y * c.size[0] as usize + x][..3] {
                            bytes.extend(v.to_le_bytes());
                        }
                    }
                }
                std::fs::write(PathBuf::from(dir).join(format!("{name}-256.f32")), bytes).unwrap();
            }
        };
        save_detail(&mut h, "find-repaired");
        h.enter(|e, cx| e.restore_history(Direction::Undo, cx));
        wait_for_repairs(&mut h, 0);
        h.read(|e| assert_eq!(before, e.document.accepted().project));
        h.step();
        save_detail(&mut h, "find-unrepaired");
    });
}
