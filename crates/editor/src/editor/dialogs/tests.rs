use super::*;
use crate::editor::ui::{DecisionDialog, DialogChoice};
use futures_lite::future::{block_on, poll_once};

fn message(title: &'static str) -> Message {
    Message {
        severity: Severity::Error,
        title,
        explanation: "Accepted state is unchanged.".into(),
        details: "fixture failure".into(),
    }
}

fn frame(dialogs: &mut Dialogs, context: &egui::Context, events: Vec<egui::Event>) {
    let mut output = context.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800., 600.),
            )),
            events,
            ..Default::default()
        },
        |ui| dialogs.paint(ui.ctx(), true),
    );
    output.textures_delta.clear();
}

impl Dialogs {
    pub(in crate::editor) fn answer_for_test(&mut self, label: &str) {
        let context = egui::Context::default();
        let mut labels = Vec::new();
        for _ in 0..3 {
            let mut output = context.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800., 600.),
                    )),
                    ..Default::default()
                },
                |ui| self.paint(ui.ctx(), true),
            );
            output.textures_delta.clear();
            labels = output
                .shapes
                .into_iter()
                .filter_map(|shape| match shape.shape {
                    egui::Shape::Text(text) => Some((
                        text.galley.job.text.clone(),
                        egui::Rect::from_min_size(text.pos, text.galley.size()),
                    )),
                    _ => None,
                })
                .collect::<Vec<_>>();
        }
        let point = labels
            .iter()
            .find(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("dialog control {label:?} not found: {labels:?}"))
            .1
            .center();
        for pressed in [true, false] {
            frame(
                self,
                &context,
                vec![
                    egui::Event::PointerMoved(point),
                    egui::Event::PointerButton {
                        pos: point,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
    }
}

fn enter(pressed: bool) -> egui::Event {
    egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn submitting_is_immediate_and_abandoning_the_response_does_not_dismiss_the_message() {
    let mut dialogs = Dialogs::default();
    drop(dialogs.report(message("Caller has gone")));
    assert!(dialogs.is_open());
    let context = egui::Context::default();
    frame(&mut dialogs, &context, vec![]);
    frame(&mut dialogs, &context, vec![]);
    assert_eq!(dialogs.message().unwrap().title, "Caller has gone");
    frame(&mut dialogs, &context, vec![enter(true)]);
    assert!(!dialogs.is_open());
}

#[test]
fn each_notice_requires_its_own_user_acknowledgement_and_completes_only_its_response() {
    let mut dialogs = Dialogs::default();
    let mut first = dialogs.report(message("First"));
    let mut second = dialogs.report(message("Second"));
    assert_eq!(first.try_recv(), Ok(None));
    assert_eq!(second.try_recv(), Ok(None));
    assert_eq!(dialogs.message().unwrap().title, "First");
    let context = egui::Context::default();
    frame(&mut dialogs, &context, vec![]);
    frame(&mut dialogs, &context, vec![]);
    frame(&mut dialogs, &context, vec![enter(true)]);
    assert_eq!(first.try_recv(), Ok(Some(())));
    assert_eq!(second.try_recv(), Ok(None));
    assert_eq!(dialogs.message().unwrap().title, "Second");
    frame(&mut dialogs, &context, vec![enter(false)]);
    frame(&mut dialogs, &context, vec![]);
    assert_eq!(second.try_recv(), Ok(None));
    frame(&mut dialogs, &context, vec![enter(true)]);
    assert_eq!(second.try_recv(), Ok(Some(())));
    assert!(!dialogs.is_open());
}

#[test]
fn a_decision_delivers_its_typed_answer_through_the_same_host_and_notifies_admission_waiters() {
    let mut dialogs = Dialogs::default();
    let mut response = dialogs.show(|context, id, escape| {
        DecisionDialog::new(
            "Change the document?",
            "Accepted state is unchanged until confirmation.",
            "Change",
        )
        .show(context, id, escape)
    });
    let handle = dialogs.handle();
    let mut waiting = Box::pin(handle.wait_for_dialogs());
    assert!(block_on(poll_once(&mut waiting)).is_none());
    assert_eq!(response.try_recv(), Ok(None));
    let context = egui::Context::default();
    frame(&mut dialogs, &context, vec![]);
    frame(&mut dialogs, &context, vec![]);
    frame(&mut dialogs, &context, vec![enter(true)]);
    assert_eq!(response.try_recv(), Ok(Some(DialogChoice::Cancel)));
    assert!(!dialogs.is_open());
    assert_eq!(block_on(poll_once(&mut waiting)), Some(Some(())));
}

#[test]
fn destroying_the_display_cancels_waiters_without_fabricating_a_user_answer() {
    let mut dialogs = Dialogs::default();
    let mut response = dialogs.report(message("No answer"));
    drop(dialogs);
    assert!(response.try_recv().is_err());
}

#[test]
fn retiring_the_display_wakes_waiters_and_cancels_even_dialogs_that_capture_handles() {
    use std::{
        future::Future,
        sync::atomic::{AtomicBool, Ordering},
        task::{Context, Poll, Wake, Waker},
    };

    struct Woken(AtomicBool);
    impl Wake for Woken {
        fn wake(self: Arc<Self>) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    let input = WorkspaceInput::default();
    let dialogs = Dialogs::new(input.clone());
    let handle = dialogs.handle();
    let captured = handle.clone();
    let mut response = handle.show(move |_, _, _| Some(captured.clone()));
    let mut waiting = Box::pin(handle.wait_for_dialogs());
    let woken = Arc::new(Woken(AtomicBool::new(false)));
    let waker = Waker::from(woken.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    assert!(input.is_blocked());

    drop(dialogs);
    assert!(woken.0.load(Ordering::Relaxed));
    assert_eq!(waiting.as_mut().poll(&mut cx), Poll::Ready(None));
    assert!(response.try_recv().is_err());
    assert!(handle.show(|_, _, _| Some(())).try_recv().is_err());
    assert_eq!(block_on(poll_once(handle.wait_for_dialogs())), Some(None));
    assert!(!input.is_blocked());
}

#[test]
fn a_dialog_can_queue_another_while_painting_without_yielding_modal_admission() {
    let input = WorkspaceInput::default();
    let mut dialogs = Dialogs::new(input.clone());
    let handle = dialogs.handle();
    let nested = handle.clone();
    let observer = input.clone();
    let mut follow_up = None;
    let mut first = handle.show(move |_, _, _| {
        assert!(observer.is_blocked());
        assert!(block_on(poll_once(nested.wait_for_dialogs())).is_none());
        if follow_up.is_none() {
            follow_up = Some(nested.show(|_, _, _| Some(42)));
            return None;
        }
        follow_up.take()
    });

    let mut waiting = Box::pin(handle.wait_for_dialogs());
    assert!(block_on(poll_once(&mut waiting)).is_none());
    let context = egui::Context::default();
    dialogs.paint(&context, true);
    assert!(first.try_recv().unwrap().is_none());
    assert!(block_on(poll_once(&mut waiting)).is_none());

    dialogs.paint(&context, true);
    let mut second = first.try_recv().unwrap().unwrap();
    assert_eq!(second.try_recv(), Ok(None));
    assert!(input.is_blocked());
    assert!(block_on(poll_once(&mut waiting)).is_none());

    dialogs.paint(&context, true);
    assert_eq!(second.try_recv(), Ok(Some(42)));
    assert_eq!(block_on(poll_once(&mut waiting)), Some(Some(())));
    assert!(!input.is_blocked());
}

#[test]
fn dropping_presentation_captures_can_submit_before_the_last_block_is_released() {
    struct FollowUp(Handle, WorkspaceInput);

    impl Drop for FollowUp {
        fn drop(&mut self) {
            assert!(self.1.is_blocked());
            assert!(block_on(poll_once(self.0.wait_for_dialogs())).is_none());
            drop(self.0.show(|_, _, _| Some(())));
        }
    }

    let input = WorkspaceInput::default();
    let mut dialogs = Dialogs::new(input.clone());
    let follow_up = FollowUp(dialogs.handle(), input.clone());
    drop(dialogs.show(move |_, _, _| {
        let _keep = &follow_up;
        Some(())
    }));

    let context = egui::Context::default();
    dialogs.paint(&context, true);
    assert!(dialogs.is_open() && input.is_blocked());
    dialogs.paint(&context, true);
    assert!(!dialogs.is_open() && !input.is_blocked());
}
