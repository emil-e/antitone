//! Owners share one active tool. Installers and receipts do not prolong its lifetime.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

#[cfg(test)]
mod tests;

pub(in crate::editor) struct ToolHost<T: ?Sized>(Rc<Scope<T>>);
pub(in crate::editor) struct Tools<T: ?Sized>(Weak<Scope<T>>);
pub(in crate::editor) struct Installation<T: ?Sized>(Weak<Installed<T>>);

struct Scope<T: ?Sized> {
    current: Rc<RefCell<Option<Rc<Installed<T>>>>>,
}

struct Installed<T: ?Sized> {
    owner: Weak<Scope<T>>,
    tool: Rc<RefCell<T>>,
    reveal: Cell<bool>,
}

impl<T: ?Sized> Default for ToolHost<T> {
    fn default() -> Self {
        Self(Rc::new(Scope {
            current: Default::default(),
        }))
    }
}

impl<T: ?Sized> ToolHost<T> {
    /// A separate lifetime competing for the same surface.
    pub(in crate::editor) fn another_scope(&self) -> Self {
        Self(Rc::new(Scope {
            current: self.0.current.clone(),
        }))
    }

    pub(in crate::editor) fn handle(&self) -> Tools<T> {
        Tools(Rc::downgrade(&self.0))
    }

    #[cfg(test)]
    pub(in crate::editor) fn install_shared(&self, tool: Rc<RefCell<T>>) -> Installation<T> {
        self.0.clone().replace(tool)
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

    pub(super) fn take_reveal(&self) -> bool {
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

impl<T: ?Sized> Scope<T> {
    fn replace(self: Rc<Self>, tool: Rc<RefCell<T>>) -> Installation<T> {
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

impl<T: ?Sized> Drop for Scope<T> {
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

impl<T: ?Sized> Clone for Tools<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: ?Sized> Tools<T> {
    pub(in crate::editor) fn is_live(&self) -> bool {
        self.0.strong_count() != 0
    }

    pub(in crate::editor) fn vacant(&self) -> bool {
        self.0
            .upgrade()
            .is_some_and(|scope| scope.current.borrow().is_none())
    }

    pub(super) fn install_shared(&self, tool: Rc<RefCell<T>>) -> Option<Installation<T>> {
        Some(self.0.upgrade()?.replace(tool))
    }

    pub(super) fn installation(&self) -> Option<Installation<T>> {
        Some(Installation(Rc::downgrade(
            self.0.upgrade()?.current.borrow().as_ref()?,
        )))
    }

    fn current(&self) -> Option<Rc<RefCell<T>>> {
        Some(self.0.upgrade()?.current.borrow().as_ref()?.tool.clone())
    }

    pub(super) fn read<R>(&self, body: impl FnOnce(&T) -> R) -> Option<R> {
        let tool = self.current()?;
        let tool = tool.try_borrow().ok()?;
        Some(body(&*tool))
    }

    pub(super) fn dispatch<R>(&self, body: impl FnOnce(&mut T) -> R) -> Option<R> {
        // Pin only the receiver, not its installation. Replacing it, closing the
        // owner or dismissing it takes effect immediately, even in this call.
        let tool = self.current()?;
        let mut tool = tool.try_borrow_mut().ok()?;
        Some(body(&mut *tool))
    }
}

impl<T: ?Sized> Default for Installation<T> {
    fn default() -> Self {
        Self(Weak::new())
    }
}

impl<T: ?Sized> Clone for Installation<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: ?Sized> Installation<T> {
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
