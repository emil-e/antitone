//! Owners share one active tool. Installers and receipts do not prolong its lifetime.

use super::Tool;
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(in crate::editor) struct ToolHost(Rc<Scope>);

#[derive(Clone)]
pub(in crate::editor) struct Tools(Weak<Scope>);

#[derive(Clone, Default)]
pub(in crate::editor) struct Installation(Weak<Installed>);

#[derive(Default)]
struct Scope {
    current: Rc<RefCell<Option<Rc<Installed>>>>,
}

struct Installed {
    owner: Weak<Scope>,
    tool: Rc<RefCell<dyn Tool>>,
    reveal: Cell<bool>,
}

impl ToolHost {
    /// A separate lifetime competing for the same surface.
    pub(in crate::editor) fn another_scope(&self) -> Self {
        Self(Rc::new(Scope {
            current: self.0.current.clone(),
        }))
    }

    pub(in crate::editor) fn handle(&self) -> Tools {
        Tools(Rc::downgrade(&self.0))
    }

    pub(in crate::editor) fn occupied(&self) -> bool {
        self.0.current.borrow().is_some()
    }

    pub(in crate::editor) fn owns_current(&self) -> bool {
        self.0
            .current
            .borrow()
            .as_ref()
            .is_some_and(|active| active.owner.ptr_eq(&Rc::downgrade(&self.0)))
    }

    pub(in crate::editor) fn take_reveal(&self) -> bool {
        self.0
            .current
            .borrow()
            .as_ref()
            .is_some_and(|active| active.reveal.replace(false))
    }

    pub(in crate::editor) fn end(&self) {
        drop(self.0.current.take());
    }
}

impl Scope {
    fn replace(self: Rc<Self>, tool: Rc<RefCell<dyn Tool>>) -> Installation {
        let active = Rc::new(Installed {
            owner: Rc::downgrade(&self),
            tool,
            reveal: Cell::new(true),
        });
        let installation = Installation(Rc::downgrade(&active));
        // Predecessor cleanup can reenter the host or drop its owner. Keep
        // neither the slot borrow nor a temporary owner alive across it.
        let previous = self.current.replace(Some(active));
        drop(self);
        drop(previous);
        installation
    }
}

impl Drop for Scope {
    fn drop(&mut self) {
        // Our handles can no longer install during the departing tool's cleanup.
        let departed = self
            .current
            .borrow()
            .as_ref()
            .is_some_and(|active| std::ptr::eq(active.owner.as_ptr(), self));
        if departed {
            drop(self.current.take());
        }
    }
}

impl Tools {
    pub(in crate::editor) fn is_live(&self) -> bool {
        self.0.strong_count() != 0
    }

    pub(in crate::editor) fn vacant(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|scope| scope.current.borrow().is_none())
    }

    pub(in crate::editor) fn install(&self, tool: impl Tool) -> Option<Installation> {
        self.install_shared(Rc::new(RefCell::new(tool)))
    }

    pub(in crate::editor) fn install_shared(
        &self,
        tool: Rc<RefCell<dyn Tool>>,
    ) -> Option<Installation> {
        let receipt = self.0.upgrade()?.replace(tool);
        receipt.is_active().then_some(receipt)
    }

    pub(super) fn installation(&self) -> Option<Installation> {
        Some(Installation(Rc::downgrade(
            self.0.upgrade()?.current.borrow().as_ref()?,
        )))
    }

    fn current(&self) -> Option<Rc<RefCell<dyn Tool>>> {
        Some(self.0.upgrade()?.current.borrow().as_ref()?.tool.clone())
    }

    pub(super) fn read<R>(&self, body: impl FnOnce(&dyn Tool) -> R) -> Option<R> {
        let tool = self.current()?;
        let tool = tool.try_borrow().ok()?;
        Some(body(&*tool))
    }

    pub(super) fn dispatch<R>(&self, body: impl FnOnce(&mut dyn Tool) -> R) -> Option<R> {
        // Pin only the receiver, not its installation. Replacing it, closing the
        // owner or dismissing it takes effect immediately, even in this call.
        let tool = self.current()?;
        let mut tool = tool.try_borrow_mut().ok()?;
        Some(body(&mut *tool))
    }
}

impl Installation {
    // Only the slot owns the installation. Dispatch retains just its receiver.
    pub(in crate::editor) fn is_active(&self) -> bool {
        self.0.strong_count() != 0
    }

    pub(in crate::editor) fn dismiss(&self) -> bool {
        let Some(active) = self.0.upgrade() else {
            return false;
        };
        let Some(scope) = active.owner.upgrade() else {
            return false;
        };
        drop(scope.current.take());
        true
    }
}
