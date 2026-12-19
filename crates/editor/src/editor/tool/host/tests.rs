use super::*;

#[derive(Default)]
struct Interaction {
    on_action: Option<Box<dyn FnOnce()>>,
    on_drop: Option<Box<dyn FnOnce()>>,
}

impl Tools<Interaction> {
    fn start(&self, interaction: Interaction) -> Option<Installation<Interaction>> {
        self.install_shared(Rc::new(RefCell::new(interaction)))
    }

    fn run(&self) {
        self.dispatch(|interaction| {
            if let Some(run) = interaction.on_action.take() {
                run();
            }
        })
        .unwrap();
    }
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
    let owner = ToolHost::<Interaction>::default();
    let tools = owner.handle();
    let nested = tools.clone();
    let previous = Rc::new(std::cell::OnceCell::<Installation<Interaction>>::new());
    let old = previous.clone();
    let replacement = Rc::new(Cell::new(false));
    let ran = replacement.clone();
    let cleanup = previous.clone();
    let first = tools
        .start(Interaction {
            on_action: Some(Box::new(move || {
                assert!(old.get().unwrap().is_active());
                assert!(
                    nested.read(|_| ()).is_none(),
                    "cannot reenter the same receiver"
                );
                nested
                    .start(Interaction {
                        on_action: Some(Box::new(move || ran.set(true))),
                        on_drop: None,
                    })
                    .unwrap();
                assert!(!old.get().unwrap().is_active());
                nested.run();
            })),
            on_drop: Some(Box::new(move || assert!(!cleanup.get().unwrap().dismiss()))),
        })
        .unwrap();
    assert!(previous.set(first).is_ok());
    tools.run();
    assert!(replacement.get());
    assert!(owner.occupied());
}

#[test]
fn a_departed_owner_cannot_reinstall_even_from_cleanup_but_a_sibling_can() {
    let document = ToolHost::<Interaction>::default();
    let visit = document.another_scope();
    let departed = visit.handle();
    let live = document.handle();
    let stale = visit
        .handle()
        .start(Interaction {
            on_drop: Some(Box::new(move || {
                assert!(departed.start(Interaction::default()).is_none());
                live.start(Interaction::default()).unwrap();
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
    let document = ToolHost::<Interaction>::default();
    let visit = document.another_scope();
    let tools = visit.handle();
    let stale = tools.clone();
    document
        .handle()
        .start(Interaction {
            on_drop: Some(Box::new(move || {
                drop(visit);
                assert!(stale.start(Interaction::default()).is_none());
            })),
            on_action: None,
        })
        .unwrap();

    let replacement = tools.start(Interaction::default()).unwrap();
    assert!(!replacement.is_active());
    assert!(!document.occupied());
}

#[test]
fn dismissing_during_dispatch_vacates_the_surface_immediately() {
    let owner = ToolHost::<Interaction>::default();
    let tools = owner.handle();
    let current = Rc::new(std::cell::OnceCell::<Installation<Interaction>>::new());
    let installed = current.clone();
    let dropped = Rc::new(Cell::new(false));
    let observed = dropped.clone();
    let retired = dropped.clone();
    let receipt = tools
        .start(Interaction {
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
    tools.run();
    assert!(dropped.get());
    assert!(!owner.occupied());
}

#[test]
fn owner_departure_inside_a_callback_expires_all_handles_before_return() {
    let surface = ToolHost::<Interaction>::default();
    let owner = surface.another_scope();
    let tools = owner.handle();
    let stale = tools.clone();
    let interaction = Interaction {
        on_action: Some(Box::new(move || {
            drop(owner);
            assert!(stale.start(Interaction::default()).is_none());
        })),
        on_drop: None,
    };
    let receipt = tools.start(interaction).unwrap();
    tools.run();
    assert!(!surface.occupied());
    assert!(!receipt.is_active());
}
