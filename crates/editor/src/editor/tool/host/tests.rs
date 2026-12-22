use super::*;
use crate::{
    application::UiContext,
    canvas::Canvas,
    editor::{
        canvas::Paint,
        context::Context,
        tool::{Action, Outcome, Presentation},
    },
};

#[derive(Default)]
struct Interaction {
    on_action: Option<Box<dyn FnOnce()>>,
    on_drop: Option<Box<dyn FnOnce()>>,
}

impl Tool for Interaction {
    fn presentation(&self) -> Presentation {
        unreachable!("dispatch cannot reenter the same receiver")
    }

    fn canvas(&mut self, _: &mut Canvas<'_>, _: &Context<'_>) -> Option<Paint> {
        unreachable!()
    }

    fn action(&mut self, _: Action, _: &Context<'_>) -> Outcome {
        self.on_action.take().unwrap()();
        Outcome::Stay
    }
}

fn run(tools: &Tools) {
    let cx = Context::new(
        UiContext::<()>::render_only().executor(),
        &Default::default(),
        &Default::default(),
        &Default::default(),
    );
    tools.action(Action::Primary, &cx);
}

impl Drop for Interaction {
    fn drop(&mut self) {
        if let Some(cleanup) = self.on_drop.take() {
            cleanup();
        }
    }
}

#[test]
fn replacing_from_a_callback_retires_the_installation_before_the_receiver() {
    let owner = ToolHost::default();
    let tools = owner.handle();
    let nested = tools.clone();
    let previous = Rc::new(std::cell::OnceCell::<Installation>::new());
    let old = previous.clone();
    let replacement = Rc::new(Cell::new(false));
    let ran = replacement.clone();
    let cleanup = previous.clone();
    let first = tools
        .install(Interaction {
            on_action: Some(Box::new(move || {
                assert!(old.get().unwrap().is_active());
                assert!(
                    nested.presentation().is_none(),
                    "cannot reenter the same receiver"
                );
                nested
                    .install(Interaction {
                        on_action: Some(Box::new(move || ran.set(true))),
                        on_drop: None,
                    })
                    .unwrap();
                assert!(!old.get().unwrap().is_active());
                run(&nested);
            })),
            on_drop: Some(Box::new(move || assert!(!cleanup.get().unwrap().dismiss()))),
        })
        .unwrap();
    assert!(previous.set(first).is_ok());
    run(&tools);
    assert!(replacement.get());
    assert!(owner.occupied());
}

#[test]
fn a_departed_owner_cannot_reinstall_even_from_cleanup_but_a_sibling_can() {
    let document = ToolHost::default();
    let visit = document.another_scope();
    let departed = visit.handle();
    let live = document.handle();
    let stale = visit
        .handle()
        .install(Interaction {
            on_drop: Some(Box::new(move || {
                assert!(departed.install(Interaction::default()).is_none());
                live.install(Interaction::default()).unwrap();
            })),
            on_action: None,
        })
        .unwrap();
    drop(visit);
    assert!(!stale.dismiss());
    assert!(document.owns_current());
    drop(document.another_scope());
    assert!(document.occupied());
}

#[test]
fn replacing_through_a_handle_does_not_keep_the_new_owner_alive_during_cleanup() {
    let document = ToolHost::default();
    let visit = document.another_scope();
    let tools = visit.handle();
    let stale = tools.clone();
    document
        .handle()
        .install(Interaction {
            on_drop: Some(Box::new(move || {
                drop(visit);
                assert!(stale.install(Interaction::default()).is_none());
            })),
            on_action: None,
        })
        .unwrap();

    assert!(tools.install(Interaction::default()).is_none());
    assert!(!document.occupied());
}

#[test]
fn dismissing_during_dispatch_vacates_the_surface_immediately() {
    let owner = ToolHost::default();
    let tools = owner.handle();
    let current = Rc::new(std::cell::OnceCell::<Installation>::new());
    let installed = current.clone();
    let dropped = Rc::new(Cell::new(false));
    let observed = dropped.clone();
    let retired = dropped.clone();
    let receipt = tools
        .install(Interaction {
            on_action: Some(Box::new(move || {
                let installation = installed.get().unwrap();
                assert!(installation.dismiss());
                assert!(!installation.is_active());
                assert!(!observed.get());
            })),
            on_drop: Some(Box::new(move || retired.set(true))),
        })
        .unwrap();
    assert!(current.set(receipt).is_ok());
    run(&tools);
    assert!(dropped.get());
    assert!(!owner.occupied());
}

#[test]
fn owner_departure_inside_a_callback_expires_all_handles_before_return() {
    let surface = ToolHost::default();
    let owner = surface.another_scope();
    let tools = owner.handle();
    let stale = tools.clone();
    let interaction = Interaction {
        on_action: Some(Box::new(move || {
            drop(owner);
            assert!(stale.install(Interaction::default()).is_none());
        })),
        on_drop: None,
    };
    let receipt = tools.install(interaction).unwrap();
    run(&tools);
    assert!(!surface.occupied());
    assert!(!receipt.is_active());
}
