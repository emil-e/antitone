//! Document-owned continuations, including CPU/disk work whose GPU ticket has retired.
use crate::thumbnails::{Dispatch, Ticket};

#[derive(Default)]
pub(super) struct ThumbnailWork {
    tasks: Vec<Pending>,
}

pub(super) struct Pending {
    id: Ticket,
    _task: crate::application::Task<()>,
    _retire: crate::cancellation::CancelOnDrop,
}

impl ThumbnailWork {
    pub(super) fn track(&mut self, dispatch: Dispatch, task: crate::application::Task<()>) {
        self.tasks.push(Pending {
            id: dispatch.id,
            _task: task,
            _retire: dispatch.retire,
        });
    }

    pub(super) fn take(&mut self, id: &Ticket) -> Option<Pending> {
        let index = self.tasks.iter().position(|pending| pending.id == *id)?;
        Some(self.tasks.swap_remove(index))
    }

    #[cfg(test)]
    pub(super) fn pending(&self) -> bool {
        !self.tasks.is_empty()
    }
}
