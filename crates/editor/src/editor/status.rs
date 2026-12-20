use std::{
    cell::RefCell,
    rc::{Rc, Weak},
};

#[derive(Default)]
pub(super) struct Status(Rc<RefCell<String>>);

impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.get())
    }
}

impl From<&str> for Status {
    fn from(message: &str) -> Self {
        Self(Rc::new(RefCell::new(message.into())))
    }
}

impl Status {
    pub(super) fn set(&self, message: impl Into<String>) {
        self.0.replace(message.into());
    }

    pub(super) fn get(&self) -> String {
        self.0.borrow().clone()
    }

    pub(super) fn handle(&self) -> Handle {
        Handle(Rc::downgrade(&self.0))
    }
}

#[derive(Clone)]
pub(super) struct Handle(Weak<RefCell<String>>);

impl Handle {
    pub(super) fn set(&self, message: impl Into<String>) {
        if let Some(status) = self.0.upgrade() {
            status.replace(message.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_publish_to_the_live_status_without_retaining_it() {
        let status = Status::from("Ready");
        let handle = status.handle();
        let initial = status.get();
        status.set("Waiting");
        assert_eq!(initial, "Ready");
        assert_eq!(status.get(), "Waiting");

        handle.clone().set("Complete");
        assert_eq!(status.get(), "Complete");

        drop(status);
        assert!(handle.0.upgrade().is_none());
        handle.set("Late result");
    }
}
