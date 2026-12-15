use super::*;
use crate::{application::test_support::with_application, colour_treatments::spektrafilm};
use std::time::Duration;

fn accepted_bw(e: &mut Editor) {
    let selection = crate::colour_treatments::monochrome::Selection {
        negative: crate::colour_treatments::monochrome::Negative::from_id(
            "kodak_tmax_100_d76_7m30s",
        ),
        paper: Default::default(),
    };
    let project = &mut e.document.state.project;
    project.rendering.reproduction =
        Some(ReproductionSelection::BlackAndWhitePrint(selection).record());
    project.record_reproduction(Ok(Arc::new(
        crate::colour_treatments::monochrome::Model::new(selection)
            .bake(3, &AtomicBool::new(false))
            .unwrap(),
    )));
    e.document.state.project.rendering.lut = Some(super::tests::asset(0.3));
}

#[test]
fn process_switch_failure_or_worker_cancel_never_replaces_either_accepted_slot() {
    for cancel in [false, true] {
        let (mut e, scheduler) = if cancel {
            super::tests::editor()
        } else {
            super::tests::editor_with_limits(wgpu::Limits {
                max_storage_buffer_binding_size: 1024,
                ..Default::default()
            })
        };
        accepted_bw(&mut e);
        let before = e.document.state.project.clone();
        let hold = cancel.then(crate::background::testing::pause);
        with_application(e, |app| {
            app.enter(|e, cx| {
                e.select_treatment(
                    Source::Reproduction(
                        spektrafilm::Selection {
                            negative: spektrafilm::Negative::from_id("kodak_portra_400"),
                            paper: Default::default(),
                        }
                        .into(),
                    ),
                    cx,
                );
                assert!(e.document.reproduction.pending.is_some());
                assert!(!e.dialogs.is_open());
                assert_eq!(e.document.state.project, before);
            });
            app.pump();
            if cancel {
                let activity = app.read(|e| {
                    e.document
                        .reproduction
                        .pending
                        .as_ref()
                        .unwrap()
                        .activity
                        .clone()
                });
                app.update(|_| activity.request_cancel());
                app.pump();
                drop(hold);
            }
            app.run_until(Duration::from_secs(90), |e| {
                e.document.reproduction.pending.is_none()
            });
            app.read(|e| {
                assert_eq!(e.document.state.project, before);
                assert!(!e.interaction_blocked());
                assert_eq!(
                    e.history_label(crate::editor::history::Direction::Undo),
                    None
                );
                assert_eq!(e.dialogs.is_open(), !cancel);
            });
        });
        scheduler.close();
    }
}

#[test]
fn document_replacement_retires_pending_process_switch() {
    let (mut e, scheduler) = super::tests::editor();
    accepted_bw(&mut e);
    with_application(e, |app| {
        app.enter(|e, cx| {
            e.select_treatment(
                Source::Reproduction(
                    spektrafilm::Selection {
                        negative: None,
                        paper: Default::default(),
                    }
                    .into(),
                ),
                cx,
            );
            assert!(e.document.reproduction.pending.is_some());
            e.new_project();
        });
        app.pump();
        app.read(|e| {
            assert!(e.document.reproduction.pending.is_none());
            assert!(e.document.project.rendering.reproduction.is_none());
            assert!(!e.dialogs.is_open());
        });
    });
    scheduler.close();
}
