use super::*;

#[test]
fn reordering_during_review_preserves_batch_crop_proposals() {
    setup(|mut h, _| {
        stage(&mut h, "Conversion");
        click_action(&mut h, "Auto-crop roll");
        overlay::wait_context(&mut h);
        workflow::enter_numeric(&mut h, "Margin", "1.5");
        let (order, proposals) = h.read(|e| {
            let order = e
                .document
                .accepted()
                .project
                .source_ids()
                .collect::<Vec<_>>();
            let proposals: Vec<_> = order
                .iter()
                .map(|id| e.auto_crop_preview(*id).unwrap().unwrap())
                .collect();
            (order, proposals)
        });
        let start = h.get_by_label("crop-0.dng").rect().center();
        let end = h.get_by_label("crop-2.dng").rect().right_center() - egui::vec2(4., 0.);
        drag(&mut h, start, end);
        h.read(|e| {
            assert_eq!(
                e.document
                    .accepted()
                    .project
                    .source_ids()
                    .collect::<Vec<_>>(),
                [order[1], order[2], order[0]]
            );
            assert_eq!(e.document.visit.current_source, Some(order[0]));
            assert_eq!(e.auto_crop_margin, 1.5);
            for (&id, &expected) in order.iter().zip(&proposals) {
                assert_eq!(e.auto_crop_preview(id), Some(Some(expected)));
                assert_eq!(e.document.accepted().project.source(id).unwrap().crop, None);
            }
        });
        click_action(&mut h, "Apply");
        h.read(|e| {
            for (&id, expected) in order.iter().zip(proposals) {
                assert_eq!(
                    e.document.accepted().project.source(id).unwrap().crop,
                    Some(expected)
                );
            }
        });
    });
}

#[test]
fn batch_owns_its_global_drawer_allows_grading_and_is_replaced_by_crop_at_both_layouts() {
    for (size, width) in [
        (egui::vec2(1100., 800.), 315.),
        (egui::vec2(800., 600.), 270.),
    ] {
        setup(|mut h, _directory| {
            set_layout(&mut h, size, width);
            stage(&mut h, "Conversion");
            h.get_by_role_and_label(egui::accesskit::Role::Slider, "Gamma")
                .scroll_to_me();
            h.try_run_realtime().unwrap();
            assert!(
                !h.get_by_role_and_label(egui::accesskit::Role::Slider, "Gamma")
                    .accesskit_node()
                    .is_disabled()
            );

            click_action(&mut h, "Auto-crop roll");
            overlay::wait_context(&mut h);
            let margin = h
                .get_by_role_and_label(egui::accesskit::Role::Slider, "Margin")
                .rect();
            let conversion = h
                .get_by_role_and_label(egui::accesskit::Role::Tab, "Conversion")
                .rect();
            let count = h.get_by_label("3 of 3 crops found").rect();
            assert!(count.bottom() <= margin.top());
            assert!(margin.bottom() <= conversion.top());
            let input =
                h.get_by_role_and_label(egui::accesskit::Role::RadioButton, "Film negative");
            assert!(input.accesskit_node().is_disabled());
            if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
                let shot = h.render().unwrap();
                save_capture(&shot, &format!("roll-crop-{width}-offscreen"));
            }
            let before = h.read(|editor| editor.document.accepted().project.clone());
            h.read(|editor| {
                assert!(editor.document.auto_crop_tool.is_active());
            });
            h.get_by_role_and_label(egui::accesskit::Role::Slider, "Gamma")
                .scroll_to_me();
            h.try_run_realtime().unwrap();
            assert!(
                !h.get_by_role_and_label(egui::accesskit::Role::Slider, "Gamma")
                    .accesskit_node()
                    .is_disabled()
            );

            for tab in ["Photo", "Rendering", "Conversion"] {
                stage(&mut h, tab);
                h.get_by_role_and_label(egui::accesskit::Role::Slider, "Margin")
                    .scroll_to_me();
                h.try_run_realtime().unwrap();
                assert!(
                    !h.get_by_role_and_label(egui::accesskit::Role::Slider, "Margin")
                        .accesskit_node()
                        .is_disabled()
                );
            }
            stage(&mut h, "Photo");
            h.get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
                .scroll_to_me();
            h.try_run_realtime().unwrap();
            assert!(
                !h.get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
                    .accesskit_node()
                    .is_disabled()
            );
            click_action(&mut h, "Crop & straighten");
            h.read(|editor| {
                assert!(!editor.document.auto_crop.active());
                assert_eq!(editor.document.accepted().project, before);
            });

            h.read(|editor| assert!(editor.cropping()));
            if std::env::var_os("ANTITONE_UI_CAPTURE").is_some() {
                let shot = h.render().unwrap();
                save_capture(&shot, &format!("photo-crop-{width}-offscreen"));
            }
            h.get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
                .scroll_to_me();
            h.try_run_realtime().unwrap();
            assert!(
                !h.get_by_role_and_label(egui::accesskit::Role::Slider, "Exposure")
                    .accesskit_node()
                    .is_disabled()
            );
            h.get_by_role_and_label(egui::accesskit::Role::Button, "Cancel")
                .click();
            h.step();
            h.read(|editor| assert_eq!(editor.document.accepted().project, before));
        });
    }
}

#[test]
fn preparation_exposes_modal_cancellation_and_apply_waits_for_ready_proposals() {
    for cancel in [true, false] {
        for (size, width) in [
            (egui::vec2(1100., 800.), 315.),
            (egui::vec2(800., 600.), 270.),
        ] {
            setup(|mut h, _| {
                set_layout(&mut h, size, width);
                stage(&mut h, "Conversion");
                let (before, metadata, history) = h.read(|editor| {
                    (
                        editor.document.accepted().project.clone(),
                        editor.document.spatial.ready(),
                        editor.history_label(crate::editor::history::Direction::Undo),
                    )
                });
                // Hold region publication while the real tool continuation waits for it.
                let reply = h.update(|editor| {
                    editor.document.spatial = crate::spatial_metadata::Store::default();
                    let (reply, receive) = futures_channel::oneshot::channel();
                    editor.document.spatial_reply = Some(receive);
                    reply
                });
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Auto-crop roll")
                    .scroll_to_me();
                h.try_run_realtime().unwrap();
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Auto-crop roll")
                    .click();
                h.step();
                h.step();
                h.read(|editor| {
                    assert!(
                        editor.interaction_blocked() && editor.document.spatial_preparing.is_some()
                    );
                    assert!(
                        editor.document.spatial_reply.is_none(),
                        "producer must capture the held reply rather than reuse ready metadata"
                    );
                    assert!(
                        editor.document.auto_crop.active()
                            && !editor.document.auto_crop.reviewing()
                    );
                });
                h.update(|editor| editor.activities.elapse(Duration::from_secs(1)));
                h.step();
                h.step();
                let identity = h.get_by_label("Active tool: Auto-crop · Working").rect();
                assert!(h.ctx.content_rect().contains_rect(identity));
                assert!(
                    !h.get_by_role_and_label(
                        egui::accesskit::Role::Button,
                        "Cancel region preparation"
                    )
                    .accesskit_node()
                    .is_disabled()
                );
                assert!(
                    h.get_by_role_and_label(egui::accesskit::Role::Button, "Apply")
                        .accesskit_node()
                        .is_disabled()
                );
                save_capture(
                    &h.render().unwrap(),
                    &format!("auto-crop-preparing-footer-{width}-offscreen"),
                );
                if cancel {
                    h.get_by_role_and_label(
                        egui::accesskit::Role::Button,
                        "Cancel region preparation",
                    )
                    .click();
                    h.step();
                    wait_for(&mut h, |editor| {
                        editor.document.spatial_preparing.is_none()
                            && !editor.document.auto_crop.active()
                    });
                    h.read(|editor| {
                        assert!(!editor.document.auto_crop.active());
                        assert!(
                            editor.document.spatial_preparing.is_none(),
                            "modal Cancel stops the producer"
                        );
                        assert_eq!(editor.document.accepted().project, before);
                    });
                }
                let sent = reply.send(Ok(Some((*metadata).clone())));
                assert_eq!(sent.is_err(), cancel);
                wait_for(&mut h, |editor| {
                    editor.document.spatial_preparing.is_none()
                        && (cancel || editor.document.auto_crop.reviewing())
                });
                h.read(|editor| assert_eq!(editor.document.accepted().project, before));
                if cancel {
                    h.read(|editor| {
                        assert!(!editor.document.auto_crop.active());
                        assert_eq!(
                            editor.history_label(crate::editor::history::Direction::Undo),
                            history
                        );
                    });
                } else {
                    assert!(
                        !h.get_by_role_and_label(egui::accesskit::Role::Button, "Apply")
                            .accesskit_node()
                            .is_disabled()
                    );
                    h.get_by_role_and_label(egui::accesskit::Role::Button, "Apply")
                        .click();
                    h.step();
                    wait_for(&mut h, |editor| {
                        editor.document.spatial_preparing.is_none()
                            && !editor.document.auto_crop.active()
                    });
                    h.read(|editor| {
                        assert!(!editor.document.auto_crop.active());
                        assert_ne!(
                            editor.document.accepted().project,
                            before,
                            "the prepared proposals must be accepted"
                        );
                        assert_eq!(
                            editor.history_label(crate::editor::history::Direction::Undo),
                            Some("Auto-crop")
                        );
                    });
                }
            });
        }
    }
}

#[test]
fn grading_and_filmstrip_previews_stay_independent_of_batch_acceptance() {
    for accept in [false, true] {
        for (size, width) in [
            (egui::vec2(1100., 800.), 315.),
            (egui::vec2(800., 600.), 270.),
        ] {
            setup(|mut h, _| {
                set_layout(&mut h, size, width);
                stage(&mut h, "Conversion");
                let original = h.read(|e| e.document.accepted().project.clone());
                let regions = h.read(|e| e.document.spatial.ready());
                workflow::enter_numeric(&mut h, "Gamma", "0.73");
                wait_for(&mut h, |e| !e.document.gamma_pivot.calculating());
                h.read(|e| assert_eq!(e.gamma(), 0.73, "{}", e.status));
                stage(&mut h, "Photo");
                workflow::enter_numeric(&mut h, "Exposure", "1.25");
                let graded = h.read(|e| e.document.accepted().project.clone());
                assert_ne!(
                    graded, original,
                    "fixture must have independently accepted grading"
                );
                stage(&mut h, "Conversion");
                click_action(&mut h, "Auto-crop roll");
                overlay::wait_context(&mut h);
                h.read(|e| {
                    assert!(Arc::ptr_eq(&regions, &e.document.spatial.ready()));
                    assert_eq!(e.photo_settings().exposure, 1.25);
                    for id in original.source_ids() {
                        assert_eq!(
                            graded.source(id).unwrap().crop,
                            original.source(id).unwrap().crop
                        );
                    }
                    assert!(
                        e.application_menu_state()
                            .enabled(crate::platform::menu::Action::Save)
                    );
                    assert!(
                        e.application_menu_state()
                            .enabled(crate::platform::menu::Action::Export)
                    );
                });
                workflow::enter_numeric(&mut h, "Margin", "2");
                h.step();
                h.read(|e| {
                    assert!(
                        Arc::ptr_eq(&regions, &e.document.spatial.ready()),
                        "margin editing must reuse shared metadata"
                    );
                    let preview = e.document.thumbnails.preview();
                    assert_eq!(preview.compositions.len(), original.sources.len());
                    for (id, framing) in &preview.compositions {
                        assert_eq!(framing.crop(), margin::expected_crop(&h, *id, 2.));
                        assert_eq!(
                            e.document.accepted().project.source(*id).unwrap().crop,
                            graded.source(*id).unwrap().crop
                        );
                    }
                });
                h.get_by_role_and_label(
                    egui::accesskit::Role::Button,
                    if accept { "Apply" } else { "Cancel" },
                )
                .click();
                h.step();
                h.step();
                h.read(|e| {
                    assert!(
                        Arc::ptr_eq(&regions, &e.document.spatial.ready()),
                        "acceptance/cancellation must preserve shared metadata"
                    );
                    assert!(!e.has_hosted_tool());
                    assert!(
                        e.document.thumbnails.preview().compositions.is_empty(),
                        "the next filmstrip pass uses ordinary inputs after its draft caller ends"
                    );
                    assert_eq!(e.document.accepted().project.input, graded.input);
                    assert_eq!(
                        e.document.accepted().project.input.film_baseline(),
                        graded.input.film_baseline()
                    );
                    for id in graded.source_ids() {
                        assert_eq!(
                            e.document
                                .accepted()
                                .project
                                .source(id)
                                .unwrap()
                                .adjustment_layers,
                            graded.source(id).unwrap().adjustment_layers
                        );
                    }
                    if accept {
                        assert!(
                            graded.source_ids().any(|id| e
                                .document
                                .accepted()
                                .project
                                .source(id)
                                .unwrap()
                                .crop
                                != graded.source(id).unwrap().crop)
                        );
                        assert_eq!(
                            e.history_label(crate::editor::history::Direction::Undo),
                            Some("Auto-crop")
                        );
                    } else {
                        assert_eq!(e.document.accepted().project, graded);
                    }
                });
                if accept {
                    h.update(|e| host::App::menu_action(e, crate::platform::menu::Action::Undo));
                    h.step();
                    wait_for(&mut h, |e| !e.interaction_blocked());
                    h.read(|e| assert_eq!(e.document.accepted().project, graded, "one history action undoes only crop acceptance, not independent grading"));
                }
            });
        }
    }
}

#[test]
fn a_noop_history_request_does_not_retire_an_unfinished_batch() {
    setup(|mut h, _| {
        h.update(|e| *e.document.editing.history_mut() = Default::default());
        stage(&mut h, "Conversion");
        click_action(&mut h, "Auto-crop roll");
        overlay::wait_context(&mut h);
        workflow::enter_numeric(&mut h, "Margin", "2");
        let before = h.read(|e| e.document.accepted().project.clone());
        h.enter(|e, cx| e.restore_history(crate::editor::history::Direction::Undo, cx));
        h.step();
        h.read(|e| {
            assert!(e.document.auto_crop_tool.is_active());
            assert_eq!(e.document.accepted().project, before);
            assert_eq!(e.auto_crop_margin, 2.);
        });
    });
}
