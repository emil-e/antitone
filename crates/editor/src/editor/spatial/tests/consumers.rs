use super::*;

mod freshness;
mod sampling;
use crate::{
    crop::Crop,
    project::{Project, Save},
    spatial_metadata::{Boundary, CommonSize, Group, Region, SourceRegions, VERSION},
};

/// Declared physical hypotheses isolate consumer transactions from blind discovery. The
/// authored roll's coordinate basis is real, but these bounds are not detector output.
pub(super) fn declared(editor: &Editor) -> Metadata {
    let sources: Vec<_> = editor
        .document
        .spatial_inputs()
        .into_iter()
        .map(|input| {
            let region = Region {
                angle: 0.,
                skew: 0.,
                boundaries: [
                    [1., 0., 96.],
                    [-1., 0., -416.],
                    [0., 1., 96.],
                    [0., -1., -416.],
                ]
                .map(|plane| Boundary::Measured { plane }),
            };
            SourceRegions {
                input,
                observation: Some(region.clone()),
                picture: Some(region),
                film: None,
                holder_opening: None,
                sampling: Default::default(),
                material: None,
            }
        })
        .collect();
    let metadata = Metadata {
        version: VERSION,
        groups: vec![Group {
            development: editor.document.state.project.sources[0]
                .development
                .decode
                .clone(),
            common_size: CommonSize::fit(&sources),
            sources,
        }],
    };
    metadata.validate().unwrap();
    metadata
}

fn supplied(editor: &mut Editor) -> Metadata {
    let metadata = declared(editor);
    let inputs = editor.document.spatial_inputs();
    let scope = &mut editor.document;
    let request = scope.spatial.begin().unwrap();
    assert!(
        scope
            .spatial
            .publish(request, metadata.clone(), &scope.state.project, &inputs)
            .unwrap()
    );
    editor.auto_crop_margin = 0.;
    metadata
}

#[test]
fn prepared_regions_apply_atomically_and_undo_redo_only_the_accepted_crops() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let regions = supplied(&mut editor);
    assert!(
        editor.document.state.project.analysis_regions.is_empty(),
        "this must not rely on accepted Analyze evidence"
    );
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.project.order.clone(),
                "Whole roll",
                cx,
            )
        });
        app.run_until(LIMIT, |editor| editor.document.spatial_preparing.is_none());
        app.update(|editor| {
            assert!(editor.auto_crop_valid(), "{}", editor.status);
            assert!(
                editor
                    .document
                    .project
                    .sources
                    .iter()
                    .all(|s| s.crop.is_none())
            );
            editor.finish_auto_crop(true);
        });
        app.run_until(LIMIT, |editor| !editor.document.auto_crop.reviewing());
        app.read(|editor| {
            assert!(!editor.document.auto_crop.reviewing(), "{}", editor.status);
            for source in &editor.document.state.project.sources {
                assert_eq!(
                    source.crop,
                    Some(Crop::from_region([96, 96, 320, 320].into()))
                );
            }
            assert_eq!(
                editor.history_label(history::Direction::Undo),
                Some("Auto-crop")
            );
            assert_eq!(*editor.document.spatial.ready(), regions);
        });
        app.enter(|editor, cx| editor.restore_history(history::Direction::Undo, cx));
        app.run_until(LIMIT, |editor| !editor.document.write.pending());
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .project
                    .sources
                    .iter()
                    .all(|s| s.crop.is_none()),
                "{}",
                editor.status
            );
            assert_eq!(*editor.document.spatial.ready(), regions);
            assert!(editor.document.state.project.analysis_regions.is_empty());
        });
        app.enter(|editor, cx| editor.restore_history(history::Direction::Redo, cx));
        app.run_until(LIMIT, |editor| !editor.document.write.pending());
        app.read(|editor| {
            assert!(
                editor
                    .document
                    .project
                    .sources
                    .iter()
                    .all(|s| s.crop == Some(Crop::from_region([96, 96, 320, 320].into()))),
                "{}",
                editor.status
            );
            assert_eq!(*editor.document.spatial.ready(), regions);
        });
    });
    scheduler.close();
}

#[test]
fn changed_supporting_geometry_prevents_any_selected_crop_from_being_applied() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let dir = tempfile::tempdir().unwrap();
    let peer = editor.document.state.project.order[1];
    let copy = dir.path().join("supporter.dng");
    std::fs::copy(editor.document.source_path(peer).unwrap(), &copy).unwrap();
    editor.document.state.project.source_mut(peer).unwrap().path = copy.clone();
    editor.document.capture_source_files().unwrap();
    supplied(&mut editor);
    editor.document.roll_selection = Default::default();
    editor.document.roll_selection.reconcile(
        &editor.document.state.project.order,
        editor.document.visit.current_source,
    );
    let undo = editor.history_label(history::Direction::Undo);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor
                    .document
                    .project
                    .order
                    .iter()
                    .copied()
                    .filter(|id| editor.document.roll_selection.contains(*id))
                    .collect(),
                "Entry selection",
                cx,
            )
        });
        app.run_until(LIMIT, |editor| editor.document.spatial_preparing.is_none());
        let accepted = app.update(|editor| {
            assert!(editor.auto_crop_valid());
            editor
                .document
                .project
                .source_mut(peer)
                .unwrap()
                .development
                .active_area[2] -= 1;
            let accepted = editor.document.state.project.clone();
            editor.finish_auto_crop(true);
            accepted
        });
        app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
        app.read(|editor| {
            assert!(editor.document.auto_crop.reviewing());
            assert_eq!(editor.document.state.project, accepted);
            assert_eq!(editor.history_label(history::Direction::Undo), undo);
        });
    });
    scheduler.close();
}

#[test]
fn selected_targets_are_captured_at_request_time_and_cancel_does_not_accept_margins() {
    let (scheduler, starts) = observed();
    let mut editor = fixture(scheduler.clone());
    let regions = supplied(&mut editor);
    let first = editor.document.state.project.order[0];
    let second = editor.document.state.project.order[1];
    editor.document.roll_selection = Default::default();
    editor
        .document
        .roll_selection
        .reconcile(&editor.document.state.project.order, Some(first));
    let admission = crate::background::testing::pause();
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor
                    .document
                    .project
                    .order
                    .iter()
                    .copied()
                    .filter(|id| editor.document.roll_selection.contains(*id))
                    .collect(),
                "Entry selection",
                cx,
            )
        });
        app.update(|editor| {
            editor.document.roll_selection = Default::default();
            editor
                .document
                .roll_selection
                .reconcile(&editor.document.state.project.order, Some(second));
        });
        drop(admission);
        app.run_until(LIMIT, |editor| editor.document.spatial_preparing.is_none());
        app.update(|editor| {
            assert!(editor.auto_crop_preview(first).is_some());
            assert!(editor.auto_crop_preview(second).is_none());
            editor.adjust_auto_crop_margin(1.);
            assert_eq!(*editor.document.spatial.ready(), regions);
            editor.finish_auto_crop(false);
            assert!(
                editor
                    .document
                    .project
                    .sources
                    .iter()
                    .all(|s| s.crop.is_none())
            );
        });
        assert_eq!(starts.load(Ordering::SeqCst), 0);
    });
    scheduler.close();
}

#[test]
fn camera_limited_picture_metadata_is_a_usable_visible_crop_without_four_measured_sides() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let mut metadata = supplied(&mut editor);
    let first = metadata.groups[0].sources[0].input.source;
    let row = &mut metadata.groups[0].sources[0];
    row.observation.as_mut().unwrap().boundaries[2] = Boundary::CameraClipped;
    row.picture = row.observation.clone();
    metadata.groups[0].common_size = CommonSize::fit(&metadata.groups[0].sources);
    metadata.validate().unwrap();
    let inputs = editor.document.spatial_inputs();
    let scope = &mut editor.document;
    let request = scope.spatial.begin().unwrap();
    assert!(
        scope
            .spatial
            .publish(request, metadata.clone(), &scope.state.project, &inputs)
            .unwrap()
    );
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.project.order.clone(),
                "Whole roll",
                cx,
            )
        });
        app.run_until(LIMIT, |editor| editor.document.spatial_preparing.is_none());
        app.update(|editor| {
            assert!(editor.auto_crop_valid(), "{}", editor.status);
            let crop = editor.auto_crop_preview(first).unwrap().unwrap();
            let active = editor
                .document
                .project
                .source(first)
                .unwrap()
                .development
                .active_area;
            assert_eq!(
                crop.region(active.into()).unwrap(),
                [96, active[1], 320, 416 - active[1]].into()
            );
            assert_eq!(*editor.document.spatial.ready(), metadata);
            editor.finish_auto_crop(false);
            assert!(
                editor
                    .document
                    .project
                    .sources
                    .iter()
                    .all(|s| s.crop.is_none())
            );
        });
    });
    scheduler.close();
}

#[test]
fn an_internal_captured_write_preserves_the_independent_region_producer_while_ui_save_is_modal_blocked()
 {
    let (provider, control) = paused();
    let mut editor = fixture_with_provider(provider);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captured.antitone");
    let written = editor.document.capture().save(&path, Save::New).unwrap();
    editor.document.accept_save(written);
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.project.order.clone(),
                "Whole roll",
                cx,
            )
        });
        let held = control.wait_in(app, LIMIT);
        let request = app.read(|editor| {
            editor
                .document
                .spatial_preparing
                .as_ref()
                .unwrap()
                .activity
                .clone()
        });
        app.read(|editor| {
            use crate::platform::menu::Action;
            let state = editor.application_menu_state();
            assert!(!state.enabled(Action::Save) && !state.enabled(Action::SaveAs));
            for action in [
                Action::New,
                Action::Open,
                Action::AddScans,
                Action::Close,
                Action::Quit,
            ] {
                assert!(
                    !state.enabled(action),
                    "only captured writes may overlap shared preparation"
                );
            }
        });
        let received = std::rc::Rc::new(std::cell::Cell::new(false));
        let completed = received.clone();
        let _waiter = app.enter(|editor, cx| {
            let regions = editor.prepare_regions(cx).unwrap();
            editor.end_tool();
            assert!(
                editor.document.spatial_preparing.is_some(),
                "retiring the tool leaves the independent producer alive"
            );
            assert!(
                !editor
                    .application_menu_state()
                    .enabled(crate::platform::menu::Action::Save)
            );
            cx.spawn(move |_| async move {
                completed.set(regions.await.is_some());
            })
            .unwrap()
        });
        app.enter(|editor, cx| {
            drop(editor.start_save(
                crate::editor::save::Write {
                    document: editor.document.capture(),
                    path: path.clone(),
                    policy: Save::Replace,
                },
                cx,
            ));
            assert!(editor.document.write.pending());
        });
        let context = egui::Context::default();
        crate::editor::tests::app_frame(app, &context, vec![]);
        crate::editor::tests::app_frame(app, &context, vec![]);

        assert!(app.read(|editor| {
            editor
                .document
                .spatial_preparing
                .as_ref()
                .is_some_and(|p| p.activity == request)
        }));
        assert!(held.resume());
        app.run_until(LIMIT, |editor| {
            !editor.document.write.pending()
                && editor.document.spatial_preparing.is_none()
                && received.get()
        });
        app.read(|editor| {
            assert!(
                received.get(),
                "Save must not discard an independent consumer continuation: {}",
                editor.status
            );
            assert!(!editor.document.auto_crop.active());
            assert_eq!(
                editor
                    .document
                    .spatial
                    .ready()
                    .groups
                    .iter()
                    .map(|g| g.sources.len())
                    .sum::<usize>(),
                2
            );
            assert!(
                !editor.document.dirty(),
                "automatic later results do not alter the written accepted baseline"
            );
            assert_eq!(editor.document.path.as_deref(), Some(path.as_path()));
        });
        let saved = Project::load(&path).unwrap();
        assert!(saved.sources.iter().all(|source| source.crop.is_none()));
        let json: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(json.get("spatial_metadata").is_none());
    });
}

#[test]
fn save_command_respects_shared_preparation_input_without_retiring_consumers_or_queueing_a_write() {
    for analyze in [false, true] {
        let (scheduler, _) = observed();
        let mut editor = fixture(scheduler.clone());
        let metadata = supplied(&mut editor);
        editor.document.spatial = crate::spatial_metadata::Store::default();
        let reply = programmed(&mut editor);
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("not-queued.antitone");
        editor.document.path = Some(path.clone());
        with_application(editor, |app| {
            let accepted = app.enter(|editor, cx| {
                if analyze {
                    editor.request_analysis(cx);
                } else {
                    auto_crop::start_review(
                        editor,
                        editor.document.project.order.clone(),
                        "Whole roll",
                        cx,
                    );
                }
                let accepted = editor.document.project.clone();
                assert!(
                    !editor
                        .application_menu_state()
                        .enabled(crate::platform::menu::Action::Save)
                );
                editor.file_action(crate::editor::files::FileAction::Save, cx);
                assert!(!editor.document.write.pending() && !editor.document.files.pending());
                assert!(editor.document.spatial_preparing.is_some());
                accepted
            });
            app.pump();
            assert!(!path.exists());
            reply.send(Ok(Some(metadata.clone()))).unwrap();
            app.run_until(LIMIT, |editor| {
                editor.document.spatial_preparing.is_none()
                    && if analyze {
                        editor.document.analysis_review().is_some()
                    } else {
                        editor.document.auto_crop.reviewing()
                    }
            });
            app.read(|editor| {
                assert_eq!(editor.document.project, accepted);
                assert_eq!(*editor.document.spatial.ready(), metadata);
                assert!(!editor.document.write.pending() && !editor.dialogs.is_open());
            });
            assert!(
                !path.exists(),
                "a refused Save must not replay when the consumer becomes ready"
            );
        });
        scheduler.close();
    }
}

#[test]
fn save_after_finishing_the_consumer_reports_real_file_failure_without_losing_accepted_state() {
    let (scheduler, _) = observed();
    let mut editor = fixture(scheduler.clone());
    let metadata = supplied(&mut editor);
    editor.document.spatial = crate::spatial_metadata::Store::default();
    let reply = programmed(&mut editor);
    let accepted = editor.document.project.clone();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("occupied.antitone");
    std::fs::write(&path, b"existing destination").unwrap();
    editor.document.path = Some(path.clone());
    with_application(editor, |app| {
        app.enter(|editor, cx| {
            auto_crop::start_review(
                editor,
                editor.document.project.order.clone(),
                "Whole roll",
                cx,
            );
            editor.file_action(crate::editor::files::FileAction::Save, cx);
            assert!(!editor.document.write.pending());
        });
        app.pump();
        assert!(app.read(|editor| !editor.dialogs.is_open()));
        reply.send(Ok(Some(metadata.clone()))).unwrap();
        app.run_until(LIMIT, |editor| editor.document.auto_crop.reviewing());
        app.enter(|editor, cx| {
            editor.finish_auto_crop(false);
            editor.save_project(path.clone(), Save::New, None, cx);
            assert!(editor.document.write.pending());
        });
        app.run_until(LIMIT, |editor| !editor.document.write.pending());
        app.read(|editor| {
            assert!(editor.dialogs.is_open());
            assert_eq!(
                editor.dialogs.message().unwrap().title,
                "Could not save project"
            );
            assert!(!editor.document.auto_crop.active());
            assert_eq!(editor.document.project, accepted);
            assert_eq!(*editor.document.spatial.ready(), metadata);
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"existing destination");
    });
    scheduler.close();
}
