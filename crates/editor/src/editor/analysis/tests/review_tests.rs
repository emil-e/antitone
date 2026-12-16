use super::*;
mod private;
use crate::{scan_regions::Areas, viewport::PickDrag};

// Review-only cases install prepared areas; operation cases exercise the preceding workers.
fn approved(document: &Document) -> analysis::Approved {
    let entries = document
        .project
        .source_ids()
        .map(|id| {
            let active: Rect = document.fixture_area(id).into();
            let opening = Coverage::rectangle(active).corners().map(|p| p.0);
            let dx = active.width / 20;
            let dy = active.height / 20;
            let picture = Coverage::rectangle(rect([
                active.x + dx,
                active.y + dy,
                active.width - 2 * dx,
                active.height - 2 * dy,
            ]))
            .corners()
            .map(|p| p.0);
            analysis::ReviewedPhoto {
                source: id,
                active,
                file: document.file_key(&document.source_path(id).unwrap()),
                areas: Areas {
                    opening: Some(opening),
                    picture: Some(picture),
                    opening_observed: [true; 4],
                    picture_observed: [true; 4],
                    ..Areas::default()
                },
            }
        })
        .collect();
    analysis::Approved { entries }
}

fn add_review_photo(editor: &mut Editor, source: Source) -> SourceId {
    let development = editor
        .document
        .visit
        .canvas
        .ready
        .as_ref()
        .unwrap()
        .record
        .development
        .clone();
    editor
        .document
        .state
        .register_resolved(crate::photo_acquisition::ResolvedSource {
            source,
            development,
        })
        .unwrap()
}

pub(super) fn prepared(editor: &mut Editor, cx: &UiContext<'_, Editor>) {
    let request = editor.analysis_request().expect("eligible review");
    let approved = approved(&request);
    editor.prepared_analysis_review(approved, cx);
    assert!(
        editor.document.analysis_review().is_some(),
        "{}",
        editor.status
    );
}

#[test]
fn removal_keeps_the_review_owner_but_outdated_membership_cannot_start_fitting() {
    let editor = crate::editor::tests::authored_fixture(&["roll-0.dng", "roll-1.dng"]);
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| prepared(editor, cx));
        let removed = app.read(|editor| editor.document.visit.current_source.unwrap());
        app.enter(|editor, cx| editor.request_removal(cx));
        app.update(|editor| editor.dialogs.answer_for_test("Remove photos"));
        app.run_until(Duration::from_secs(15), |editor| {
            editor.document.project.source(removed).is_err()
        });
        let after = app.read(|editor| {
            assert!(editor.document.analysis_review().is_some());
            editor.document.state.project.clone()
        });
        app.enter(|editor, cx| editor.confirm_analysis_review(cx));
        app.read(|editor| {
            assert!(editor.document.analysis_review().is_some());
            assert!(!editor.analysis_fitting());
            assert_eq!(editor.document.state.project, after);
            assert!(
                editor.status.starts_with("Cannot analyze:"),
                "{}",
                editor.status
            );
        });
    });
}

#[test]
fn resizing_the_picture_leaves_the_internal_opening_and_accepted_areas_unchanged() {
    let editor = ready_state();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            prepared(editor, cx);
            let active = editor.document.visit.canvas.ready.as_ref().unwrap().area;
            let opening = Coverage::rectangle(active);
            let picture = Coverage::rectangle(Rect {
                x: active.x + active.width / 4,
                y: active.y + active.height / 4,
                width: active.width / 2,
                height: active.height / 2,
            });
            let areas = &mut editor
                .document
                .analysis_review_mut()
                .unwrap()
                .approved
                .entries[0]
                .areas;
            areas.opening = Some(opening.corners().map(|p| p.0));
            areas.picture = Some(picture.corners().map(|p| p.0));

            let before = editor.document.state.project.clone();
            let mut viewport = Viewport::default();
            viewport.zoom = Some(0.5);
            let geometry = viewport.layout_composition(
                egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000., 700.)),
                Composition::new(active, Default::default(), Default::default()).unwrap(),
                1.,
            );
            let point = |c: Coverage, i: usize| {
                geometry.screen_frame_point(geometry.composition.source_to_frame(c.corners()[i]))
            };
            assert_eq!(editor.test_pick_region(), Some(picture));

            let mut reversed = picture.corners();
            reversed.reverse();
            editor.set_test_pick_region(Some(Coverage::new(reversed).unwrap()));
            assert_eq!(editor.test_pick_region(), Some(picture));
            assert!(
                !editor
                    .review_areas(editor.document.visit.current_source.unwrap())
                    .unwrap()
                    .picture_edited
            );

            let drag = PickDrag::begin(geometry, point(picture, 0), editor.test_pick_region());
            editor.set_test_pick_region(Some(
                drag.update(geometry, point(picture, 0) + egui::vec2(5., 5.)),
            ));
            let edited = editor
                .review_areas(editor.document.visit.current_source.unwrap())
                .unwrap();
            assert!(edited.picture_edited);
            assert_eq!(edited.opening, Some(opening.corners().map(|p| p.0)));
            assert_ne!(editor.test_pick_region(), Some(picture));
            assert_eq!(editor.document.state.project, before);
        });
    });
}

#[test]
fn drawing_a_missing_picture_does_not_invent_an_opening() {
    let editor = ready_state();
    let ctx = egui::Context::default();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|e, cx| {
            let request = e.analysis_request().unwrap();
            let mut approved = approved(&request);
            approved.entries[0].areas = Areas::default();
            e.prepared_analysis_review(approved, cx);
            e.set_test_pick_region(Some(Coverage::rectangle(
                e.document.visit.canvas.ready.as_ref().unwrap().area,
            )));
        });
        super::super::super::tests::app_frame(app, &ctx, vec![]);
        app.read(|e| {
            let id = e.document.visit.current_source.unwrap();
            let areas = e.review_areas(id).unwrap();
            assert!(areas.opening.is_none() && areas.picture_edited);
            assert!(e.source_tool_warning(id).is_none());
        });
        click_label(app, &ctx, "Analyze roll");
        assert!(app.read(|e| e.analysis_fitting()));
    });
}

#[test]
fn manual_analysis_warns_before_replacing_edits_on_any_photo() {
    for field in 0..7 {
        let editor = ready_state();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(|editor, cx| {
                let mut other = editor.document.state.project.sources[0].clone();
                other.id = SourceId(0);
                other.path = "other.ARW".into();
                match field {
                    0 => {
                        let layers = other.adjustment_layers.as_mut().unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| layer.grade.exposure = 0.1)
                            .unwrap()
                    }
                    1 => {
                        let layers = other.adjustment_layers.as_mut().unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| layer.grade.wb.warmth = 0.1)
                            .unwrap()
                    }
                    2 => {
                        let layers = other.adjustment_layers.as_mut().unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| {
                                layer.grade.tone.contrast = 1.1
                            })
                            .unwrap()
                    }
                    3 => {
                        let layers = other.adjustment_layers.as_mut().unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| layer.grade.tone.pivot = 0.3)
                            .unwrap()
                    }
                    4 => {
                        let layers = other.adjustment_layers.as_mut().unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| {
                                layer.grade.tone.preserve_colour = 0.4
                            })
                            .unwrap()
                    }
                    5 => {
                        let layers = other.adjustment_layers.as_mut().unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| {
                                layer.grade.saturation.amount = 1.1
                            })
                            .unwrap()
                    }
                    _ => {
                        let layers = other.adjustment_layers.as_mut().unwrap();
                        layers
                            .edit(layers.records()[0].id, |layer| {
                                layer.grade.saturation.vibrance = 0.4
                            })
                            .unwrap()
                    }
                }
                add_review_photo(editor, other);

                let before = editor.document.state.project.clone();
                prepared(editor, cx);
                assert!(editor.analysis_replaces_photos(), "field {field}");
                editor.finish_pick(cx);
                assert_eq!(editor.document.state.project, before);
                assert!(!editor.analysis_fitting() && editor.document.analysis_review().is_none());
                assert!(!editor.analysis_preparing());
            });
        });
    }
}

#[test]
fn unavailable_analysis_device_tears_down_review_and_restore_working_photo() {
    crate::application::test_support::with_application(ready_state(), |app| {
        let (before, first, other) = app.enter(|editor, cx| {
            let first = editor.document.visit.current_source;
            let mut other = editor.document.state.project.sources[0].clone();
            other.id = SourceId(0);
            other.path = "other.ARW".into();
            let layers = other.adjustment_layers.as_mut().unwrap();
            layers
                .edit(layers.records()[0].id, |layer| layer.grade.exposure = 1.7)
                .unwrap();
            let development = editor
                .document
                .visit
                .canvas
                .ready
                .as_ref()
                .unwrap()
                .record
                .development
                .clone();
            let other = editor
                .document
                .register_resolved(crate::photo_acquisition::ResolvedSource {
                    source: other,
                    development: development.clone(),
                })
                .unwrap();
            editor.select_roll_photo(1, egui::Modifiers::COMMAND, cx);
            prepared(editor, cx);
            let before = editor.document.state.project.clone();
            editor.select_roll_photo(1, egui::Modifiers::NONE, cx);
            let record = crate::photo_acquisition::ResolvedSource {
                source: editor.document.project.source(other).unwrap().clone(),
                development,
            };
            let ready = Ready {
                reference: None,
                developed: crate::editor::tests::developed_fixture(),
                file: thumbnails::FileKey::new(&record.source.path),
                path: record.source.path.clone(),
                area: record.development.layout.active_area.into(),
                record,
            };
            crate::editor::source::testing::complete(editor, Ok(Box::new(ready)));
            editor.confirm_analysis_review(cx);
            assert!(editor.analysis_fitting());
            (before, first, other)
        });
        app.run_until(Duration::from_secs(5), |e| !e.analysis_fitting());
        app.read(|editor| {
            assert!(
                !editor.analysis_fitting()
                    && editor.document.analysis_review().is_none()
                    && editor.test_pick().is_none()
            );
            assert_eq!(editor.document.visit.current_source, Some(other));
            assert!(
                editor.document.roll_selection.contains(first.unwrap())
                    && editor.document.roll_selection.contains(other)
            );
            assert_eq!(editor.document.state.project, before);
        });
    });
}

#[test]
fn retired_grades_do_not_trigger_the_photo_reset_warning() {
    let editor = ready_state();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            let mut retired = editor.document.state.project.sources[0].clone();
            retired.id = SourceId(0);
            retired.path = "retired.ARW".into();
            let layers = retired.adjustment_layers.as_mut().unwrap();
            layers
                .edit(layers.records()[0].id, |layer| {
                    layer.grade.tone.contrast = 1.3
                })
                .unwrap();
            let retired = editor.document.state.project.add_source(retired).unwrap();
            editor
                .document
                .state
                .project
                .remove_from_filmstrip(retired)
                .unwrap();
            editor
                .document
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .exposure = 1.;
            editor
                .document
                .project
                .input
                .film_baseline_mut()
                .unwrap()
                .wb
                .tint = 0.2;
            prepared(editor, cx);
            assert!(!editor.analysis_replaces_photos());
            assert!(!editor.analysis_fitting());
            editor.confirm_analysis_review(cx);
            assert_eq!(
                editor
                    .document
                    .analysis_review()
                    .unwrap()
                    .approved
                    .entries
                    .len(),
                1
            );
            assert!(editor.document.project.source(retired).is_err());
        });
    });
}

#[test]
fn preparation_cancellation_and_failed_work_preserve_grade_and_areas() {
    for fail in [false, true] {
        crate::application::test_support::with_application(ready_state(), |app| {
            let before = app.enter(|editor, cx| {
                let request = editor.analysis_request().unwrap();
                let approved = approved(&request);
                let reply = analysis::testing::preparation(editor);
                let before = editor.document.state.project.clone();
                editor.prepare_analysis_review(request, cx);
                if !fail {
                    editor.cancel_analysis();
                    assert!(editor.interaction_blocked());
                }
                reply
                    .result
                    .send(if fail {
                        Err("bad capture".into())
                    } else {
                        Ok(Some(approved))
                    })
                    .ok()
                    .unwrap();
                before
            });
            app.run_until(Duration::from_secs(10), |editor| {
                editor.document.analysis_operation().is_none()
            });
            app.read(|editor| {
                assert!(
                    editor.document.analysis_review().is_none() && !editor.interaction_blocked()
                );
                assert_eq!(editor.document.state.project, before);
                assert!(
                    editor
                        .history_label(super::super::super::history::Direction::Undo)
                        .is_none()
                );
            });
        });
    }
}

#[test]
fn one_picture_selection_applies_to_the_roll_without_editing_the_project() {
    crate::application::test_support::with_application(ready_state(), |app| {
        let (before, mut reply) = app.enter(|editor, cx| {
            let mut other = editor.document.state.project.sources[0].clone();
            other.id = SourceId(0);
            other.path = "other.ARW".into();
            let other = add_review_photo(editor, other);
            prepared(editor, cx);
            let before = editor.document.state.project.clone();
            let original = editor.document.analysis_review().unwrap().approved.entries[1]
                .areas
                .clone();
            editor.set_test_pick_region(Some(Coverage::rectangle(rect([40, 30, 700, 500]))));
            assert!(
                editor
                    .review_areas(editor.document.visit.current_source.unwrap())
                    .unwrap()
                    .picture_edited
            );
            let peer = editor.review_areas(other).unwrap();
            assert!(peer.picture_edited);
            assert_eq!(peer.opening, original.opening);
            assert_eq!(
                peer.picture,
                editor
                    .test_pick_region()
                    .map(|area| area.corners().map(|p| p.0))
            );
            let reply = analysis::testing::fitting(editor);
            editor.confirm_analysis_review(cx);
            assert_eq!(editor.document.state.project, before);
            (before, reply)
        });
        let request = analysis::testing::request(app, &mut reply);
        assert!(
            request
                .areas
                .entries
                .iter()
                .all(|row| row.areas.picture_edited)
        );
        reply
            .result
            .send(Err("rejected by unchanged numerical gates".into()))
            .ok()
            .unwrap();
        app.run_until(Duration::from_secs(10), |editor| {
            editor.document.analysis_operation().is_none()
        });
        app.read(|editor| {
            assert_eq!(editor.document.state.project, before);
            assert!(editor.document.analysis_review().is_none() && editor.test_pick().is_none());
        });
    });
}

#[test]
fn manual_analysis_waits_for_a_picture_selection() {
    let editor = ready_state();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            prepared(editor, cx);
            editor
                .document
                .analysis_review_mut()
                .unwrap()
                .approved
                .entries[0]
                .areas
                .picture = None;
            editor.confirm_analysis_review(cx);
            assert!(!editor.analysis_fitting());
            assert!(editor.document.analysis_review().is_some());
            editor.close_analysis();
        });
    });
}

#[test]
fn roll_review_controls_restore_scope_visibility_and_context() {
    for scopes_visible in [false, true] {
        for exit in 0..5 {
            crate::application::test_support::with_application(ready_state(), |app| {
                let reply = app.enter(|editor, cx| {
                    editor.inspector_tab = crate::editor::ui::InspectorTab::Photo;
                    editor.scopes.visible = scopes_visible;
                    editor.preferences.scopes_visible = scopes_visible;
                    prepared(editor, cx);
                    assert_eq!(
                        editor.inspector_tab,
                        crate::editor::ui::InspectorTab::Conversion
                    );
                    assert_eq!(editor.scopes.visible, scopes_visible);
                    let ctx = egui::Context::default();
                    super::super::super::tests::app_frame(editor, &ctx, vec![]);
                    assert_eq!(editor.preferences.scopes_visible, scopes_visible);
                    if exit == 0 {
                        editor.finish_pick(cx);
                        None
                    } else {
                        let reply = analysis::testing::fitting(editor);
                        editor.confirm_analysis_review(cx);
                        if exit == 4 {
                            editor.cancel_analysis();
                        }
                        Some(reply)
                    }
                });
                if let Some(mut reply) = reply {
                    let request = analysis::testing::request(app, &mut reply);
                    let result = match exit {
                        1 => Err("numerical rejection".into()),
                        3 => Ok(Some(Box::new(outcome(&request.document)))),
                        _ => Ok(None),
                    };
                    reply.result.send(result).ok().unwrap();
                    app.run_until(Duration::from_secs(10), |editor| {
                        editor.document.analysis_operation().is_none()
                    });
                    if exit == 3 {
                        app.read(|editor| {
                            assert!(editor.status.starts_with("Analyzed"), "{}", editor.status)
                        });
                    }
                }
                app.read(|editor| {
                    assert!(editor.document.analysis_review().is_none());
                    assert_eq!(
                        editor.inspector_tab,
                        crate::editor::ui::InspectorTab::Conversion
                    );
                    assert_eq!(editor.scopes.visible, scopes_visible);
                    assert_eq!(editor.preferences.scopes_visible, scopes_visible);
                });
            });
        }
    }
}

#[test]
fn valid_sampling_exceptions_have_no_inspect_badge_or_extra_photo_warning() {
    let editor = ready_state();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            prepared(editor, cx);
            let areas = &mut editor
                .document
                .analysis_review_mut()
                .unwrap()
                .approved
                .entries[0]
                .areas;
            areas.opening_shared = true;
            areas.opening_exception = true;
            assert!(areas.ready() && areas.needs_inspection());
            let id = editor.document.visit.current_source.unwrap();
            assert!(editor.source_tool_warning(id).is_none());
            let context = egui::Context::default();
            let labels = super::super::super::tests::app_frame(editor, &context, vec![]);
            assert!(
                !labels
                    .iter()
                    .any(|(label, _)| label == "Inspect" || label == "Need area")
            );
        });
    });
}

#[test]
fn composed_review_shows_reset_consequence_and_has_one_analyze_or_cancel_action() {
    for accept in [false, true] {
        let mut editor = ready_state();
        editor.set_test_photo_settings(|photo| photo.tone.pivot = 0.3);
        let ctx = egui::Context::default();
        crate::application::test_support::with_application(editor, |app| {
            app.enter(prepared);
            let before = app.read(|e| e.document.state.project.clone());
            let labels = super::super::super::tests::app_frame(app, &ctx, vec![]);
            assert!(labels.iter().any(|(s, _)| s == "Tool warning"));
            assert!(
                !labels
                    .iter()
                    .any(|(s, _)| s == "Photo layers will be replaced.")
            );
            assert!(!labels.iter().any(|(s, _)| s == "Warning"));
            assert!(
                labels.iter().all(|(s, _)| s != "Opening")
                    && labels.iter().any(|(s, _)| s == "Picture")
            );
            assert!(
                !labels
                    .iter()
                    .any(|(s, _)| s == "Picture statistics" || s == "Roll analysis")
            );
            assert!(app.read(|e| !e.analysis_fitting()));
            click_label(app, &ctx, if accept { "Analyze roll" } else { "Cancel" });
            app.read(|e| {
                assert_eq!(e.document.state.project, before);
                assert_eq!(e.analysis_fitting(), accept);
                if !accept {
                    assert!(e.document.analysis_review().is_none());
                }
            });
        });
    }
}

#[test]
fn review_browsing_and_cancel_keep_the_displayed_photo_without_changing_multi_selection() {
    let editor = ready_state();
    crate::application::test_support::with_application(editor, |app| {
        app.enter(|editor, cx| {
            let first = editor.document.visit.current_source.unwrap();
            let mut other = editor.document.state.project.sources[0].clone();
            other.id = SourceId(0);
            other.path = "other.ARW".into();
            let other = add_review_photo(editor, other);
            editor.select_roll_photo(1, egui::Modifiers::COMMAND, cx);
            assert!(
                editor.document.roll_selection.contains(first)
                    && editor.document.roll_selection.contains(other)
            );
            prepared(editor, cx);
            editor.select_roll_photo(1, egui::Modifiers::NONE, cx);
            let pending = editor.visit_lifetime();
            assert_eq!(editor.document.visit.current_source, Some(other));
            assert!(
                editor.document.roll_selection.contains(first)
                    && editor.document.roll_selection.contains(other)
            );
            editor.finish_pick(cx);
            assert_eq!(editor.document.visit.current_source, Some(other));
            assert_eq!(editor.document.active_index(), Some(1));
            assert!(
                editor.document.roll_selection.contains(first)
                    && editor.document.roll_selection.contains(other)
            );
            assert!(pending.upgrade().is_some());
            assert!(
                editor.document.analysis_review().is_none() && editor.test_pick_region().is_none()
            );
        });
    });
}
